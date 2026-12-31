use opensnow_control::{guard_sql, Access, ControlError};

const NS: &str = "t0123456789abcdef";

fn denied(sql: &str) -> bool {
    matches!(guard_sql(NS, sql), Err(ControlError::AccessDenied(_)))
}

#[test]
fn quoted_table_references_are_rejected() {
    // Audit reproduction for issue #23: a fully quoted three-part
    // reference to another tenant's namespace passed the guard
    // unchanged and executed against the shared catalog.
    assert!(denied(r#"SELECT id FROM "ice"."tdeadbeefdeadbeef"."events""#));
    // The same reference to the caller's own namespace was also
    // executed verbatim; quoted names are never the guard's output,
    // so they are rejected in every position.
    assert!(denied(r#"SELECT id FROM "ice"."t0123456789abcdef"."events""#));
    assert!(denied(r#"SELECT id FROM "events""#));
    assert!(denied(r#"SELECT id FROM ice."t0123456789abcdef".events"#));
    // A quoted branch of a set operation is a table reference too.
    assert!(denied(
        r#"SELECT id FROM events UNION ALL SELECT id FROM "ice"."tdeadbeefdeadbeef"."events""#
    ));
    assert!(denied(
        r#"SELECT id FROM events JOIN "events" AS other ON events.id = other.id"#
    ));
    // Write targets are covered as well as reads.
    assert!(denied(r#"INSERT INTO "events" VALUES (1)"#));
    assert!(denied(r#"CREATE TABLE "events" (id BIGINT NOT NULL)"#));
    assert!(denied(r#"UPDATE "events" SET id = 1"#));
    assert!(denied(r#"DELETE FROM "events""#));
    assert!(denied(r#"DROP TABLE "events""#));
    // A double quote anywhere in the statement fails closed, even
    // inside a string literal: the guard never emits one, and a
    // lexical scan cannot tell identifier quotes from literal ones.
    assert!(denied(r#"SELECT id FROM events WHERE id = "1""#));
}

#[test]
fn plain_table_references_still_qualify() {
    let (rewritten, access) = guard_sql(NS, "SELECT id FROM events").unwrap();
    assert_eq!(rewritten, format!("SELECT id FROM ice.{NS}.events"));
    assert!(matches!(access, Access::Read));

    let (rewritten, _) = guard_sql(NS, &format!("SELECT id FROM ice.{NS}.events")).unwrap();
    assert_eq!(rewritten, format!("SELECT id FROM ice.{NS}.events"));

    let (rewritten, _) = guard_sql(NS, &format!("SELECT id FROM {NS}.events")).unwrap();
    assert_eq!(rewritten, format!("SELECT id FROM ice.{NS}.events"));

    let (rewritten, access) = guard_sql(NS, "INSERT INTO events VALUES (1)").unwrap();
    assert_eq!(rewritten, format!("INSERT INTO ice.{NS}.events VALUES (1)"));
    assert!(matches!(access, Access::Write));

    // The unquoted cross-tenant reference was already denied; it
    // stays denied after the quoted fix.
    assert!(denied("SELECT id FROM ice.tdeadbeefdeadbeef.events"));
    assert!(denied("SELECT id FROM tdeadbeefdeadbeef.events"));
}

#[test]
fn comma_join_references_are_denied_or_qualified() {
    // Audit reproduction for issue #22: the lexical qualifier captured
    // only the token after FROM or JOIN, so every later element of a
    // comma separated FROM list passed through unchecked.
    assert!(denied("SELECT id FROM events, ice.tdeadbeefdeadbeef.events"));
    assert!(denied("SELECT id FROM events, tdeadbeefdeadbeef.events"));
    // The victim in the first position was already denied and stays
    // denied when an own table follows it.
    assert!(denied("SELECT id FROM ice.tdeadbeefdeadbeef.events, events"));
    // The victim as the last of three elements is denied too.
    assert!(denied("SELECT id FROM events, other_events, ice.tdeadbeefdeadbeef.events"));
    // Comma lists in a UNION branch and inside subqueries are covered.
    assert!(denied(
        "SELECT id FROM events UNION ALL SELECT id FROM other_events, ice.tdeadbeefdeadbeef.events"
    ));
    assert!(denied(
        "SELECT id FROM events WHERE id IN (SELECT id FROM other_events, ice.tdeadbeefdeadbeef.events)"
    ));
    assert!(denied(
        "SELECT id FROM (SELECT id FROM other_events, ice.tdeadbeefdeadbeef.events) AS sub"
    ));
    // The INSERT INTO ... SELECT exfiltration shape is denied: the
    // comma joined source is checked, not just the insert target.
    assert!(denied("INSERT INTO events SELECT id FROM other_events, ice.tdeadbeefdeadbeef.events"));
    assert!(denied("INSERT INTO events SELECT id FROM other_events, tdeadbeefdeadbeef.events"));

    // A legitimate comma join of two own tables qualifies both names.
    let (rewritten, access) = guard_sql(NS, "SELECT id FROM events, other_events").unwrap();
    assert_eq!(rewritten, format!("SELECT id FROM ice.{NS}.events, ice.{NS}.other_events"));
    assert!(matches!(access, Access::Read));

    // A bare own table mixed with an explicit own three part name
    // passes, with both rendered in the guard's own form.
    let (rewritten, _) = guard_sql(NS, &format!("SELECT id FROM events, ice.{NS}.other_events")).unwrap();
    assert_eq!(rewritten, format!("SELECT id FROM ice.{NS}.events, ice.{NS}.other_events"));

    // A legitimate INSERT INTO ... SELECT with a comma source
    // qualifies the target and both source tables.
    let (rewritten, access) =
        guard_sql(NS, "INSERT INTO events SELECT id FROM other_events, more_events").unwrap();
    assert_eq!(
        rewritten,
        format!("INSERT INTO ice.{NS}.events SELECT id FROM ice.{NS}.other_events, ice.{NS}.more_events")
    );
    assert!(matches!(access, Access::Write));

    // A plain JOIN still qualifies both sides.
    let (rewritten, _) =
        guard_sql(NS, "SELECT id FROM events JOIN other_events ON events.id = other_events.id").unwrap();
    assert_eq!(
        rewritten,
        format!("SELECT id FROM ice.{NS}.events JOIN ice.{NS}.other_events ON events.id = other_events.id")
    );
}

#[test]
fn cte_names_are_not_qualified_as_tables() {
    // A CTE reference names the query's own derived result. Qualifying
    // it would point it at a stored table that does not exist. Tables
    // inside the CTE body and beside the reference are still bound to
    // the tenant namespace.
    let (rewritten, access) =
        guard_sql(NS, "WITH recent AS (SELECT id FROM events) SELECT id FROM recent, other_events").unwrap();
    assert_eq!(
        rewritten,
        format!(
            "WITH recent AS (SELECT id FROM ice.{NS}.events) SELECT id FROM recent, ice.{NS}.other_events"
        )
    );
    assert!(matches!(access, Access::Read));
    // A cross-tenant table beside a CTE reference is still denied.
    assert!(denied(
        "WITH recent AS (SELECT id FROM events) SELECT id FROM recent, ice.tdeadbeefdeadbeef.events"
    ));
}

const SHADOWING_QUERY: &str =
    "WITH recent AS (SELECT id FROM events), events AS (SELECT id FROM recent) SELECT id FROM events";

#[test]
fn cte_names_become_visible_in_definition_order() {
    let (rewritten, _) = guard_sql(NS, SHADOWING_QUERY).unwrap();
    assert_eq!(
        rewritten,
        format!("WITH recent AS (SELECT id FROM ice.{NS}.events), events AS (SELECT id FROM recent) SELECT id FROM events")
    );
    assert!(denied(
        "WITH recent AS (SELECT id FROM ice.tdeadbeefdeadbeef.events), events AS (SELECT id FROM recent) SELECT id FROM events"
    ));

    let (rewritten, _) = guard_sql(NS, "WITH x AS (SELECT id FROM x) SELECT id FROM x").unwrap();
    assert_eq!(rewritten, format!("WITH x AS (SELECT id FROM ice.{NS}.x) SELECT id FROM x"));

    let (rewritten, _) = guard_sql(
        NS,
        "WITH RECURSIVE r AS (SELECT id FROM events UNION ALL SELECT id FROM r) SELECT id FROM r",
    ).unwrap();
    assert_eq!(
        rewritten,
        format!("WITH RECURSIVE r AS (SELECT id FROM ice.{NS}.events UNION ALL SELECT id FROM r) SELECT id FROM r")
    );
}

#[test]
fn nested_queries_see_outer_names_but_not_later_recursive_definitions() {
    let (rewritten, _) = guard_sql(
        NS,
        "WITH RECURSIVE r AS (SELECT id FROM (SELECT id FROM events) AS sub), events AS (SELECT id FROM (SELECT id FROM r) AS sub) SELECT id FROM events",
    ).unwrap();
    assert_eq!(
        rewritten,
        format!("WITH RECURSIVE r AS (SELECT id FROM (SELECT id FROM ice.{NS}.events) AS sub), events AS (SELECT id FROM (SELECT id FROM r) AS sub) SELECT id FROM events")
    );
}

#[tokio::test]
async fn earlier_definition_reads_tenant_table_shadowed_by_later_step() {
    use arrow::array::Int64Array;
    use opensnow_engine::{EngineService, ResourceGroup};

    let mut service = EngineService::new();
    service.register_tenant(NS, ResourceGroup::default()).unwrap();
    service.execute(NS, "CREATE DATABASE ice").await.unwrap();
    service.execute(NS, &format!("CREATE SCHEMA ice.{NS}")).await.unwrap();
    for statement in ["CREATE TABLE events (id BIGINT NOT NULL)", "INSERT INTO events VALUES (7), (11)"] {
        let (sql, _) = guard_sql(NS, statement).unwrap();
        service.execute(NS, &sql).await.unwrap();
    }

    let (sql, _) = guard_sql(NS, SHADOWING_QUERY).unwrap();
    let result = service.execute(NS, &sql).await.unwrap();
    let mut ids: Vec<_> = result.batches.iter().flat_map(|batch| {
        batch.column(0).as_any().downcast_ref::<Int64Array>().unwrap().iter()
    }).collect();
    ids.sort_unstable();
    assert_eq!(ids, [Some(7), Some(11)]);
}

#[test]
fn cte_scopes_cover_nested_repeated_and_joined_references() {
    // Issue #35 proof cases beyond the single final-query reference:
    // the qualifier must track CTE scope through nesting, repeated
    // references, joins, and subqueries, while real tables everywhere
    // are still bound to the tenant namespace.

    // A CTE referenced twice: both references stay unqualified.
    let (rewritten, _) = guard_sql(
        NS,
        "WITH recent AS (SELECT id FROM events) SELECT id FROM recent UNION ALL SELECT id FROM recent",
    )
    .unwrap();
    assert_eq!(
        rewritten,
        format!(
            "WITH recent AS (SELECT id FROM ice.{NS}.events) SELECT id FROM recent UNION ALL SELECT id FROM recent"
        )
    );

    // A CTE joined to a real table: the CTE name is left alone and the
    // real table is qualified.
    let (rewritten, _) = guard_sql(
        NS,
        "WITH recent AS (SELECT id FROM events) SELECT recent.id FROM recent JOIN other_events ON recent.id = other_events.id",
    )
    .unwrap();
    assert_eq!(
        rewritten,
        format!(
            "WITH recent AS (SELECT id FROM ice.{NS}.events) SELECT recent.id FROM recent JOIN ice.{NS}.other_events ON recent.id = other_events.id"
        )
    );

    // A nested CTE: the inner name is in scope inside the outer
    // definition, and the outer name is in scope in the final query.
    let (rewritten, _) = guard_sql(
        NS,
        "WITH outer_cte AS (WITH inner_cte AS (SELECT id FROM events) SELECT id FROM inner_cte) SELECT id FROM outer_cte",
    )
    .unwrap();
    assert_eq!(
        rewritten,
        format!(
            "WITH outer_cte AS (WITH inner_cte AS (SELECT id FROM ice.{NS}.events) SELECT id FROM inner_cte) SELECT id FROM outer_cte"
        )
    );

    // A CTE built on an earlier CTE in the same WITH list.
    let (rewritten, _) = guard_sql(
        NS,
        "WITH first_cte AS (SELECT id FROM events), second_cte AS (SELECT id FROM first_cte) SELECT id FROM second_cte",
    )
    .unwrap();
    assert_eq!(
        rewritten,
        format!(
            "WITH first_cte AS (SELECT id FROM ice.{NS}.events), second_cte AS (SELECT id FROM first_cte) SELECT id FROM second_cte"
        )
    );

    // A CTE referenced from a subquery in the final query.
    let (rewritten, _) = guard_sql(
        NS,
        "WITH recent AS (SELECT id FROM events) SELECT id FROM other_events WHERE id IN (SELECT id FROM recent)",
    )
    .unwrap();
    assert_eq!(
        rewritten,
        format!(
            "WITH recent AS (SELECT id FROM ice.{NS}.events) SELECT id FROM ice.{NS}.other_events WHERE id IN (SELECT id FROM recent)"
        )
    );

    // A name that is not a CTE in scope is still treated as a table:
    // an undefined bare name is qualified as a tenant table, and an
    // explicit reference outside the namespace beside a CTE reference
    // is still denied.
    assert!(denied(
        "WITH recent AS (SELECT id FROM events) SELECT id FROM recent JOIN ice.tdeadbeefdeadbeef.other_events ON recent.id = other_events.id"
    ));
}

#[test]
fn merge_and_update_from_qualify_all_relations() {
    for prefix in ["".to_string(), format!("{NS}."), format!("ice.{NS}.")] {
        let (sql, access) = guard_sql(NS, &format!(
            "MERGE INTO {prefix}events AS e USING {prefix}incoming AS i ON e.id = i.id WHEN MATCHED THEN UPDATE SET e.value = i.value WHEN NOT MATCHED THEN INSERT (id, value) VALUES (i.id, i.value)"
        )).unwrap();
        assert!(matches!(access, Access::Write));
        assert!(sql.contains(&format!("INTO ice.{NS}.events AS e USING ice.{NS}.incoming AS i")), "{sql}");
    }
    let (sql, _) = guard_sql(NS,
        "MERGE INTO events AS e USING (SELECT id FROM incoming) AS i ON e.id = i.id WHEN MATCHED AND e.id IN (SELECT id FROM allowed) THEN DELETE"
    ).unwrap();
    for name in ["events", "incoming", "allowed"] {
        assert!(sql.contains(&format!("ice.{NS}.{name}")), "{sql}");
    }
    let (sql, access) = guard_sql(NS, "UPDATE events AS e SET value = i.value FROM incoming AS i WHERE e.id = i.id").unwrap();
    assert!(matches!(access, Access::Write));
    assert_eq!(sql, format!("UPDATE ice.{NS}.events AS e SET value = i.value FROM ice.{NS}.incoming AS i WHERE e.id = i.id"));
    for sql in [
        "MERGE INTO other.events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN DELETE",
        "MERGE INTO events AS e USING other.incoming AS i ON e.id = i.id WHEN MATCHED THEN DELETE",
        "MERGE INTO events AS e USING (SELECT id FROM other.incoming) AS i ON e.id = i.id WHEN MATCHED THEN DELETE",
        "MERGE INTO events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED AND e.id IN (SELECT id FROM other.allowed) THEN DELETE",
        "UPDATE events AS e SET value = i.value FROM other.incoming AS i WHERE e.id = i.id",
    ] { assert!(denied(sql), "{sql}"); }
}

#[test]
fn string_literals_survive_qualification() {
    // Issue #31 reproduction: the old lexical qualifier treated FROM,
    // JOIN, INTO and TABLE inside single-quoted literals as keywords
    // and qualified the word that followed, and it copied non-ASCII
    // bytes one char per byte, mangling multi-byte UTF-8. The AST
    // rewrite (#22, #23) qualifies parsed relations only, so literal
    // contents must come through qualification byte for byte.
    let (rewritten, _) = guard_sql(NS, "SELECT 'FROM events'").unwrap();
    assert_eq!(rewritten, "SELECT 'FROM events'");

    let (rewritten, _) = guard_sql(NS, "SELECT 'JOIN customers' FROM events").unwrap();
    assert_eq!(rewritten, format!("SELECT 'JOIN customers' FROM ice.{NS}.events"));

    let (rewritten, _) = guard_sql(NS, "SELECT 'INTO TABLE stuff'").unwrap();
    assert_eq!(rewritten, "SELECT 'INTO TABLE stuff'");

    // Non-ASCII literals survive unchanged, BMP and beyond.
    let (rewritten, _) = guard_sql(NS, "SELECT 'café'").unwrap();
    assert_eq!(rewritten, "SELECT 'café'");
    let (rewritten, _) = guard_sql(NS, "SELECT '日本語 🎉'").unwrap();
    assert_eq!(rewritten, "SELECT '日本語 🎉'");

    // An escaped quote does not end the literal early.
    let (rewritten, _) = guard_sql(NS, "SELECT 'it''s FROM events'").unwrap();
    assert_eq!(rewritten, "SELECT 'it''s FROM events'");

    // Write paths carry literals too: what is stored must be what was
    // written, and a predicate must compare against the literal as
    // written, not a rewritten form of it.
    let (rewritten, access) = guard_sql(NS, "INSERT INTO notes VALUES ('FROM events'), ('café')").unwrap();
    assert_eq!(
        rewritten,
        format!("INSERT INTO ice.{NS}.notes VALUES ('FROM events'), ('café')")
    );
    assert!(matches!(access, Access::Write));

    let (rewritten, _) = guard_sql(NS, "SELECT id FROM notes WHERE note = 'FROM events'").unwrap();
    assert_eq!(
        rewritten,
        format!("SELECT id FROM ice.{NS}.notes WHERE note = 'FROM events'")
    );

    let (rewritten, _) = guard_sql(NS, "UPDATE notes SET note = 'JOIN customers' WHERE id = 1").unwrap();
    assert_eq!(
        rewritten,
        format!("UPDATE ice.{NS}.notes SET note = 'JOIN customers' WHERE id = 1")
    );
}

#[tokio::test]
async fn snowflake_calls_survive_guard_and_tenant_execution() {
    use arrow::{array::BooleanArray, datatypes::DataType};
    use opensnow_engine::{EngineService, ResourceGroup};

    let mut service = EngineService::new();
    service
        .register_tenant(NS, ResourceGroup::default())
        .unwrap();
    let (sql, access) = guard_sql(
        NS,
        "SELECT DIV0(7, 2) = 3.5 AS ratio,
                DIV0(10, 0) = 0 AS zero_divisor,
                (ARRAY[10, 20, 30])[ARRAY_POSITION(20, ARRAY[10, 20, 30]) + 1] = 20 AS lookup,
                ARRAY_SLICE(ARRAY[1, 2, 3, 4], 1, 3) = ARRAY[2, 3] AS middle,
                ARRAY_REMOVE(ARRAY[1, 2, 2, 3], 2) = ARRAY[1, 3] AS remaining,
                REGEXP_REPLACE('abc123', '[0-9]', '#') = 'abc###' AS masked,
                CONCAT('x', NULL) IS NULL AS missing,
                SUBSTRING('abcdef', -2) = 'ef' AS suffix,
                LEFT('abc', -1) = '' AND RIGHT('abc', -1) = '' AS empty_parts,
                TO_CHAR(DATE '2024-04-05', 'Mon DD, YYYY') = 'Apr 05, 2024' AS label,
                TO_CHAR(1234.5, 'FM9,999.00') = '1,234.50' AS amount,
                DATE_TRUNC('month', DATE '2024-04-05') AS month_start,
                RANDOM() AS integer_value, RAND() AS fraction",
    )
    .unwrap();
    assert!(matches!(access, Access::Read));
    let result = service.execute(NS, &sql).await.unwrap();
    let batch = &result.batches[0];
    for (i, column) in batch.columns()[..11].iter().enumerate() {
        let check = column.as_any().downcast_ref::<BooleanArray>().unwrap();
        assert_eq!(
            check.iter().next(),
            Some(Some(true)),
            "{}",
            batch.schema().field(i).name()
        );
    }
    assert_eq!(batch.column(11).data_type(), &DataType::Date32);
    assert_eq!(batch.column(12).data_type(), &DataType::Int64);
    assert_eq!(batch.column(13).data_type(), &DataType::Float64);
}
