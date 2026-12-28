//! The text format and SQL expansion are shared by the hosted and local stores.
use std::{future::Future, ops::ControlFlow};

use serde::{Deserialize, Serialize};
use sqlparser::ast::{
    ObjectName, ObjectNamePart, Query, Select, SetExpr, Statement, TableAlias, TableFactor, Visit,
    VisitMut, Visitor, VisitorMut,
};

use crate::service::{parse_statement, valid_ident};
use crate::{guard_sql, Access, ControlError, Result};

#[derive(Clone, Debug, Serialize)]
pub struct Definition {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub definition_text: String,
    pub meaning: String,
    pub sql_text: Option<String>,
    pub status: String,
    pub version: i64,
    pub created_by: Option<String>,
    pub certified_by: Option<String>,
    pub certified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricRef {
    pub name: String,
    pub version: i64,
    pub status: String,
}

impl Definition {
    pub fn reference(&self) -> MetricRef {
        MetricRef {
            name: self.name.clone(),
            version: self.version,
            status: self.status.clone(),
        }
    }
}

pub struct ParsedDefinition {
    pub name: String,
    pub kind: String,
    pub meaning: String,
    pub sql_text: Option<String>,
}

fn invalid(message: &str) -> ControlError {
    ControlError::InvalidInput(message.into())
}

fn header<'a>(line: Option<&'a str>, key: &str) -> Result<&'a str> {
    line.and_then(|l| l.strip_prefix(key))
        .map(str::trim)
        .ok_or_else(|| invalid(&format!("expected {key}")))
}

/// Header order and indentation make multi-line prose unambiguous. Save the
/// original text separately so export and subsequent edits are lossless.
pub fn validate_definition(namespace: &str, text: &str) -> Result<ParsedDefinition> {
    let mut lines = text.trim().lines();
    let name = header(lines.next(), "name:")?;
    if !valid_ident(name) {
        return Err(invalid(
            "name must be a plain identifier of at most 63 characters",
        ));
    }
    let kind = header(lines.next(), "kind:")?;
    if !matches!(kind, "term" | "metric") {
        return Err(invalid("kind must be term or metric"));
    }
    let mut meaning = header(lines.next(), "meaning:")?.to_string();
    let mut sql_text = None;
    while let Some(line) = lines.next() {
        if line.trim_end() == "sql:" {
            let sql = lines.collect::<Vec<_>>().join("\n");
            sql_text = Some(sql.trim().to_string());
            break;
        }
        if !line.is_empty() && !line.starts_with(char::is_whitespace) {
            return Err(invalid(
                "indent meaning continuations or start an sql: block",
            ));
        }
        meaning.push('\n');
        meaning.push_str(line.trim());
    }
    let meaning = meaning.trim();
    if meaning.is_empty() {
        return Err(invalid("meaning is required"));
    }
    match (kind, sql_text.as_deref()) {
        ("term", Some(_)) => return Err(invalid("a term cannot have SQL")),
        ("metric", None | Some("")) => return Err(invalid("a metric requires an sql: block")),
        ("metric", Some(sql)) => {
            metric_query(sql, &[])?;
            guard_sql(namespace, sql).map_err(|e| invalid(&e.to_string()))?;
        }
        _ => (),
    }
    Ok(ParsedDefinition {
        name: name.into(),
        kind: kind.into(),
        meaning: meaning.into(),
        sql_text,
    })
}

pub fn validate_status(status: &str) -> Result<()> {
    match status {
        "draft" | "governed" => Ok(()),
        _ => Err(invalid("status must be draft or governed")),
    }
}

// The guard accepts explicitly qualified references to one's own tables.
// Definitions must be portable and stricter. Also check nested query bodies
// (including data-modifying CTEs) before treating SQL as a derived table.
struct MetricSql<'a>(&'a [String]);

