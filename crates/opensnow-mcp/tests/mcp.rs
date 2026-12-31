use std::sync::Arc;
use std::time::Instant;

use opensnow_control::{ControlPlane, ControlStore};
use opensnow_mcp::http::{serve, HttpServer};
use opensnow_mcp::{LocalDb, McpServer};
use opensnow_storage::CatalogConfig;
use serde_json::{json, Value};
use sqlx::ConnectOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

async fn rpc(server: &McpServer, body: Value, auth: Option<&str>) -> Value {
    let reply = server.handle_jsonrpc(&body.to_string(), auth).await.expect("reply expected");
    serde_json::from_str(&reply).unwrap()
}

async fn call(server: &McpServer, tool: &str, args: Value, auth: Option<&str>) -> Value {
    let reply = rpc(server, json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": tool, "arguments": args}}), auth).await;
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
    if reply["result"]["isError"] == json!(true) {
        return json!({"__error": text});
    }
    serde_json::from_str(&text).unwrap_or_else(|_| json!({"__raw": text}))
}

async fn call_err(server: &McpServer, tool: &str, args: Value, auth: Option<&str>) -> String {
    let out = call(server, tool, args, auth).await;
    out["__error"].as_str().unwrap_or_default().to_string()
}

const CREATE: &str = "CREATE TABLE items (id BIGINT NOT NULL, name VARCHAR, dept VARCHAR, salary BIGINT)";
const INSERT: &str = "INSERT INTO items VALUES (1, 'Alice', 'eng', 100), (2, 'Bob', 'sales', 80), (3, 'Carol', 'eng', 90)";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_mcp_end_to_end() -> TestResult {
    let temp = tempfile::tempdir()?;
    let start = Instant::now();
    let db = LocalDb::open(temp.path().join("local"), None).await?;
    assert!(start.elapsed().as_secs() < 5, "local provisioning took {:?}", start.elapsed());
    let server = McpServer::local(db);

    let init = rpc(&server, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-03-26"}}), None).await;
    assert_eq!(init["result"]["serverInfo"]["name"], "opensnow");

    let list = rpc(&server, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), None).await;
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter()
        .map(|t| t["name"].as_str().unwrap()).collect();
    for expected in ["list_ai_functions", "get_ai_provider", "set_ai_provider", "delete_ai_provider",
        "provision_database", "update_sizing", "attach_catalog", "list_attached_catalogs",
        "detach_catalog", "list_tables", "describe_table", "search_schema",
        "sample_rows", "query", "execute_write", "cost_records", "cost_summary", "docs_search"] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }

    let provisioned = call(&server, "provision_database", json!({}), None).await;
    assert_eq!(provisioned["mode"], "local");

    call(&server, "execute_write", json!({"sql": CREATE}), None).await;
    call(&server, "execute_write", json!({"sql": INSERT}), None).await;

    let tables = call(&server, "list_tables", json!({}), None).await;
    assert_eq!(tables["tables"], json!(["items"]));

    let rows = call(&server, "query", json!({"sql": "SELECT name FROM items WHERE name ILIKE 'a%'"}), None).await;
    assert_eq!(rows["rows"], json!([["Alice"]]));
    assert!(rows["outcome"]["cost_dollars"].as_f64().is_some());

    let sample = call(&server, "sample_rows", json!({"table": "items", "limit": 2}), None).await;
    assert_eq!(sample["row_count"], 2);

    let desc = call(&server, "describe_table", json!({"table": "items"}), None).await;
    let col_names: Vec<&str> = desc["columns"].as_array().unwrap().iter()
        .map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(col_names, ["id", "name", "dept", "salary"]);

    let search = call(&server, "search_schema", json!({"query": "sal"}), None).await;
    assert!(search["matches"].as_array().unwrap().iter()
        .any(|m| m["column"] == "salary"), "schema search misses salary: {search}");

    let records = call(&server, "cost_records", json!({}), None).await;
    let records = records["records"].as_array().unwrap().clone();
    assert!(records.len() >= 4, "expected cost records, got {}", records.len());
    assert!(records.iter().all(|r| r["cost_dollars"].as_f64().is_some()));

    let summary = call(&server, "cost_summary", json!({}), None).await;
    assert_eq!(summary["record_count"].as_u64().unwrap(), records.len() as u64);
    let total: f64 = records.iter().map(|r| r["cost_dollars"].as_f64().unwrap()).sum();
    assert!((summary["total_cost_dollars"].as_f64().unwrap() - total).abs() < 1e-12);

    let docs = call(&server, "docs_search", json!({"query": "DATEADD"}), None).await;
    assert!(docs["matches"].as_array().unwrap().iter()
        .any(|m| m["doc"] == "COMPATIBILITY.md"), "docs search misses DATEADD: {docs}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_split_is_read_only_by_default() -> TestResult {
    let temp = tempfile::tempdir()?;
    let server = McpServer::local(LocalDb::open(temp.path().join("local"), None).await?);
    let err = call_err(&server, "query", json!({"sql": INSERT}), None).await;
    assert!(err.contains("execute_write"), "query refused write with: {err}");
    let err = call_err(&server, "execute_write", json!({"sql": "SELECT id FROM items"}), None).await;
    assert!(err.contains("query"), "execute_write refused read with: {err}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_cost_cap_aborts_through_query_tool() -> TestResult {
    let temp = tempfile::tempdir()?;
    let server = McpServer::local(LocalDb::open(temp.path().join("local"), Some(2)).await?);
    call(&server, "execute_write", json!({"sql": CREATE}), None).await;
    call(&server, "execute_write", json!({"sql": INSERT}), None).await;
    let err = call_err(&server, "query", json!({"sql": "SELECT id FROM items"}), None).await;
    assert!(!err.is_empty(), "cap query should fail");
    let records = call(&server, "cost_records", json!({}), None).await;
    assert!(records["records"].as_array().unwrap().iter()
        .any(|r| r["status"] == "cost_cap_exceeded"), "no cap record in {records}");
    Ok(())
}

// Hosted fixture, same pattern as crates/opensnow-control/tests.
struct Fixture {
    plane: Arc<ControlPlane>,
    db: String,
    _temp: tempfile::TempDir,
}

async fn setup(label: &str) -> Result<Option<Fixture>, Box<dyn std::error::Error + Send + Sync>> {
    let mut admin = match sqlx::postgres::PgConnectOptions::new().host("localhost").port(5433)
        .username("postgres").database("postgres").connect().await {
        Ok(c) => c,
        Err(error) => {
            let unreachable = matches!(&error, sqlx::Error::Io(io) if matches!(io.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::NetworkUnreachable | std::io::ErrorKind::HostUnreachable));
            if unreachable {
                println!("SKIP hosted {label}: Postgres unreachable: {error}");
                return Ok(None);
            }
            return Err(error.into());
        }
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let db = format!("opensnow_mcp_{label}_{}", &suffix[..8]);
    sqlx::query(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)")).execute(&mut admin).await?;
    sqlx::query(&format!("CREATE DATABASE {db}")).execute(&mut admin).await?;
    let uri = format!("postgres://postgres@localhost:5433/{db}");
    let pool = sqlx::PgPool::connect(&uri).await?;
    let store = ControlStore::new(pool);
    store.ensure_schema().await?;
    let temp = tempfile::tempdir()?;
    let storage = CatalogConfig::postgres("mcp-test", uri.clone(), temp.path().join("warehouse"))
        .connect().await.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e })?;
    Ok(Some(Fixture { plane: Arc::new(ControlPlane::new(store, Arc::new(storage))), db, _temp: temp }))
}

impl Fixture {
    async fn teardown(self) -> TestResult {
        let mut admin = sqlx::postgres::PgConnectOptions::new().host("localhost").port(5433)
            .username("postgres").database("postgres").connect().await?;
        sqlx::query(&format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.db)).execute(&mut admin).await?;
        Ok(())
    }
}

