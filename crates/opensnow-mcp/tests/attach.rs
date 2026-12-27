use datafusion::prelude::SessionContext;
use iceberg::{Catalog, CatalogBuilder};
use iceberg_catalog_rest::RestCatalogBuilder;
use iceberg_datafusion::IcebergCatalogProvider;
use iceberg_storage_opendal::OpenDalResolvingStorageFactory;
use std::sync::Arc;
#[path = "support/share.rs"]
mod share;
use share::{ident, Share};
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rest_spike() {
    let share = Share::start().await;
    let client = Arc::new(
        RestCatalogBuilder::default()
            .with_storage_factory(Arc::new(OpenDalResolvingStorageFactory::new()))
            .load(
                "shared",
                [
                    ("uri".into(), share.url.clone()),
                    ("warehouse".into(), "fixture".into()),
                    ("token".into(), "fixture-pass".into()),
                    (
                        "header.X-Iceberg-Access-Delegation".into(),
                        "vended-credentials".into(),
                    ),
                ]
                .into(),
            )
            .await
            .unwrap(),
    );
    let table = client.load_table(&ident()).await.unwrap();
    assert_eq!(
        table.file_io().config().get("s3.endpoint").unwrap(),
        &share.url
    );
    assert_eq!(
        table.file_io().config().get("s3.session-token").unwrap(),
        "session"
    );
    let ctx = SessionContext::new();
    ctx.register_catalog(
        "shared",
        Arc::new(IcebergCatalogProvider::try_new(client).await.unwrap()),
    );
    for expected in [1, 2] {
        if expected == 2 {
            share
                .storage
                .sql("insert into ice.db.events values (2)")
                .await
                .unwrap();
        }
        let batches = ctx
            .sql("select id from shared.db.events")
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();
        assert_eq!(
            batches.iter().map(|b| b.num_rows()).sum::<usize>(),
            expected
        );
        assert_eq!(
            share.signed_reads.load(std::sync::atomic::Ordering::SeqCst),
            expected
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_credential_and_restart() {
    use opensnow_control::attaches::Action;
    use opensnow_mcp::LocalDb;
    let share = Share::start().await;
    let dir = tempfile::tempdir().unwrap();
    let db = LocalDb::open(dir.path(), None).await.unwrap();
    let mut args = share.args();
    args.as_object_mut().unwrap().remove("auth_mode");
    let mut bad = args.clone();
    bad["secret"] = serde_json::json!("bad-credential");
    assert_eq!(
        db.catalogs(Action::create(&bad).unwrap())
            .await
            .unwrap_err()
            .to_string(),
        "authentication failed"
    );
    db.catalogs(Action::create(&args).unwrap()).await.unwrap();
    assert_eq!(share.lists.load(std::sync::atomic::Ordering::SeqCst), 1);
    drop(db);
    let db = LocalDb::open(dir.path(), None).await.unwrap();
    let sql = "select * from shared.db.events";
    assert_eq!(db.execute(sql).await.unwrap().batches[0].num_rows(), 1);
    share
        .revoked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        db.execute(sql).await.unwrap_err().to_string(),
        "authentication failed"
    );
    assert_eq!(
        db.catalogs(Action::List).await.unwrap()["attaches"][0]["status"],
        "access failed"
    );
    drop(db);
    let db = LocalDb::open(dir.path(), None).await.unwrap();
    assert_eq!(
        db.execute(sql).await.unwrap_err().to_string(),
        "authentication failed"
    );
    db.execute("select 1").await.unwrap();
    db.catalogs(Action::Detach("shared".into())).await.unwrap();
    assert!(db
        .execute(sql)
        .await
        .unwrap_err()
        .to_string()
        .contains("outside"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_snapshots_and_nested_discovery() {
    use opensnow_control::attaches::Action;
    use opensnow_mcp::LocalDb;
    let share = Share::start().await;
    let dir = tempfile::tempdir().unwrap();
    let db = LocalDb::open(dir.path(), None).await.unwrap();
    db.catalogs(Action::create(&share.args()).unwrap())
        .await
        .unwrap();
    let sql = "SELECT * FROM shared.db.events";
    assert_eq!(db.execute(sql).await.unwrap().outcome.rows_returned, 1);
    share
        .storage
        .sql("INSERT INTO ice.db.events VALUES (2)")
        .await
        .unwrap();
    assert_eq!(db.execute(sql).await.unwrap().outcome.rows_returned, 2);
    share
        .nested
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(db.list_tables().await.unwrap(), ["shared.db.events"]);
    db.catalogs(Action::Refresh("shared".into())).await.unwrap();
    assert_eq!(
        db.list_tables().await.unwrap(),
        ["shared.db.archive.events", "shared.db.events"]
    );
    assert!(db
        .table_detail("shared.db.archive.events")
        .await
        .unwrap()
        .1
        .is_some());
    assert!(db
        .execute("SELECT * FROM shared.db.archive.events")
        .await
        .is_err());
}