impl Visitor for MetricSql<'_> {
    type Break = ControlError;

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        if !query.locks.is_empty()
            || !query.pipe_operators.is_empty()
            || !matches!(
                &*query.body,
                SetExpr::Select(_) | SetExpr::SetOperation { .. } | SetExpr::Query(_)
            )
        {
            return ControlFlow::Break(invalid("metric SQL must be a read-only SELECT"));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<Self::Break> {
        if select.into.is_some() {
            return ControlFlow::Break(invalid("SELECT INTO is not allowed in metrics"));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_relation(&mut self, name: &ObjectName) -> ControlFlow<Self::Break> {
        let [ObjectNamePart::Identifier(table)] = name.0.as_slice() else {
            return ControlFlow::Break(invalid(
                "use unqualified tables only, without other metrics",
            ));
        };
        // An outer WITH must never silently substitute its own rows for
        // a table in certified SQL when the guard binds CTE references.
        if self
            .0
            .iter()
            .any(|cte| cte.eq_ignore_ascii_case(&table.value))
        {
            return ControlFlow::Break(invalid("an outer CTE shadows a metric table"));
        }
        ControlFlow::Continue(())
    }
}

fn metric_query(sql: &str, outer_ctes: &[String]) -> Result<Box<Query>> {
    let (Statement::Query(query), Access::Read) =
        parse_statement(sql).map_err(|e| invalid(&e.to_string()))?
    else {
        return Err(invalid("metric SQL must be a read-only SELECT"));
    };
    if let ControlFlow::Break(error) = query.visit(&mut MetricSql(outer_ctes)) {
        return Err(error);
    }
    Ok(query)
}

/// Snapshot each distinct metric once, even for self-joins. A post-order
/// visitor never descends into newly inserted SQL. The caller guards the
/// entire expanded statement before admission.
struct Resolver {
    definitions: Option<Vec<Definition>>,
    used: Vec<Definition>,
    outer_ctes: Vec<String>,
}

impl VisitorMut for Resolver {
    type Break = ControlError;

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<Self::Break> {
        if let Some(with) = &query.with {
            self.outer_ctes
                .extend(with.cte_tables.iter().map(|c| c.alias.name.value.clone()));
        }
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, query: &mut Query) -> ControlFlow<Self::Break> {
        if let Some(with) = &query.with {
            self.outer_ctes
                .truncate(self.outer_ctes.len() - with.cte_tables.len());
        }
        ControlFlow::Continue(())
    }

    fn post_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<Self::Break> {
        let TableFactor::Table {
            name,
            alias,
            args,
            with_hints,
            version,
            with_ordinality,
            partitions,
            json_path,
            sample,
            index_hints,
        } = factor
        else {
            return ControlFlow::Continue(());
        };
        let [ObjectNamePart::Identifier(prefix), ObjectNamePart::Identifier(metric)] =
            name.0.as_slice()
        else {
            return ControlFlow::Continue(());
        };
        if !prefix.value.eq_ignore_ascii_case("metrics") {
            return ControlFlow::Continue(());
        }
        if prefix.quote_style.is_some()
            || metric.quote_style.is_some()
            || !valid_ident(&metric.value)
            || args.is_some()
            || !with_hints.is_empty()
            || version.is_some()
            || *with_ordinality
            || !partitions.is_empty()
            || json_path.is_some()
            || sample.is_some()
            || !index_hints.is_empty()
        {
            return ControlFlow::Break(ControlError::AccessDenied(
                "expected a plain metrics.<name> reference".into(),
            ));
        }
        let Some(definitions) = &mut self.definitions else {
            // pgwire Parse checks shape and namespace only. Execute must
            // resolve the current version, even if certification changed.
            name.0.remove(0);
            return ControlFlow::Continue(());
        };
        let key = &metric.value;
        if let Some(index) = definitions.iter().position(|d| d.name == *key) {
            self.used.push(definitions.swap_remove(index));
        }
        let Some(definition) = self.used.iter().find(|d| d.name == *key) else {
            return ControlFlow::Break(ControlError::MetricNotFound(key.clone()));
        };
        let Some(sql) = &definition.sql_text else {
            return ControlFlow::Break(invalid(&format!("{key} is a term, not a metric")));
        };
        let subquery = match metric_query(sql, &self.outer_ctes) {
            Ok(query) => query,
            Err(error) => return ControlFlow::Break(error),
        };
        let alias = alias.take().unwrap_or_else(|| TableAlias {
            explicit: true,
            name: metric.clone(),
            columns: vec![],
            at: None,
        });
        *factor = TableFactor::Derived {
            lateral: false,
            subquery,
            alias: Some(alias),
            sample: None,
        };
        ControlFlow::Continue(())
    }
}

fn expand(sql: &str, definitions: Option<Vec<Definition>>) -> Result<(String, Vec<Definition>)> {
    let (mut statement, _) = parse_statement(sql)?;
    let mut resolver = Resolver {
        definitions,
        used: vec![],
        outer_ctes: vec![],
    };
    if let ControlFlow::Break(error) = VisitMut::visit(&mut statement, &mut resolver) {
        return Err(error);
    }
    if resolver.definitions.is_some() && resolver.used.is_empty() {
        return Ok((sql.to_owned(), vec![]));
    }
    Ok((statement.to_string(), resolver.used))
}

pub async fn resolve_metrics(
    sql: &str,
    definitions: impl Future<Output = Result<Vec<Definition>>>,
) -> Result<(String, Vec<Definition>)> {
    // Ordinary queries incur no metadata read or extra parse. This is a
    // fast negative check only. Only the AST visitor can match a reference.
    if !sql.to_ascii_lowercase().contains("metrics") {
        return Ok((sql.to_string(), vec![]));
    }
    expand(sql, Some(definitions.await?))
}

pub fn guard_prepared_sql(namespace: &str, sql: &str) -> Result<()> {
    guard_prepared_with_attaches(namespace, sql, &[])
}

pub fn guard_prepared_with_attaches(namespace: &str, sql: &str, attaches: &[String]) -> Result<()> {
    crate::ai::check_sql(sql)?;
    if sql.to_ascii_lowercase().contains("metrics") {
        let (shape, _) = expand(sql, None)?;
        crate::service::guard_sql_with_attaches(namespace, &shape, attaches)?;
    } else {
        crate::service::guard_sql_with_attaches(namespace, sql, attaches)?;
    }
    Ok(())
}

/// The portable bundle includes the trust stamp for reference. Saving the
/// definition text elsewhere still creates a draft.
pub fn export_bundle(definitions: &[Definition]) -> String {
    use std::fmt::Write;
    let mut bundle = String::new();
    for definition in definitions {
        let _ = writeln!(bundle, "--- definition ---");
        let _ = write!(
            bundle,
            "status: {} · version {}",
            definition.status, definition.version
        );
        if let Some(at) = &definition.certified_at {
            let _ = write!(
                bundle,
                " · certified by {}, {at}",
                definition.certified_by.as_deref().unwrap_or("local")
            );
        }
        let _ = writeln!(bundle, "\n{}\n", definition.definition_text);
    }
    bundle
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric(sql: &str) -> String {
        format!(
            "name: revenue\nkind: metric\nmeaning: Kept orders\n  after refunds.\nsql:\n  {sql}"
        )
    }

    #[test]
    fn validate_text_and_require_portable_read_only_metrics() {
        let parsed = validate_definition("local", &metric("select * from orders")).unwrap();
        assert_eq!(parsed.meaning, "Kept orders\nafter refunds.");
        assert_eq!(parsed.sql_text.as_deref(), Some("select * from orders"));
        let term = "name: customer\nkind: term\nmeaning: Buyer";
        assert!(validate_definition("local", term)
            .unwrap()
            .sql_text
            .is_none());
        for text in [
            "",
            "name: x",
            "name: 5bad\nkind: term\nmeaning: hi",
            "name: x\nkind: metric\nmeaning: hi",
            "name: x\nkind: term\nmeaning:",
            "name: x\nkind: term\nmeaning: hi\nsql:\n  select 1",
        ] {
            assert!(validate_definition("local", text).is_err(), "{text}");
        }
        for sql in [
            "",
            "select 1; select 2",
            "delete from orders",
            "select * from ice.local.orders",
            "select * from other.orders",
            "select * from metrics.sales",
            "select 1 where exists (select * from metrics.revenue)",
            "select * from orders()",
            "select * from \"orders\"",
            "select 1 -- comment",
            "select * into new_table from orders",
            "select * from orders for update",
        ] {
            assert!(validate_definition("local", &metric(sql)).is_err(), "{sql}");
        }
    }

    #[tokio::test]
    async fn resolve_only_plain_table_factors_and_preserve_the_guard() {
        let sql = "select amount from orders";
        let definition = Definition {
            name: "revenue".into(),
            kind: "metric".into(),
            definition_text: metric(sql),
            meaning: "Kept orders".into(),
            sql_text: Some(sql.into()),
            status: "draft".into(),
            version: 2,
            id: "1".into(),
            created_by: None,
            certified_by: None,
            certified_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let load = || std::future::ready(Ok(vec![definition.clone()]));
        let (expanded, used) = resolve_metrics(
            "SELECT 'metrics.fake' FROM metrics.revenue, (SELECT * FROM metrics.revenue AS r) AS s",
            load(),
        )
        .await
        .unwrap();
        let (guarded, _) = guard_sql("local", &expanded).unwrap();
        assert_eq!(guarded, "SELECT 'metrics.fake' FROM (SELECT amount FROM ice.local.orders) AS revenue, (SELECT * FROM (SELECT amount FROM ice.local.orders) AS r) AS s");
        assert_eq!(used.len(), 1);
        for sql in [
            "select * from metrics.`revenue`",
            "select * from metrics.revenue()",
            "select * from metrics.revenue -- nope",
            "select * from metrics.revenue; select 2",
            "with orders as (select 0 as amount) select * from metrics.revenue",
        ] {
            assert!(resolve_metrics(sql, load()).await.is_err(), "{sql}");
        }
        let (expanded, _) = resolve_metrics("select * from metrics.revenue, other.orders", load())
            .await
            .unwrap();
        assert!(guard_sql("local", &expanded).is_err());
        assert!(
            guard_prepared_sql("local", "select * from metrics.revenue where amount > $1").is_ok()
        );
        assert!(
            guard_prepared_sql("local", "select * from metrics.revenue, other.orders").is_err()
        );
    }
}
