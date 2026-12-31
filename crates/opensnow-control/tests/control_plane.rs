use std::{collections::{BTreeSet, HashMap}, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Instant};
use arrow::{array::{Int64Array, StringArray}, record_batch::RecordBatch};
use iceberg::{Catalog, Namespace, NamespaceIdent, TableCommit, TableCreation, TableIdent, table::Table};
use opensnow_control::{ControlError, ControlPlane, ControlStore, CostRecordStatus, Role, TenantStatus, TokenScope};
use opensnow_storage::CatalogConfig;
use sqlx::ConnectOptions;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

struct Fixture {
    plane: ControlPlane,
    storage: Arc<opensnow_storage::StorageCatalog>,
    db: String,
    _temp: tempfile::TempDir,
}

impl Fixture {
    async fn teardown(self) -> TestResult {
        let mut admin = sqlx::postgres::PgConnectOptions::new().host("localhost").port(5433).username("postgres").database("postgres").connect().await?;
        sqlx::query(&format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.db)).execute(&mut admin).await?;
        Ok(())
    }
}

fn ids(batches: &[RecordBatch]) -> BTreeSet<i64> {
    batches.iter().flat_map(|b| b.column(0).as_any().downcast_ref::<Int64Array>().unwrap().values().to_vec()).collect()
}

fn texts(batches: &[RecordBatch]) -> Vec<String> {
    batches.iter().flat_map(|b| {
        b.column(0).as_any().downcast_ref::<StringArray>().unwrap().iter().map(|v| v.unwrap().to_string()).collect::<Vec<_>>()
    }).collect()
}