const COMPAT_QUERIES: [&str; 4] = [
    "SELECT name FROM items WHERE name ILIKE 'a%' ORDER BY name",
    "SELECT dept, COUNT(*) AS n FROM items GROUP BY dept ORDER BY dept",
    "SELECT id, salary::varchar AS s FROM items ORDER BY id",
    "SELECT name FROM items WHERE salary > 85 ORDER BY name",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_and_hosted_run_identically() -> TestResult {
    let Some(fx) = setup("identical").await? else { return Ok(()); };
    let hosted = McpServer::hosted(fx.plane.clone());
    let start = Instant::now();
    let provisioned = call(&hosted, "provision_database", json!({
        "sizing": {"memory_bytes": 134217728, "max_concurrent": 2},
        "name": "agentco", "admin_login": "admin@agentco.test", "admin_password": "s3cret-admin-pass",
    }), None).await;
    assert!(start.elapsed().as_secs() < 5, "hosted provisioning took {:?}", start.elapsed());
    let token = provisioned["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("osn_"));
    let id = provisioned["tenant_id"].as_str().unwrap();
    assert_eq!(fx.plane.resource_group(id).await?.max_concurrent, 2);
    let reset = call(&hosted, "update_sizing", json!({"sizing":null}), Some(&token)).await;
    assert_eq!(reset["tenant_id"], id);
    assert_eq!(fx.plane.resource_group(id).await?.max_concurrent, 1);

    // No token, no data.
    let err = call_err(&hosted, "list_tables", json!({}), None).await;
    assert!(err.contains("authentication failed"), "unauthenticated call said: {err}");

    let temp = tempfile::tempdir()?;
    let local = McpServer::local(LocalDb::open(temp.path().join("local"), None).await?);

    for server_and_token in [(&hosted, Some(token.as_str())), (&local, None)] {
        let (server, auth) = server_and_token;
        call(server, "execute_write", json!({"sql": CREATE}), auth).await;
        call(server, "execute_write", json!({"sql": INSERT}), auth).await;
    }
    for sql in COMPAT_QUERIES {
        let hosted_rows = call(&hosted, "query", json!({"sql": sql}), Some(&token)).await;
        let local_rows = call(&local, "query", json!({"sql": sql}), None).await;
        assert_eq!(hosted_rows["columns"], local_rows["columns"], "columns differ for {sql}");
        assert_eq!(hosted_rows["rows"], local_rows["rows"], "rows differ for {sql}");
    }
    fx.teardown().await
}

async fn http_request(stream_addr: std::net::SocketAddr, request: &str) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(stream_addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status: u16 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or_default().to_string();
    (status, serde_json::from_str(&body).unwrap_or(json!({})))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_transport_end_to_end() -> TestResult {
    let Some(fx) = setup("http").await? else { return Ok(()); };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(serve(listener, HttpServer::new(fx.plane.clone())));
    let req = |method: &str, path: &str, token: Option<&str>, body: &Value| {
        let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
        format!("{method} {path} HTTP/1.1\r\nhost: x\r\n{auth}content-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
            body.to_string().len(), body)
    };

    let (status, _) = http_request(addr, &req("POST", "/api/execute", None, &json!({"sql": "SELECT 1"}))).await;
    assert_eq!(status, 401, "unauthenticated execute must be 401");

    let (status, provisioned) = http_request(addr, &req("POST", "/api/provision", None,
        &json!({"sizing":{"memory_bytes":134217728,"max_concurrent":2}, "name": "httpco", "admin_login": "a@httpco.test", "admin_password": "s3cret-admin-pass"}))).await;
    assert_eq!(status, 200, "provision said {provisioned}");
    let token = provisioned["token"].as_str().unwrap().to_string();

    let id = provisioned["tenant_id"].as_str().unwrap();
    assert_eq!(fx.plane.resource_group(id).await?.memory_bytes, 134217728);
    for bad in [json!({}), json!({"sizing":{"max_concurrent":2}}), json!({"sizing":{"memory_bytes":0,"max_concurrent":1}})] {
        assert_eq!(http_request(addr, &req("POST", "/api/sizing", Some(&token), &bad)).await.0, 400);
    }
    let resize = json!({"sizing":{"memory_bytes":268435456,"max_concurrent":3}});
    assert_eq!(http_request(addr, &req("POST", "/api/sizing", None, &resize)).await.0, 401);
    assert_eq!(http_request(addr, &req("POST", "/api/sizing", Some(&token), &resize)).await.0, 200);
    assert_eq!(fx.plane.resource_group(id).await?.max_concurrent, 3);

    for sql in [CREATE, INSERT] {
        let (status, out) = http_request(addr, &req("POST", "/api/execute", Some(&token), &json!({"sql": sql}))).await;
        assert_eq!(status, 200, "execute {sql} said {out}");
    }
    let (status, out) = http_request(addr, &req("POST", "/api/execute", Some(&token),
        &json!({"sql": "SELECT name FROM items WHERE salary > 85 ORDER BY name"}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["rows"], json!([["Alice"], ["Carol"]]));

    let (status, out) = http_request(addr, &req("GET", "/api/tables", Some(&token), &json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["tables"], json!(["items"]));

    let (status, out) = http_request(addr, &req("GET", "/api/cost-records", Some(&token), &json!({}))).await;
    assert_eq!(status, 200);
    assert!(out["records"].as_array().unwrap().len() >= 3);

    let mcp_body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "query", "arguments": {"sql": "SELECT COUNT(*) AS n FROM items"}}});
    let (status, out) = http_request(addr, &req("POST", "/mcp", Some(&token), &mcp_body)).await;
    assert_eq!(status, 200, "mcp over http said {out}");
    assert_eq!(out["result"]["isError"], json!(false));

    let (status, out) = http_request(addr, &req("POST", "/api/execute", Some(&token),
        &json!({"sql": MERGE_ITEMS}))).await;
    assert_eq!(status, 200, "HTTP MERGE said {out}");
    let (status, out) = http_request(addr, &req("POST", "/api/execute", Some(&token),
        &json!({"sql": "SELECT name FROM items WHERE id = 1"}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["rows"], json!([["Alicia"]]));

    server.abort();
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutations_use_writer_snapshots_and_metering() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("local");
    let db = LocalDb::open(&root, None).await?;
    // A second catalog handle observes snapshots without reopening LocalDb.
    let storage = CatalogConfig::sqlite("opensnow-local", root.join("catalog.db"), root.join("warehouse"))?.connect().await?;
    let namespace = "local";
    for sql in [
        "CREATE TABLE events (id BIGINT NOT NULL, value BIGINT)",
        "INSERT INTO events VALUES (1, 10), (2, 20), (3, NULL)",
        "INSERT INTO events VALUES (4, 40), (5, 50)",
        "CREATE TABLE incoming (id BIGINT NOT NULL, value BIGINT)",
        "INSERT INTO incoming VALUES (2, 200), (3, 300), (6, 60)",
    ] { db.execute(sql).await?; }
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
        let result = db.execute(sql).await?;
        assert!(result.batches.is_empty());
        assert_eq!(result.outcome.cost_units_charged, 0);
        let records = db.cost_records().await?;
        let record = records.last().unwrap();
        assert_eq!(record.seq, result.outcome.cost_record_seq);
        assert_eq!(record.status, opensnow_engine::CostRecordStatus::Completed);
        assert_eq!(record.rows_returned, 0);
        assert_eq!(record.bytes_returned, 0);
        assert_eq!(record.elapsed, result.outcome.elapsed);
        assert_eq!(storage.snapshots(&ident).await?.len(), before.len() + 1, "{sql}");
        let rows = db.execute("SELECT id, value FROM events ORDER BY id").await?;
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
        db.execute(sql).await?;
        assert_eq!(storage.snapshots(&ident).await?, before);
    }
    let original = db.execute("SELECT id, value FROM events ORDER BY id").await?.batches;
    db.execute("INSERT INTO incoming VALUES (2, 201)").await?;
    let error = db.execute("MERGE INTO events AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN UPDATE SET e.value = i.value").await.unwrap_err();
    assert!(error.to_string().contains("more than once"), "{error}");
    assert_eq!(storage.snapshots(&ident).await?, before);
    let records = db.cost_records().await?;
    assert_eq!(records.last().unwrap().status, opensnow_engine::CostRecordStatus::Failed);
    assert_eq!(db.execute("SELECT id, value FROM events ORDER BY id").await?.batches, original);
    Ok(())
}

const MERGE_ITEMS: &str = "MERGE INTO items AS e USING (SELECT 1 AS id, 'Alicia' AS name) AS i ON e.id = i.id WHEN MATCHED THEN UPDATE SET e.name = i.name";

async fn check_mcp_merge(server: &McpServer, auth: Option<&str>) {
    let list = rpc(server, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), auth).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let write = tools.iter().find(|tool| tool["name"] == "execute_write").unwrap();
    assert_eq!(write["description"], "Run one write statement (create, insert, update, delete, merge, drop). Hosted: needs a write-scope token.");
    for sql in [CREATE, INSERT] {
        let out = call(server, "execute_write", json!({"sql": sql}), auth).await;
        assert!(out.get("__error").is_none(), "{out}");
    }
    let error = call_err(server, "query", json!({"sql": MERGE_ITEMS}), auth).await;
    assert!(error.contains("execute_write"), "{error}");
    let out = call(server, "execute_write", json!({"sql": MERGE_ITEMS}), auth).await;
    assert!(out.get("__error").is_none(), "{out}");
    let rows = call(server, "query", json!({"sql": "SELECT id, name FROM items ORDER BY id"}), auth).await;
    assert_eq!(rows["rows"], json!([["1", "Alicia"], ["2", "Bob"], ["3", "Carol"]]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_mcp_merge_and_query_split() -> TestResult {
    let temp = tempfile::tempdir()?;
    let server = McpServer::local(LocalDb::open(temp.path().join("local"), None).await?);
    check_mcp_merge(&server, None).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosted_mcp_merge_and_scopes() -> TestResult {
    let Some(fx) = setup("merge").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("merge", "admin@merge.test", "s3cret-admin-pass", None, None, None).await?;
    let server = McpServer::hosted(fx.plane.clone());
    check_mcp_merge(&server, Some(&p.token)).await;
    let read = fx.plane.issue_token(&p.tenant.id, &p.admin_user.id,
        vec![opensnow_control::TokenScope::Read], None).await?;
    let error = call_err(&server, "execute_write", json!({"sql": MERGE_ITEMS}), Some(&read.token)).await;
    assert!(error.contains("scope"), "{error}");
    let rows = call(&server, "query", json!({"sql": "SELECT name FROM items WHERE id = 1"}), Some(&read.token)).await;
    assert_eq!(rows["rows"], json!([["Alicia"]]));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_mutation_checks_cap_before_storage_runs() -> TestResult {
    let temp = tempfile::tempdir()?;
    let db = LocalDb::open(temp.path().join("local"), Some(0)).await?;
    for sql in ["DELETE FROM missing WHERE id = 1", "UPDATE missing SET id = 1",
        "MERGE INTO missing AS e USING incoming AS i ON e.id = i.id WHEN MATCHED THEN DELETE"] {
        assert!(db.execute(sql).await.unwrap_err().to_string().contains("CostCapExceeded"));
    }
    assert!(db.cost_records().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn local_analytics_uses_catalog_metadata_after_reopen() -> TestResult {
    let temp = tempfile::tempdir()?;
    let db = LocalDb::open(temp.path(), None).await?;
    let worksheet = db.save_worksheet(None, "Events", "SELECT 1 AS x, 2 AS y").await?;
    let too_many = vec![worksheet.clone(); opensnow_control::analytics::MAX_TILES_PER_DASHBOARD + 1];
    let error = db.save_dashboard(None, "Too many", &too_many).await.unwrap_err();
    assert!(error.to_string().contains("at most 24 tiles"));
    let large = db.save_worksheet(None, "Large", "SELECT repeat('x', 1048576)").await?;
    let dashboard = db.save_dashboard(None, "Overview", &[worksheet.clone(), large.clone()]).await?;
    let error = db.refresh_dashboard_tile(&dashboard.id, &large).await.unwrap_err();
    assert!(error.to_string().contains("tile result exceeds"), "{error}");
    let result = db.refresh_dashboard_tile(&dashboard.id, &worksheet).await?;
    let server = McpServer::local(db);
    let spec = json!({"mark": "point", "encoding": {
        "x": {"field": "x", "type": "quantitative"},
        "y": {"field": "y", "type": "quantitative"}
    }});
    let args = json!({"worksheet_id": worksheet, "chart_spec": spec});
    assert_eq!(call(&server, "set_chart_spec", args.clone(), None).await, args);
    drop(server);

    let server = McpServer::local(LocalDb::open(temp.path(), None).await?);
    assert_eq!(call(&server, "get_chart_spec", json!({"worksheet_id": worksheet}), None).await, args);
    let list = call(&server, "list_dashboards", json!({}), None).await;
    assert_eq!(list["dashboards"][0]["id"], dashboard.id);
    let detail = call(&server, "get_dashboard", json!({"dashboard_id": dashboard.id}), None).await;
    assert_eq!(detail["tiles"][0]["id"], worksheet);
    assert_eq!(detail["tiles"][0]["chart_spec"], spec);
    assert_eq!(detail["tiles"][0]["latest_result"], result);
    assert_eq!(detail["tiles"][1]["id"], large);
    assert!(detail["tiles"][1]["latest_result"].is_null());
    Ok(())
}

const PAYROLL: &str = "name: payroll\nkind: metric\nmeaning: Salaries by department\nsql:\n  SELECT dept, SUM(salary) AS total FROM items GROUP BY dept";
const PAYROLL_QUERY: &str = "SELECT * FROM metrics.payroll ORDER BY dept";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn definition_mcp_parity_and_single_receipt() -> TestResult {
    let Some(fx) = setup("defs").await? else { return Ok(()); };
    let admin = fx.plane.provision_tenant("agency", "tom", "test-password", None, None, None).await?;
    let hosted = McpServer::hosted(fx.plane.clone());
    let temp = tempfile::tempdir()?;
    let local = McpServer::local(LocalDb::open(temp.path(), None).await?);
    let mut results = vec![];
    for (server, auth) in [(&hosted, Some(admin.token.as_str())), (&local, None)] {
        let tools = rpc(server, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), auth).await;
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 26);
        for sql in [CREATE, INSERT] {
            let out = call(server, "execute_write", json!({"sql": sql}), auth).await;
            assert_eq!(out["definitions_used"], json!([]), "{out}");
        }
        let d = call(server, "set_definition", json!({"definition_text": PAYROLL}), auth).await;
        assert_eq!(d["status"], "draft", "{d}");
        let list = call(server, "list_definitions", json!({}), auth).await;
        assert_eq!(list, json!([{"name":"payroll","kind":"metric","meaning":"Salaries by department","status":"draft","version":1}]));
        let draft = call(server, "query", json!({"sql": PAYROLL_QUERY}), auth).await;
        assert_eq!(draft["definitions_used"], json!([{"name":"payroll","status":"draft","version":1}]), "{draft}");
        let cert = call(server, "certify_definition", json!({"name":"payroll","status":"governed"}), auth).await;
        assert_eq!(cert["status"], "governed", "{cert}");
        let saved = call(server, "get_definition", json!({"name":"payroll"}), auth).await;
        assert_eq!(saved["definition_text"], PAYROLL);
        assert!(saved["certified_at"].is_string());
        let run = call(server, "query", json!({"sql": PAYROLL_QUERY}), auth).await;
        assert_eq!(run["definitions_used"], json!([{"name":"payroll","status":"governed","version":1}]));
        assert_eq!(run["rows"], json!([["eng","190"],["sales","80"]]));
        results.push(run["rows"].clone());
        let insert = call(server, "execute_write", json!({"sql": "INSERT INTO items SELECT total AS id, dept AS name, dept, total AS salary FROM metrics.payroll"}), auth).await;
        assert_eq!(insert["definitions_used"], run["definitions_used"], "{insert}");
        let history = call(server, "cost_records", json!({}), auth).await;
        let records = history["records"].as_array().unwrap();
        assert_eq!(records.len(), 5);
        for (record, result) in records[2..].iter().zip([draft, run, insert]) {
            assert_eq!(record["metric_refs"], result["definitions_used"]);
            assert_eq!(record["seq"], result["outcome"]["cost_record_seq"]);
            assert!(!record["sql"].as_str().unwrap().contains("metrics.payroll"));
        }
    }
    assert_eq!(results[0], results[1]);
    let read = fx.plane.sign_in("agency", "tom", "test-password").await?.token;
    let member = fx.plane.create_user(&admin.tenant.id, "ana", "member-password", opensnow_control::Role::Member).await?;
    let write = fx.plane.issue_token(&admin.tenant.id, &member.id, vec![opensnow_control::TokenScope::Write], None).await?.token;
    let saved = call(&hosted, "get_definition", json!({"name":"payroll"}), Some(&read)).await;
    let edit = json!({"id":saved["id"], "definition_text":PAYROLL});
    assert!(call_err(&hosted, "set_definition", edit.clone(), Some(&read)).await.contains("write"));
    for token in [&read, &write] {
        let args = json!({"name":"payroll", "status":"draft"});
        assert!(!call_err(&hosted, "certify_definition", args, Some(token)).await.is_empty());
    }
    let updated = call(&hosted, "set_definition", edit, Some(&write)).await;
    assert_eq!(updated["status"], "draft");
    assert_eq!(updated["version"], 2);
    assert!(call_err(&hosted, "certify_definition", json!({"name":"payroll","status":"governed"}), Some(&write)).await.contains("admin"));
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_definitions_survive_reopen_and_invalid_saves() -> TestResult {
    let temp = tempfile::tempdir()?;
    let db = LocalDb::open(temp.path(), None).await?;
    for bad in ["invalid", "name: x\nkind: metric\nmeaning: bad\nsql:\n  drop table x",
                "name: x\nkind: metric\nmeaning: bad\nsql:\n  select * from metrics.x"] {
        assert!(db.save_definition(None, bad).await.is_err());
    }
    assert!(db.list_definitions().await?.is_empty());
    let first = db.save_definition(None, PAYROLL).await?;
    db.certify_definition("payroll", "governed").await?;
    drop(db);
    let db = LocalDb::open(temp.path(), None).await?;
    assert_eq!(db.get_definition("payroll").await?.status, "governed");
    assert!(db.export_definitions().await?.contains(PAYROLL));
    assert!(db.save_definition(Some(&first.id), "invalid").await.is_err());
    let edited = db.save_definition(Some(&first.id), PAYROLL).await?;
    assert_eq!(edited.version, 2);
    assert_eq!(edited.status, "draft");
    assert!(edited.certified_at.is_none());
    assert!(db.execute(PAYROLL_QUERY).await.is_err());
    assert_eq!(db.cost_records().await?[0].metric_refs, vec![edited.reference()]);
    db.delete_definition("payroll").await?;
    assert!(db.list_definitions().await?.is_empty());
    Ok(())
}

#[path = "support/share.rs"]
mod share;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_catalog_funnel() -> TestResult {
    use std::sync::atomic::Ordering;
    let Some(fx) = setup("shared").await? else {
        return Ok(());
    };
    let share = share::Share::start().await;
    let owner = fx
        .plane
        .provision_tenant("owner", "admin", "pass", None, None, None)
        .await?;
    let other = fx
        .plane
        .provision_tenant("other", "admin", "pass", None, None, None)
        .await?;
    let read = fx
        .plane
        .issue_token(
            &owner.tenant.id,
            &owner.admin_user.id,
            vec![opensnow_control::TokenScope::Read],
            None,
        )
        .await?;
    let token = owner.token.as_str();
    let hosted = McpServer::hosted(fx.plane.clone());
    let temp = tempfile::tempdir()?;
    let local = McpServer::local(LocalDb::open(temp.path(), None).await?);
    let sql = "SELECT id FROM shared.db.events";
    let table = "shared.db.events";
    assert!(
        call_err(&hosted, "attach_catalog", share.args(), Some(&read.token))
            .await
            .contains("write scope")
    );
    for (server, auth) in [(&local, None), (&hosted, Some(token))] {
        let mut bad = share.args();
        bad["secret"] = json!("wrong-pass");
        let error = call_err(server, "attach_catalog", bad, auth).await;
        assert_eq!(error, "authentication failed");
        assert_eq!(
            call(server, "list_attached_catalogs", json!({}), auth).await["attaches"],
            json!([])
        );
        let before = share.lists.load(Ordering::SeqCst);
        let result = call(server, "attach_catalog", share.args(), auth).await;
        assert_eq!(share.lists.load(Ordering::SeqCst), before + 1);
        assert_eq!(result["namespaces"], 1, "{result}");
        assert_eq!(result["tables"], 1);
        if auth.is_some() {
            let resize = json!({"sizing":{"memory_bytes":134217728,"max_concurrent":2}});
            assert!(call_err(server, "update_sizing", resize.clone(), Some(&read.token)).await.contains("write scope"));
            let updated = call(server, "update_sizing", resize.clone(), auth).await;
            assert_eq!(updated["sizing"], resize["sizing"]);
        }
        let list = call(server, "list_attached_catalogs", json!({}), auth).await;
        assert_eq!(list["attaches"][0]["expires_at"], "2027-01-02");
        assert!(!list.to_string().contains("secret") && !list.to_string().contains("fixture-pass"));
        assert_eq!(
            call(server, "list_tables", json!({}), auth).await["external"],
            json!([table])
        );
        let detail = call(server, "describe_table", json!({"table":table}), auth).await;
        assert_eq!(detail["external"], true);
        assert_eq!(detail["read_only"], true);
        assert_eq!(detail["source_catalog"], "shared");
        let snapshot = share.storage.current_snapshot_id(&share::ident()).await?;
        assert_eq!(detail["current_snapshot"], snapshot.to_string());
        assert_eq!(
            call(server, "search_schema", json!({"query":"events"}), auth).await["matches"][0]
                ["external"],
            true
        );
        let rows = call(server, "query", json!({"sql":sql}), auth).await;
        assert_eq!(rows["rows"], json!([["1"]]), "{rows}");
        let records = call(server, "cost_records", json!({}), auth).await;
        assert_eq!(records["records"].as_array().unwrap().len(), 1);
        assert!(records["records"][0]["sql"]
            .as_str()
            .unwrap()
            .contains(table));
        assert_eq!(
            call(server, "sample_rows", json!({"table":table}), auth).await["rows"],
            rows["rows"]
        );
        assert!(call_err(
            server,
            "execute_write",
            json!({"sql":"DELETE FROM shared.db.events"}),
            auth
        )
        .await
        .contains("read-only"));
        for stmt in [
            "CREATE TABLE copied (id BIGINT)",
            "INSERT INTO copied SELECT * FROM shared.db.events",
        ] {
            assert_eq!(
                call_err(server, "execute_write", json!({"sql":stmt}), auth).await,
                ""
            );
        }
        assert_eq!(
            call(
                server,
                "query",
                json!({"sql":"SELECT id FROM copied"}),
                auth
            )
            .await["rows"],
            rows["rows"]
        );
    }
    let connections = async |token: &str| {
        call(&hosted, "list_attached_catalogs", json!({}), Some(token)).await
    };
    assert_eq!(connections(&other.token).await["attaches"], json!([]));
    let visible = connections(&read.token).await;
    assert_eq!(visible["attaches"][0]["name"], "shared");
    assert!(!visible.to_string().contains("fixture-pass"));
    assert!(call_err(&hosted, "detach_catalog", json!({"name":"shared"}), Some(&read.token))
        .await.contains("write scope"));
    assert!(fx.plane.list_tables(&other.token).await?.is_empty());
    assert!(matches!(
        fx.plane.describe_table(&other.token, table).await,
        Err(opensnow_control::ControlError::NotFound)
    ));
    assert!(fx
        .plane
        .execute_authenticated(&other.token, sql)
        .await
        .unwrap_err()
        .to_string()
        .contains("outside"));
    assert!(fx
        .plane
        .execute_authenticated(&read.token, "DELETE FROM shared.db.events")
        .await
        .unwrap_err()
        .to_string()
        .contains("read-only"));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(serve(listener, HttpServer::new(fx.plane.clone())));
    let req = |method: &str, path: &str, body: Value| {
        format!(
        "{method} {path} HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {token}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
        body.to_string().len(), body)
    };
    for action in ["delete", "create", "refresh"] {
        let (path, body) = if action == "create" {
            ("/api/attaches".into(), share.args())
        } else {
            (format!("/api/attaches/{action}"), json!({"name":"shared"}))
        };
        let (status, body) = http_request(addr, &req("POST", &path, body)).await;
        assert_eq!(status, 200, "{body}");
    }
    let count = fx.plane.cost_records(token).await?.len();
    let request = req("POST", "/api/execute", json!({"sql":sql}));
    assert_eq!(http_request(addr, &request).await.1["rows"], json!([["1"]]));
    assert_eq!(fx.plane.cost_records(token).await?.len(), count + 1);
    share
        .revoked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        http_request(addr, &request).await,
        (401, json!({"error":"authentication failed"}))
    );
    let records = fx.plane.cost_records(token).await?;
    assert_eq!(records.len(), count + 2);
    assert_eq!(records.last().unwrap().status.as_str(), "failed");
    assert!(records[count..].iter().all(|r| r.sql.as_deref().unwrap().contains(table)));
    assert!(!format!("{records:?}").contains("fixture-pass"));
    let list = http_request(addr, &req("GET", "/api/attaches", json!({})))
        .await
        .1;
    assert_eq!(list["attaches"][0]["status"], "access failed");
    assert!(!list.to_string().contains("fixture-pass"));
    share
        .revoked
        .store(false, std::sync::atomic::Ordering::SeqCst);
    fx.plane.update_cost_cap(&owner.tenant.id, Some(0)).await?;
    let before = share.signed_reads.load(Ordering::SeqCst);
    assert_eq!(http_request(addr, &request).await.0, 403);
    assert_eq!(share.signed_reads.load(Ordering::SeqCst), before);
    let records = fx.plane.cost_records(token).await?;
    assert_eq!(records.len(), count + 3);
    assert_eq!(records.last().unwrap().status.as_str(), "cost_cap_exceeded");
    assert_eq!(records.last().unwrap().cost_dollars, 0.0);
    assert_eq!(connections(token).await["attaches"][0]["status"], "access failed");
    assert_eq!(
        call(
            &hosted,
            "detach_catalog",
            json!({"name":"shared"}),
            Some(token)
        )
        .await["detached"],
        "shared"
    );
    assert_eq!(connections(token).await["attaches"], json!([]));
    assert!(!fx.plane.list_tables(token).await?.iter().any(|name| name == table));
    assert!(fx
        .plane
        .execute_authenticated(token, sql)
        .await
        .unwrap_err()
        .to_string()
        .contains("outside"));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM catalog_attaches WHERE tenant_id=$1")
            .bind(&owner.tenant.id)
            .fetch_one(fx.plane.store().pool())
            .await?,
        0
    );
    task.abort();
    fx.teardown().await
}

#[path="support/ai_provider.rs"]
mod ai_provider;
#[path="support/ai_cases.rs"]
mod ai_cases;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_open_uses_the_requested_size_for_this_session() -> TestResult {
    let temp = tempfile::tempdir()?;
    let size = opensnow_control::WarehouseSizing { memory_bytes: 256 << 20, max_concurrent: 3 };
    let db = LocalDb::open_with_sizing(temp.path(), Some(10), Some(size)).await?;
    let group = db.resource_group().await?;
    assert_eq!((group.memory_bytes, group.max_concurrent, group.cost_cap_units), (256 << 20, 3, Some(10)));
    assert_eq!(db.execute("SELECT 1").await?.outcome.rows_returned, 1);
    drop(db);
    let db = LocalDb::open(temp.path(), None).await?;
    let group = db.resource_group().await?;
    assert_eq!((group.memory_bytes, group.max_concurrent, group.cost_cap_units), (64 << 20, 1, None));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn default_size_scan_join_and_window() -> TestResult {
    let Some(fx) = setup("defaultsize").await? else { return Ok(()); };
    let p = fx.plane.provision_tenant("default", "admin", "password", None, None, None).await?;
    let group = fx.plane.resource_group(&p.tenant.id).await?;
    assert_eq!((group.memory_bytes, group.max_concurrent), (64 << 20, 1));
    let temp = tempfile::tempdir()?;
    let local = LocalDb::open(temp.path(), None).await?;
    // Reduced sales fact and product dimension for the Gate 1 reporting shapes.
    let values = (1..=2048).map(|i| format!("({i}, {}, 10)", i % 2)).collect::<Vec<_>>().join(",");
    for sql in [
        "CREATE TABLE sales_fact (order_id BIGINT NOT NULL, product_id BIGINT, amount BIGINT)",
        &format!("INSERT INTO sales_fact VALUES {values}"),
        "CREATE TABLE dim_product (product_id BIGINT NOT NULL, category VARCHAR)",
        "INSERT INTO dim_product VALUES (0, 'Hardware'), (1, 'Software')",
    ] {
        fx.plane.execute_authenticated(&p.token, sql).await?;
        local.execute(sql).await?;
    }
    for (kind, sql, expected) in [
        ("scan", "SELECT order_id FROM sales_fact WHERE order_id > 2046 ORDER BY order_id", json!([["2047"],["2048"]])),
        ("join", "SELECT p.category, SUM(f.amount) FROM sales_fact f JOIN dim_product p ON f.product_id = p.product_id GROUP BY p.category ORDER BY p.category", json!([["Hardware","10240"],["Software","10240"]])),
        ("window", "SELECT order_id, ROW_NUMBER() OVER (PARTITION BY product_id ORDER BY order_id DESC) AS rn FROM sales_fact ORDER BY order_id LIMIT 3", json!([["1","1024"],["2","1024"],["3","1023"]])),
    ] {
        let hosted = fx.plane.execute_authenticated(&p.token, sql).await?;
        let embedded = local.execute(sql).await?;
        for (mode, result) in [("hosted", hosted), ("local", embedded)] {
            println!("{mode} {kind} {:?}", result.outcome.elapsed);
            assert_eq!(opensnow_mcp::batches_to_json(&result.batches)["rows"], expected, "{mode} {kind}");
        }
    }
    fx.teardown().await
}