async fn setup(label: &str) -> Result<Option<Fixture>, Box<dyn std::error::Error + Send + Sync>> {
    let mut admin = match sqlx::postgres::PgConnectOptions::new().host("localhost").port(5433).username("postgres").database("postgres").connect().await {
        Ok(c) => c,
        Err(error) => {
            let unreachable = matches!(&error, sqlx::Error::Io(io) if matches!(io.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut |
                std::io::ErrorKind::NetworkUnreachable | std::io::ErrorKind::HostUnreachable));
            if unreachable {
                println!("SKIP control plane {label}: Postgres unreachable: {error}");
                return Ok(None);
            }
            return Err(error.into());
        }
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let db = format!("opensnow_ctrl_{label}_{}", &suffix[..8]);
    sqlx::query(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)")).execute(&mut admin).await?;
    sqlx::query(&format!("CREATE DATABASE {db}")).execute(&mut admin).await?;
    let uri = format!("postgres://postgres@localhost:5433/{db}");
    let pool = sqlx::PgPool::connect(&uri).await?;
    let store = ControlStore::new(pool);
    store.ensure_schema().await?;
    store.ensure_schema().await?;
    let temp = tempfile::tempdir()?;
    let storage = CatalogConfig::postgres("control-test", uri.clone(), temp.path().join("warehouse")).connect().await
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e })?;
    let storage = Arc::new(storage);
    let plane = ControlPlane::new(store, storage.clone());
    Ok(Some(Fixture { plane, storage, db, _temp: temp }))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provisioning_creates_tenant_admin_and_token_under_five_seconds() -> TestResult {
    let Some(fx) = setup("prov").await? else { return Ok(()); };
    let start = Instant::now();
    let p = fx.plane.provision_tenant("acme", "admin@acme.test", "s3cret-admin-pass", Some(1_000_000), None, None).await?;
    let elapsed = start.elapsed();
    println!("provisioning elapsed: {elapsed:?}");
    assert!(elapsed.as_secs() < 5, "provisioning took {elapsed:?}");
    assert_eq!(p.tenant.name, "acme");
    assert_eq!(p.tenant.status, TenantStatus::Active);
    assert_eq!(p.admin_user.login, "admin@acme.test");
    assert_eq!(p.admin_user.role, Role::Admin);
    let stored = fx.plane.store().stored_token_hash(&p.tenant.id, &p.token_record.id).await?.expect("token row");
    assert_ne!(stored, p.token);
    assert!(!stored.contains(&p.token));
    assert!(fx.plane.authenticate_token(&p.token).await.is_ok());
    assert!(fx.plane.is_registered(&p.tenant.id).await);
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_token_and_password_outcomes() -> TestResult {
    let Some(fx) = setup("auth").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("acme", "admin@acme.test", "s3cret-admin-pass", None, None, None).await?;
    assert!(fx.plane.authenticate_token(&p.token).await.is_ok());
    assert!(matches!(fx.plane.authenticate_token("osn_wrong").await, Err(ControlError::AuthFailed)));
    assert!(matches!(fx.plane.authenticate_token("").await, Err(ControlError::AuthFailed)));
    assert!(fx.plane.authenticate_password("acme", "admin@acme.test", "s3cret-admin-pass").await.is_ok());
    assert!(matches!(fx.plane.authenticate_password("acme", "admin@acme.test", "wrong-pass").await, Err(ControlError::AuthFailed)));
    assert!(matches!(fx.plane.authenticate_password("acme", "ghost@acme.test", "s3cret-admin-pass").await, Err(ControlError::AuthFailed)));
    let short = fx.plane.issue_token(&p.tenant.id, &p.admin_user.id, vec![TokenScope::Read], Some(3600)).await?;
    assert!(fx.plane.authenticate_token(&short.token).await.is_ok());
    fx.plane.revoke_token(&p.tenant.id, &short.record.id).await?;
    assert!(matches!(fx.plane.authenticate_token(&short.token).await, Err(ControlError::AuthFailed)));
    let expired = fx.plane.issue_token(&p.tenant.id, &p.admin_user.id, vec![TokenScope::Read], Some(-3600)).await?;
    assert!(matches!(fx.plane.authenticate_token(&expired.token).await, Err(ControlError::AuthFailed)));
    let read_only = fx.plane.issue_token(&p.tenant.id, &p.admin_user.id, vec![], None).await?;
    assert_eq!(read_only.record.scopes, vec![TokenScope::Read]);
    assert!(matches!(
        fx.plane.execute_authenticated(&read_only.token, "CREATE TABLE events (id BIGINT NOT NULL)").await,
        Err(ControlError::AccessDenied(_))
    ));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolation_between_tenants() -> TestResult {
    let Some(fx) = setup("iso").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    let b = fx.plane.provision_tenant("tenant-b", "admin@b.test", "pass-b-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1), (2), (3)").await?;
    fx.plane.execute_authenticated(&b.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&b.token, "INSERT INTO events VALUES (7), (8)").await?;
    let a_rows = fx.plane.execute_authenticated(&a.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&a_rows.batches), BTreeSet::from([1, 2, 3]));
    let b_rows = fx.plane.execute_authenticated(&b.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&b_rows.batches), BTreeSet::from([7, 8]));
    assert_eq!(fx.plane.list_tables(&a.token).await?, vec!["events".to_string()]);
    assert_eq!(fx.plane.list_tables(&b.token).await?, vec!["events".to_string()]);
    let cross = format!("SELECT id FROM ice.{}.events", a.tenant.namespace);
    assert!(fx.plane.execute_authenticated(&b.token, &cross).await.is_err());
    let bare_cross = fx.plane.execute_authenticated(&b.token, &format!("SELECT id FROM {}.events", a.tenant.namespace)).await;
    assert!(bare_cross.is_err());
    assert!(matches!(fx.plane.execute_authenticated(&a.token, &format!("SELECT id FROM ice.{}.events", b.tenant.namespace)).await, Err(ControlError::AccessDenied(_))));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cte_queries_run_through_execute_authenticated() -> TestResult {
    // Issue #35, end to end: a CTE reference names the query's own
    // derived result, not a stored table. Before the AST guard, the
    // qualifier rewrote it to a tenant table and the query failed
    // with table-not-found on every guarded path.
    let Some(fx) = setup("cte").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1), (2), (3)").await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE labels (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO labels VALUES (2), (3), (4)").await?;

    // A single CTE over a real table.
    let rows = fx.plane.execute_authenticated(&a.token,
        "WITH recent AS (SELECT id FROM events WHERE id > 1) SELECT id FROM recent").await?;
    assert_eq!(ids(&rows.batches), BTreeSet::from([2, 3]));

    // The same CTE referenced twice, and a CTE joined to a real table.
    let rows = fx.plane.execute_authenticated(&a.token,
        "WITH recent AS (SELECT id FROM events) SELECT id FROM recent UNION ALL SELECT id FROM recent").await?;
    assert_eq!(rows.outcome.rows_returned, 6);
    let rows = fx.plane.execute_authenticated(&a.token,
        "WITH recent AS (SELECT id FROM events) SELECT recent.id FROM recent JOIN labels ON recent.id = labels.id").await?;
    assert_eq!(ids(&rows.batches), BTreeSet::from([2, 3]));

    // A nested CTE.
    let rows = fx.plane.execute_authenticated(&a.token,
        "WITH outer_cte AS (WITH inner_cte AS (SELECT id FROM events WHERE id < 3) SELECT id FROM inner_cte) SELECT id FROM outer_cte").await?;
    assert_eq!(ids(&rows.batches), BTreeSet::from([1, 2]));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quoted_identifiers_do_not_bypass_tenant_isolation() -> TestResult {
    // Issue #23 audit reproduction, end to end: before the fix, the
    // quoted forms below passed the guard unchanged and executed
    // against the shared catalog.
    let Some(fx) = setup("quote").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    let b = fx.plane.provision_tenant("tenant-b", "admin@b.test", "pass-b-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1), (2), (3)").await?;
    fx.plane.execute_authenticated(&b.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&b.token, "INSERT INTO events VALUES (7), (8)").await?;
    // Quoted cross-tenant read, the audit's exact shape.
    let quoted_cross = format!(r#"SELECT id FROM "ice"."{}"."events""#, a.tenant.namespace);
    assert!(matches!(fx.plane.execute_authenticated(&b.token, &quoted_cross).await, Err(ControlError::AccessDenied(_))));
    // Quoted read of the caller's own namespace is also rejected:
    // the guard never emits quoted names.
    let quoted_own = format!(r#"SELECT id FROM "ice"."{}"."events""#, b.tenant.namespace);
    assert!(matches!(fx.plane.execute_authenticated(&b.token, &quoted_own).await, Err(ControlError::AccessDenied(_))));
    // A quoted branch inside a UNION ALL does not slip through.
    let quoted_union = format!(r#"SELECT id FROM events UNION ALL SELECT id FROM "ice"."{}"."events""#, a.tenant.namespace);
    assert!(matches!(fx.plane.execute_authenticated(&b.token, &quoted_union).await, Err(ControlError::AccessDenied(_))));
    // Both tenants' plain reads still work and stay separate.
    let a_rows = fx.plane.execute_authenticated(&a.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&a_rows.batches), BTreeSet::from([1, 2, 3]));
    let b_rows = fx.plane.execute_authenticated(&b.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&b_rows.batches), BTreeSet::from([7, 8]));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn comma_joins_do_not_bypass_tenant_isolation() -> TestResult {
    // Issue #22 audit reproduction, end to end: before the fix, a
    // comma separated FROM list let a second table reference pass the
    // guard unchecked, so a cross-tenant read and an INSERT INTO ...
    // SELECT copy both succeeded against the shared catalog.
    let Some(fx) = setup("comma").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    let b = fx.plane.provision_tenant("tenant-b", "admin@b.test", "pass-b-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1), (2), (3)").await?;
    fx.plane.execute_authenticated(&b.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&b.token, "INSERT INTO events VALUES (7), (8)").await?;
    fx.plane.execute_authenticated(&b.token, "CREATE TABLE notes (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&b.token, "INSERT INTO notes VALUES (7)").await?;
    // Cross-tenant comma reads, three part and two part forms.
    let cross = format!("SELECT id FROM notes, ice.{}.events", a.tenant.namespace);
    assert!(matches!(fx.plane.execute_authenticated(&b.token, &cross).await, Err(ControlError::AccessDenied(_))));
    let cross_bare = format!("SELECT id FROM notes, {}.events", a.tenant.namespace);
    assert!(matches!(fx.plane.execute_authenticated(&b.token, &cross_bare).await, Err(ControlError::AccessDenied(_))));
    // The exfiltration copy is denied and no rows move.
    let exfil = format!("INSERT INTO events SELECT id FROM notes, ice.{}.events", a.tenant.namespace);
    assert!(matches!(fx.plane.execute_authenticated(&b.token, &exfil).await, Err(ControlError::AccessDenied(_))));
    let b_rows = fx.plane.execute_authenticated(&b.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&b_rows.batches), BTreeSet::from([7, 8]));
    // The victim still reads its own rows, untouched.
    let a_rows = fx.plane.execute_authenticated(&a.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&a_rows.batches), BTreeSet::from([1, 2, 3]));
    // An own tables comma join returns the joined rows.
    let joined = fx.plane.execute_authenticated(&b.token, "SELECT events.id FROM events, notes WHERE events.id = notes.id").await?;
    assert_eq!(ids(&joined.batches), BTreeSet::from([7]));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn suspend_blocks_and_unsuspend_restores() -> TestResult {
    let Some(fx) = setup("susp").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    let b = fx.plane.provision_tenant("tenant-b", "admin@b.test", "pass-b-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (42)").await?;
    fx.plane.suspend_tenant(&a.tenant.id).await?;
    assert!(matches!(fx.plane.authenticate_token(&a.token).await, Err(ControlError::AuthFailed)));
    assert!(fx.plane.execute_authenticated(&a.token, "SELECT id FROM events").await.is_err());
    assert!(fx.plane.authenticate_token(&b.token).await.is_ok());
    fx.plane.unsuspend_tenant(&a.tenant.id).await?;
    let rows = fx.plane.execute_authenticated(&a.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&rows.batches), BTreeSet::from([42]));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_removes_access_and_engine_registration() -> TestResult {
    let Some(fx) = setup("del").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    let b = fx.plane.provision_tenant("tenant-b", "admin@b.test", "pass-b-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&b.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.delete_tenant(&a.tenant.id).await?;
    assert!(matches!(fx.plane.authenticate_token(&a.token).await, Err(ControlError::AuthFailed)));
    assert!(!fx.plane.is_registered(&a.tenant.id).await);
    let gone = fx.plane.store().get_tenant_by_id(&a.tenant.id).await?.expect("tombstone");
    assert_eq!(gone.status, TenantStatus::Deleted);
    assert!(fx.plane.authenticate_token(&b.token).await.is_ok());
    fx.plane.execute_authenticated(&b.token, "INSERT INTO events VALUES (9)").await?;
    let rows = fx.plane.execute_authenticated(&b.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&rows.batches), BTreeSet::from([9]));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cost_cap_enforced_through_authenticated_path() -> TestResult {
    let Some(fx) = setup("caps").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("capped", "admin@capped.test", "pass-capped", Some(2), None, None).await?;
    fx.plane.execute_authenticated(&p.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&p.token, "INSERT INTO events VALUES (1), (2), (3)").await?;
    let err = fx.plane.execute_authenticated(&p.token, "SELECT id FROM events").await.unwrap_err();
    assert!(matches!(err, ControlError::CostCapExceeded), "{err}");
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_tenant_name_rejected_and_original_unaffected() -> TestResult {
    let Some(fx) = setup("dup").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("acme", "admin@acme.test", "s3cret-admin-pass", None, None, None).await?;
    let dup = fx.plane.provision_tenant("acme", "other@acme.test", "other-pass-123", None, None, None).await;
    assert!(matches!(dup, Err(ControlError::DuplicateTenant)));
    assert!(fx.plane.authenticate_token(&p.token).await.is_ok());
    let member = fx.plane.create_user(&p.tenant.id, "dev@acme.test", "dev-pass-123", Role::Member).await?;
    assert_eq!(member.role, Role::Member);
    assert!(matches!(
        fx.plane.create_user(&p.tenant.id, "dev@acme.test", "dev-pass-456", Role::Member).await,
        Err(ControlError::DuplicateUser)
    ));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metering_records_read_back_in_dollars_per_tenant() -> TestResult {
    let Some(fx) = setup("meter").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("acme", "admin@acme.test", "s3cret-admin-pass", None, None, None).await?;
    let b = fx.plane.provision_tenant("other", "admin@other.test", "s3cret-other-pass", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1), (2), (3)").await?;
    let selected = fx.plane.execute_authenticated(&a.token, "SELECT id FROM events").await?;
    assert_eq!(selected.outcome.rows_returned, 3);
    assert!(selected.outcome.cost_dollars >= 0.0);
    // A query that fails inside the engine still executed and is metered.
    assert!(fx.plane.execute_authenticated(&a.token, "SELECT id FROM missing_table").await.is_err());

    let records = fx.plane.cost_records(&a.token).await?;
    assert_eq!(records.len(), 4);
    assert_eq!(records.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    assert_eq!(records[2].status, CostRecordStatus::Completed);
    assert_eq!(records[2].rows_returned, 3);
    assert_eq!(records[3].status, CostRecordStatus::Failed);
    for record in &records {
        // Dollar math from docs/METERING.md: vCPU-seconds at the default
        // internal cost rate of $0.0504 per vCPU-hour (COST-MODEL.md).
        let expected = record.vcpu_seconds / 3600.0 * 0.0504;
        assert!((record.cost_dollars - expected).abs() < 1e-12, "{record:?}");
        assert_eq!(record.tenant, a.tenant.id);
    }
    // Read-back is idempotent: a second read syncs nothing twice.
    assert_eq!(fx.plane.cost_records(&a.token).await?.len(), 4);
    // Durability: the rows are in Postgres, not only in the engine.
    let stored = fx.plane.store().list_cost_records(&a.tenant.id).await?;
    assert_eq!(stored.len(), 4);
    assert_eq!(stored[2].rows_returned, 3);

    let summary = fx.plane.cost_summary(&a.token).await?;
    assert_eq!(summary.record_count, 4);
    assert_eq!(summary.total_rows_returned, records.iter().map(|r| r.rows_returned).sum::<u64>());
    let expected_dollars: f64 = records.iter().map(|r| r.cost_dollars).sum();
    assert!((summary.total_cost_dollars - expected_dollars).abs() < 1e-9);

    // The other tenant sees none of this, and a bad token fails opaque.
    assert!(fx.plane.cost_records(&b.token).await?.is_empty());
    assert_eq!(fx.plane.cost_summary(&b.token).await?.record_count, 0);
    assert!(matches!(fx.plane.cost_records("osn_not_a_real_token").await, Err(ControlError::AuthFailed)));
    assert!(matches!(fx.plane.cost_summary("osn_not_a_real_token").await, Err(ControlError::AuthFailed)));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutations_use_writer_snapshots_and_metering() -> TestResult {
    let Some(fx) = setup("mutations").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("mutations", "admin@mutations.test", "s3cret-admin-pass", None, None, None).await?;
    let storage = &fx.storage;
    let namespace = p.tenant.namespace.as_str();
    for sql in [
        "CREATE TABLE events (id BIGINT NOT NULL, value BIGINT)",
        "INSERT INTO events VALUES (1, 10), (2, 20), (3, NULL)",
        "INSERT INTO events VALUES (4, 40), (5, 50)",
        "CREATE TABLE incoming (id BIGINT NOT NULL, value BIGINT)",
        "INSERT INTO incoming VALUES (2, 200), (3, 300), (6, 60)",
    ] { fx.plane.execute_authenticated(&p.token, sql).await?; }
    let ident = iceberg::TableIdent::from_strs([namespace, "events"])?;
    let cases: &[(&str, &[(i64, i64)])] = &[
        ("MERGE INTO events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN UPDATE SET e.value = i.value WHEN NOT MATCHED THEN INSERT (id, value) VALUES (i.id, i.value)", &[(1, 10), (2, 200), (3, 300), (4, 40), (5, 50), (6, 60)]),
        ("MERGE INTO events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED AND e.value >= 300 THEN DELETE WHEN MATCHED THEN UPDATE SET e.value = i.value", &[(1, 10), (2, 200), (4, 40), (5, 50), (6, 60)]),
        ("UPDATE events AS e SET value = i.value + 1 FROM incoming AS i WHERE e.id = i.id", &[(1, 10), (2, 201), (4, 40), (5, 50), (6, 61)]),
        ("UPDATE events SET value = value + 1 WHERE id = 1", &[(1, 11), (2, 201), (4, 40), (5, 50), (6, 61)]),
        ("DELETE FROM events WHERE id = 5", &[(1, 11), (2, 201), (4, 40), (6, 61)]),
        ("MERGE INTO events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED AND e.id = 2 THEN UPDATE SET e.value = i.value WHEN MATCHED AND e.id = 6 THEN DELETE WHEN NOT MATCHED THEN INSERT (id, value) VALUES (i.id, i.value)", &[(1, 11), (2, 200), (3, 300), (4, 40)]),
    ];
    for (sql, expected) in cases {
        let before = storage.snapshots(&ident).await?;
        let result = fx.plane.execute_authenticated(&p.token, sql).await?;
        assert!(result.batches.is_empty());
        assert_eq!(result.outcome.cost_units_charged, 0);
        let records = fx.plane.cost_records(&p.token).await?;
        let record = records.last().unwrap();
        assert_eq!(record.seq, result.outcome.cost_record_seq);
        assert_eq!(record.status, opensnow_engine::CostRecordStatus::Completed);
        assert_eq!(record.rows_returned, 0);
        assert_eq!(record.bytes_returned, 0);
        assert_eq!(record.elapsed, result.outcome.elapsed);
        assert_eq!(storage.snapshots(&ident).await?.len(), before.len() + 1, "{sql}");
        let rows = fx.plane.execute_authenticated(&p.token, "SELECT id, value FROM events ORDER BY id").await?;
        let actual: Vec<(i64, i64)> = rows.batches.iter().flat_map(|batch| {
            let ids = batch.column(0).as_any().downcast_ref::<arrow::array::Int64Array>().unwrap();
            let values = batch.column(1).as_any().downcast_ref::<arrow::array::Int64Array>().unwrap();
            (0..batch.num_rows()).map(|i| (ids.value(i), values.value(i))).collect::<Vec<_>>()
        }).collect();
        assert_eq!(&actual, expected, "{sql}");
    }
    let before = storage.snapshots(&ident).await?;
    for sql in ["UPDATE events SET value = 0 WHERE id > 100", "DELETE FROM events WHERE id > 100",
        "MERGE INTO events AS e USING incoming AS i ON false WHEN MATCHED THEN DELETE"] {
        fx.plane.execute_authenticated(&p.token, sql).await?;
        assert_eq!(storage.snapshots(&ident).await?, before);
    }
    let original = fx.plane.execute_authenticated(&p.token, "SELECT id, value FROM events ORDER BY id").await?.batches;
    fx.plane.execute_authenticated(&p.token, "INSERT INTO incoming VALUES (2, 201)").await?;
    let error = fx.plane.execute_authenticated(&p.token, "MERGE INTO events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN UPDATE SET e.value = i.value").await.unwrap_err();
    assert!(error.to_string().contains("more than once"), "{error}");
    assert_eq!(storage.snapshots(&ident).await?, before);
    let records = fx.plane.cost_records(&p.token).await?;
    assert_eq!(records.last().unwrap().status, opensnow_engine::CostRecordStatus::Failed);
    assert_eq!(fx.plane.execute_authenticated(&p.token, "SELECT id, value FROM events ORDER BY id").await?.batches, original);
    let other = fx.plane.provision_tenant("other", "admin@other.test", "s3cret-admin-pass", None, None, None).await?;
    for sql in [
        format!("MERGE INTO {}.events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN DELETE", other.tenant.namespace),
        format!("MERGE INTO events AS e USING {}.incoming AS i ON e.id = i.id WHEN MATCHED THEN DELETE", other.tenant.namespace),
        format!("UPDATE {}.events SET value = 0", other.tenant.namespace),
        format!("DELETE FROM {}.events", other.tenant.namespace),
    ] {
        assert!(matches!(fx.plane.execute_authenticated(&p.token, &sql).await, Err(ControlError::AccessDenied(_))));
    }
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutation_checks_cap_before_storage_runs() -> TestResult {
    let Some(fx) = setup("mutationcap").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("mutationcap", "admin@cap.test", "s3cret-admin-pass", Some(0), None, None).await?;
    for sql in [
        "DELETE FROM missing WHERE id = 1",
        "UPDATE missing SET id = 1",
        "MERGE INTO missing AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN DELETE",
    ] {
        assert!(matches!(fx.plane.execute_authenticated(&p.token, sql).await,
            Err(ControlError::CostCapExceeded)));
    }
    assert!(fx.plane.cost_records(&p.token).await?.is_empty());
    fx.teardown().await
}

#[derive(Debug)]
struct FlakyCatalog {
    inner: Arc<dyn Catalog>,
    armed: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl Catalog for FlakyCatalog {
    async fn list_namespaces(&self, parent: Option<&NamespaceIdent>) -> iceberg::Result<Vec<NamespaceIdent>> {
        if self.armed.swap(false, Ordering::SeqCst) {
            return Err(iceberg::Error::new(iceberg::ErrorKind::Unexpected, "injected transient catalog failure"));
        }
        self.inner.list_namespaces(parent).await
    }

    async fn create_namespace(&self, namespace: &NamespaceIdent, properties: HashMap<String, String>) -> iceberg::Result<Namespace> {
        self.inner.create_namespace(namespace, properties).await
    }

    async fn get_namespace(&self, namespace: &NamespaceIdent) -> iceberg::Result<Namespace> {
        self.inner.get_namespace(namespace).await
    }

    async fn namespace_exists(&self, namespace: &NamespaceIdent) -> iceberg::Result<bool> {
        self.inner.namespace_exists(namespace).await
    }

    async fn update_namespace(&self, namespace: &NamespaceIdent, properties: HashMap<String, String>) -> iceberg::Result<()> {
        self.inner.update_namespace(namespace, properties).await
    }

    async fn drop_namespace(&self, namespace: &NamespaceIdent) -> iceberg::Result<()> {
        self.inner.drop_namespace(namespace).await
    }

    async fn list_tables(&self, namespace: &NamespaceIdent) -> iceberg::Result<Vec<TableIdent>> {
        self.inner.list_tables(namespace).await
    }

    async fn create_table(&self, namespace: &NamespaceIdent, creation: TableCreation) -> iceberg::Result<Table> {
        self.inner.create_table(namespace, creation).await
    }

    async fn load_table(&self, table: &TableIdent) -> iceberg::Result<Table> {
        self.inner.load_table(table).await
    }

    async fn drop_table(&self, table: &TableIdent) -> iceberg::Result<()> {
        self.inner.drop_table(table).await
    }

    async fn purge_table(&self, table: &TableIdent) -> iceberg::Result<()> {
        self.inner.purge_table(table).await
    }

    async fn table_exists(&self, table: &TableIdent) -> iceberg::Result<bool> {
        self.inner.table_exists(table).await
    }

    async fn rename_table(&self, src: &TableIdent, dest: &TableIdent) -> iceberg::Result<()> {
        self.inner.rename_table(src, dest).await
    }

    async fn register_table(&self, table: &TableIdent, metadata_location: String) -> iceberg::Result<Table> {
        self.inner.register_table(table, metadata_location).await
    }

    async fn update_table(&self, commit: TableCommit) -> iceberg::Result<Table> {
        self.inner.update_table(commit).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_use_retries_after_catalog_failure_on_restart() -> TestResult {
    let Some(fx) = setup("retry").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1), (2)").await?;
    assert_eq!(fx.plane.store().list_cost_records(&a.tenant.id).await?.len(), 2);

    let armed = Arc::new(AtomicBool::new(false));
    let storage = fx.storage.with_catalog(Arc::new(FlakyCatalog {
        inner: fx.storage.catalog.clone(),
        armed: armed.clone(),
    })).await?;
    let store = ControlStore::new(fx.plane.store().pool().clone());
    let plane = ControlPlane::new(store, Arc::new(storage));
    assert!(!plane.is_registered(&a.tenant.id).await);

    armed.store(true, Ordering::SeqCst);
    let query = "SELECT id FROM events";
    let err = plane.execute_authenticated(&a.token, query).await.unwrap_err();
    assert!(err.to_string().contains("injected transient catalog failure"), "{err}");
    assert!(!plane.is_registered(&a.tenant.id).await);

    let selected = plane.execute_authenticated(&a.token, query).await?;
    assert_eq!(ids(&selected.batches), BTreeSet::from([1, 2]));
    assert_eq!(selected.outcome.cost_record_seq, 3);
    assert!(plane.is_registered(&a.tenant.id).await);
    fx.teardown().await
}

/// A fresh ControlPlane over the same Postgres database and the same
/// warehouse directory. This is a hosted restart: its engine starts
/// empty, so no tenant is registered in it.
async fn fresh_plane(fx: &Fixture) -> Result<ControlPlane, Box<dyn std::error::Error + Send + Sync>> {
    let uri = format!("postgres://postgres@localhost:5433/{}", fx.db);
    let pool = sqlx::PgPool::connect(&uri).await?;
    let store = ControlStore::new(pool);
    store.ensure_schema().await?;
    let storage = CatalogConfig::postgres("control-test", uri.clone(), fx._temp.path().join("warehouse")).connect().await
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e })?;
    Ok(ControlPlane::new(store, Arc::new(storage)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tenants_survive_a_hosted_restart() -> TestResult {
    let Some(fx) = setup("restart").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    let b = fx.plane.provision_tenant("tenant-b", "admin@b.test", "pass-b-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL, value BIGINT)").await?;
    fx.plane.execute_authenticated(&a.token, "INSERT INTO events VALUES (1, 10), (2, 20)").await?;
    fx.plane.execute_authenticated(&b.token, "CREATE TABLE events (id BIGINT NOT NULL, value BIGINT)").await?;
    fx.plane.execute_authenticated(&b.token, "INSERT INTO events VALUES (7, 70)").await?;
    let c = fx.plane.provision_tenant("tenant-c", "admin@c.test", "pass-c-admin", None, None, None).await?;
    fx.plane.suspend_tenant(&c.tenant.id).await?;
    // The pre-restart cost records are durable in Postgres.
    assert_eq!(fx.plane.store().list_cost_records(&a.tenant.id).await?.len(), 2);

    // Restart: a fresh plane over the same store and warehouse.
    let plane2 = fresh_plane(&fx).await?;
    assert!(!plane2.is_registered(&a.tenant.id).await);
    assert!(!plane2.is_registered(&b.tenant.id).await);

    // The original token runs SQL with no re-provisioning, and the
    // row written before the restart reads back.
    let selected = plane2.execute_authenticated(&a.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&selected.batches), BTreeSet::from([1, 2]));
    assert_eq!(selected.outcome.cost_record_seq, 3);
    assert!(plane2.is_registered(&a.tenant.id).await);

    // Writes work after the restart, including a storage-writer
    // mutation, which produces exactly one cost record: its sequence
    // advances by one from the insert before it.
    let inserted = plane2.execute_authenticated(&a.token, "INSERT INTO events VALUES (3, 30)").await?;
    let updated = plane2.execute_authenticated(&a.token, "UPDATE events SET value = value + 1 WHERE id = 1").await?;
    assert_eq!(updated.outcome.cost_record_seq, inserted.outcome.cost_record_seq + 1);
    let rows = plane2.execute_authenticated(&a.token, "SELECT id, value FROM events ORDER BY id").await?;
    let actual: Vec<(i64, i64)> = rows.batches.iter().flat_map(|batch| {
        let ids_col = batch.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
        let values = batch.column(1).as_any().downcast_ref::<Int64Array>().unwrap();
        (0..batch.num_rows()).map(|i| (ids_col.value(i), values.value(i))).collect::<Vec<_>>()
    }).collect();
    assert_eq!(actual, vec![(1, 11), (2, 20), (3, 30)]);

    // The second pre-restart tenant also self-heals, and isolation
    // holds: it sees only its own rows.
    let b_rows = plane2.execute_authenticated(&b.token, "SELECT id FROM events").await?;
    assert_eq!(ids(&b_rows.batches), BTreeSet::from([7]));
    assert!(plane2.is_registered(&b.tenant.id).await);

    // Cost records written before the restart still read back.
    assert_eq!(plane2.cost_records(&a.token).await?.len(), 6);

    // A tenant suspended before the restart stays dead after it and
    // is never lazily registered.
    assert!(matches!(plane2.execute_authenticated(&c.token, "SELECT id FROM events").await, Err(ControlError::AuthFailed)));
    assert!(!plane2.is_registered(&c.tenant.id).await);
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn definitions_follow_tenant_role_scope_and_version_across_restart() -> TestResult {
    let Some(fx) = setup("defs").await? else { return Ok(()); };
    let plane = &fx.plane;
    let a = plane.provision_tenant("alpha", "tom", "admin-password", None, None, None).await?;
    let b = plane.provision_tenant("bravo", "bob", "other-password", None, None, None).await?;
    let member = plane.create_user(&a.tenant.id, "ana", "member-password", Role::Member).await?;
    let write = plane.issue_token(&a.tenant.id, &member.id, vec![TokenScope::Write], None).await?.token;
    let read = plane.sign_in("alpha", "tom", "admin-password").await?.token;
    let text = "name: total\nkind: metric\nmeaning: Count events\nsql:\n  SELECT COUNT(*) AS n FROM events";
    let sql = "SELECT * FROM metrics.total";
    for bad in ["bad text", "name: x-1\nkind: term\nmeaning: broken", "name: wrong\nkind: unknown\nmeaning: test"] {
        assert!(plane.save_definition(&write, None, bad).await.is_err());
    }
    for bad in ["SELECT 1; SELECT 2", "UPDATE events SET id=0", "SELECT * FROM other.events",
                "SELECT * FROM metrics.total", "SELECT * FROM events()"] {
        assert!(plane.save_definition(&write, None, &format!("name: bad\nkind: metric\nmeaning: Test\nsql:\n  {bad}")).await.is_err());
    }
    assert!(matches!(plane.save_definition(&read, None, text).await, Err(ControlError::AccessDenied(_))));
    assert!(plane.list_definitions(&read).await?.is_empty());
    let first = plane.save_definition(&write, None, text).await?;
    assert_eq!(first.version, 1);
    assert_eq!(first.status, "draft");
    assert_eq!(first.created_by.as_deref(), Some("ana"));
    assert!(plane.save_definition(&write, None, text).await.is_err());
    assert_eq!(plane.get_definition(&read, "total").await?.definition_text, text);
    assert!(plane.list_definitions(&b.token).await?.is_empty());
    assert!(matches!(plane.save_definition(&b.token, Some(&first.id), text).await, Err(ControlError::NotFound)));
    assert!(matches!(plane.get_definition(&b.token, "total").await, Err(ControlError::NotFound)));
    assert!(matches!(plane.certify_definition(&b.token, "total", "governed").await, Err(ControlError::NotFound)));
    assert!(matches!(plane.delete_definition(&b.token, "total").await, Err(ControlError::NotFound)));
    let missing = plane.execute_authenticated(&b.token, sql).await.unwrap_err();
    assert_eq!(missing.to_string(), "metric total not found");
    assert!(plane.cost_records(&b.token).await?.is_empty());
    for token in [&read, &write] {
        for status in ["governed", "draft"] {
            assert!(matches!(plane.certify_definition(token, "total", status).await, Err(ControlError::AccessDenied(_))));
        }
    }
    plane.execute_authenticated(&a.token, "CREATE TABLE events (id BIGINT NOT NULL)").await?;
    let draft = plane.execute_authenticated(&read, sql).await?;
    assert_eq!(draft.definitions_used, vec![first.reference()]);
    let cert = plane.certify_definition(&a.token, "total", "governed").await?;
    assert_eq!(cert.certified_by.as_deref(), Some("tom"));
    assert!(cert.certified_at.is_some());
    assert!(matches!(plane.delete_definition(&write, "total").await, Err(ControlError::AccessDenied(_))));
    assert!(plane.save_definition(&write, Some(&cert.id), "invalid").await.is_err());
    let restarted = fresh_plane(&fx).await?;
    restarted.store().ensure_schema().await?;
    let run = restarted.execute_authenticated(&read, sql).await?;
    assert_eq!(run.definitions_used, vec![cert.reference()]);
    let records = restarted.cost_records(&read).await?;
    assert_eq!(records.len(), 3);
    assert!(records[0].metric_refs.is_empty());
    assert_eq!(records[1].metric_refs, draft.definitions_used);
    assert_eq!(records[2].metric_refs, run.definitions_used);
    assert!(records[2].sql.as_deref().unwrap().contains(&format!("ice.{}.events", a.tenant.namespace)));
    assert!(!records[2].sql.as_deref().unwrap().contains("metrics.total"));
    let edited = restarted.save_definition(&write, Some(&first.id), text).await?;
    assert_eq!(edited.version, 2);
    assert_eq!(edited.status, "draft");
    assert!(edited.certified_by.is_none() && edited.certified_at.is_none());
    assert!(restarted.delete_definition(&read, "total").await.is_err());
    restarted.delete_definition(&write, "total").await?;
    restarted.save_definition(&write, None, "name: refund\nkind: term\nmeaning: Returned funds").await?;
    let err = restarted.execute_authenticated(&read, "select * from metrics.refund").await.unwrap_err();
    assert!(err.to_string().contains("refund is a term"));
    restarted.certify_definition(&a.token, "refund", "governed").await?;
    let decert = restarted.certify_definition(&a.token, "refund", "draft").await?;
    assert!(decert.certified_at.is_none() && decert.certified_by.is_none());
    restarted.certify_definition(&a.token, "refund", "governed").await?;
    restarted.delete_definition(&a.token, "refund").await?;
    assert_eq!(restarted.cost_records(&read).await?.len(), 3);
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metric_receipt_survives_cap_abort_and_store_retry() -> TestResult {
    let Some(fx) = setup("metricreceipt").await? else { return Ok(()); };
    let plane = &fx.plane;
    let tenant = plane.provision_tenant("alpha", "tom", "admin-password", Some(1), None, None).await?;
    let token = &tenant.token;
    let text = "name: pair\nkind: metric\nmeaning: Two numbers\nsql:\n  SELECT 1 AS n UNION ALL SELECT 2 AS n";
    let draft = plane.save_definition(token, None, text).await?;
    let sql = "SELECT * FROM metrics.pair";
    let mut receipt = None;
    assert!(matches!(plane.execute_authenticated_with_record(token, sql, &mut receipt).await,
                     Err(ControlError::CostCapExceeded)));
    let aborted = receipt.unwrap();
    assert_eq!(aborted.status, CostRecordStatus::CostCapExceeded);
    assert_eq!(aborted.metric_refs, vec![draft.reference()]);
    assert!(matches!(plane.execute_authenticated(token, sql).await, Err(ControlError::CostCapExceeded)));
    assert_eq!(plane.cost_records(token).await?.len(), 1);

    // Force the first sync of sequence 2 to fail. Editing between the
    // execution and retry must not change which metric version is stored.
    plane.update_cost_cap(&tenant.tenant.id, None).await?;
    let cert = plane.certify_definition(token, "pair", "governed").await?;
    let pool = plane.store().pool();
    sqlx::query("ALTER TABLE query_cost_records ADD CONSTRAINT reject_new CHECK (seq < 2)").execute(pool).await?;
    assert!(matches!(plane.execute_authenticated(token, sql).await, Err(ControlError::Database(_))));
    plane.save_definition(token, Some(&draft.id), text).await?;
    sqlx::query("ALTER TABLE query_cost_records DROP CONSTRAINT reject_new").execute(pool).await?;
    for _ in 0..2 {
        let stored = plane.cost_records(token).await?;
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].metric_refs, vec![draft.reference()]);
        assert_eq!(stored[1].metric_refs, vec![cert.reference()]);
        assert_eq!(stored[1].status, CostRecordStatus::Completed);
    }
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn string_literals_survive_storage_round_trip() -> TestResult {
    // Issue #31, end to end: the old lexical qualifier rewrote the
    // contents of string literals (qualifying the word after FROM,
    // JOIN, INTO or TABLE inside them) and mangled non-ASCII text, so
    // stored text came back altered and literal predicates matched the
    // wrong rows. Every literal below must store and read back exactly
    // as written through the authenticated execute path.
    let Some(fx) = setup("literals").await? else { return Ok(()); };
    let a = fx.plane.provision_tenant("tenant-a", "admin@a.test", "pass-a-admin", None, None, None).await?;
    fx.plane.execute_authenticated(&a.token, "CREATE TABLE notes (id BIGINT NOT NULL, note VARCHAR NOT NULL)").await?;
    fx.plane.execute_authenticated(&a.token,
        "INSERT INTO notes VALUES (1, 'FROM events'), (2, 'JOIN customers'), (3, 'café'), (4, '日本語 🎉'), (5, 'it''s FROM events'), (6, 'INTO TABLE stuff')").await?;
    let rows = fx.plane.execute_authenticated(&a.token, "SELECT note FROM notes ORDER BY id").await?;
    assert_eq!(texts(&rows.batches), vec![
        "FROM events", "JOIN customers", "café", "日本語 🎉", "it's FROM events", "INTO TABLE stuff",
    ]);
    // A predicate compares against the literal as written.
    let hit = fx.plane.execute_authenticated(&a.token, "SELECT id FROM notes WHERE note = 'FROM events'").await?;
    assert_eq!(ids(&hit.batches), BTreeSet::from([1]));
    let hit = fx.plane.execute_authenticated(&a.token, "SELECT id FROM notes WHERE note = 'café'").await?;
    assert_eq!(ids(&hit.batches), BTreeSet::from([3]));
    // An UPDATE carrying a keyword literal stores it unchanged too.
    fx.plane.execute_authenticated(&a.token, "UPDATE notes SET note = 'JOIN customers' WHERE id = 1").await?;
    let rows = fx.plane.execute_authenticated(&a.token, "SELECT note FROM notes WHERE id = 1").await?;
    assert_eq!(texts(&rows.batches), vec!["JOIN customers"]);
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_sizing_leaves_no_tenant() -> TestResult {
    use opensnow_control::WarehouseSizing;
    let Some(fx) = setup("invalidsize").await? else { return Ok(()); };
    for (memory_bytes, max_concurrent) in [(0, 1), (1024, 0), (1024, usize::MAX)] {
        let size = WarehouseSizing { memory_bytes, max_concurrent };
        let result = fx.plane.provision_tenant("invalid", "admin", "password", None, None, Some(size)).await;
        assert!(matches!(result, Err(ControlError::InvalidInput(_))));
        assert!(fx.plane.store().get_tenant_by_name("invalid").await?.is_none());
    }
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sizing_survives_restart_and_resize_preserves_charges() -> TestResult {
    use opensnow_control::WarehouseSizing;
    let Some(fx) = setup("sizing").await? else { return Ok(()); };
    let size = WarehouseSizing { memory_bytes: 2 * 1024 * 1024 * 1024, max_concurrent: 4 };
    let p = fx.plane.provision_tenant("sized", "admin", "password", Some(2), None, Some(size)).await?;
    let id = &p.tenant.id;
    let token = &p.token;
    assert_eq!(p.tenant.sizing, Some(size));
    let plane = fresh_plane(&fx).await?;
    for service in [&fx.plane, &plane] {
        assert_eq!(service.execute_authenticated(token, "SELECT 1").await?.outcome.rows_returned, 1);
        let group = service.resource_group(id).await?;
        assert_eq!((group.memory_bytes, group.max_concurrent), (size.memory_bytes, size.max_concurrent));
    }
    let smaller = WarehouseSizing { memory_bytes: 128 << 20, max_concurrent: 2 };
    let member = plane.create_user(id, "dev", "password", Role::Member).await?;
    let write = plane.issue_token(id, &member.id, vec![TokenScope::Write], None).await?;
    assert!(matches!(plane.update_sizing_authenticated(&write.token, None).await, Err(ControlError::AccessDenied(_))));
    plane.update_sizing_authenticated(token, Some(smaller)).await?;
    let group = plane.resource_group(id).await?;
    assert_eq!((group.memory_bytes, group.max_concurrent, group.cost_cap_units), (128 << 20, 2, Some(2)));
    plane.execute_authenticated(token, "SELECT 2").await?;
    assert!(matches!(plane.execute_authenticated(token, "SELECT 3").await, Err(ControlError::CostCapExceeded)));
    let records = plane.cost_records(token).await?;
    assert_eq!(records.iter().map(|r| r.seq).collect::<Vec<_>>(), [1, 2, 3]);
    plane.update_cost_cap(id, None).await?;
    assert_eq!(plane.resource_group(id).await?.memory_bytes, smaller.memory_bytes);
    plane.suspend_tenant(id).await?;
    plane.unsuspend_tenant(id).await?;
    assert_eq!(plane.resource_group(id).await?.max_concurrent, 2);
    plane.update_sizing(id, None).await?;
    let group = plane.resource_group(id).await?;
    assert_eq!((group.memory_bytes, group.max_concurrent), (64 << 20, 1));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn schema_upgrade_keeps_unsized_tenants_on_defaults() -> TestResult {
    let Some(fx) = setup("sizeupgrade").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("legacy", "admin", "password", Some(50), None, None).await?;
    // Recreate the pre-sizing schema in this test's private database.
    sqlx::query("ALTER TABLE tenants DROP COLUMN memory_bytes, DROP COLUMN max_concurrent")
        .execute(fx.plane.store().pool()).await?;
    let plane = fresh_plane(&fx).await?;
    plane.store().ensure_schema().await?;
    let tenant = plane.store().get_tenant_by_id(&p.tenant.id).await?.unwrap();
    assert_eq!(tenant.sizing, None);
    plane.execute_authenticated(&p.token, "SELECT 1").await?;
    let group = plane.resource_group(&tenant.id).await?;
    assert_eq!((group.memory_bytes, group.max_concurrent, group.cost_cap_units), (64 << 20, 1, Some(50)));
    fx.teardown().await
}
