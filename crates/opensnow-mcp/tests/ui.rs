//! Issue #11 UI surface tests: the served page, password sign-in, the
//! catalog describe and search routes, and server-side worksheets.
//! Hosted tests follow the control plane pattern and skip cleanly when
//! Postgres on localhost:5433 is unreachable.

use std::sync::Arc;

use opensnow_control::{ControlPlane, ControlStore};
use opensnow_mcp::http::{serve, HttpServer};
use opensnow_storage::CatalogConfig;
use serde_json::{json, Value};
use sqlx::ConnectOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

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
                println!("SKIP ui {label}: Postgres unreachable: {error}");
                return Ok(None);
            }
            return Err(error.into());
        }
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let db = format!("opensnow_ui_{label}_{}", &suffix[..8]);
    sqlx::query(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)")).execute(&mut admin).await?;
    sqlx::query(&format!("CREATE DATABASE {db}")).execute(&mut admin).await?;
    let uri = format!("postgres://postgres@localhost:5433/{db}");
    let pool = sqlx::PgPool::connect(&uri).await?;
    let store = ControlStore::new(pool);
    store.ensure_schema().await?;
    let temp = tempfile::tempdir()?;
    let storage = CatalogConfig::postgres("ui-test", uri.clone(), temp.path().join("warehouse"))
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

    async fn serve_http(&self) -> (std::net::SocketAddr, tokio::task::JoinHandle<std::io::Result<()>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(serve(listener, HttpServer::new(self.plane.clone())));
        (addr, server)
    }
}

/// Returns (status, head, body). The head is kept so tests can check the
/// content type of the UI page.
async fn http_raw(addr: std::net::SocketAddr, request: &str) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status: u16 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut parts = text.splitn(2, "\r\n\r\n");
    let head = parts.next().unwrap_or_default().to_string();
    let body = parts.next().unwrap_or_default().to_string();
    (status, head, body)
}

fn req(method: &str, path: &str, token: Option<&str>, body: &Value) -> String {
    let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
    format!("{method} {path} HTTP/1.1\r\nhost: x\r\n{auth}content-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
        body.to_string().len(), body)
}

async fn http_json(addr: std::net::SocketAddr, request: &str) -> (u16, Value) {
    let (status, _, body) = http_raw(addr, request).await;
    (status, serde_json::from_str(&body).unwrap_or(json!({})))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ui_page_sign_in_and_opaque_failures() -> TestResult {
    let Some(fx) = setup("signin").await? else { return Ok(()); };
    let (addr, server) = fx.serve_http().await;

    // The UI page itself: one static document with the sign-in state.
    let (status, head, body) = http_raw(addr, &req("GET", "/", None, &json!({}))).await;
    assert_eq!(status, 200);
    assert!(head.contains("text/html"), "UI content type said: {head}");
    assert!(body.contains("Sign in to your warehouse"), "sign-in state missing");
    assert!(body.contains("No results yet"), "worksheet empty state missing");
    assert!(body.contains("Query history"), "history view missing");
    assert!(body.contains("exact cost is calculated when it completes"), "Q5 running note missing");

    let (status, _) = http_json(addr, &req("GET", "/no-such-route", None, &json!({}))).await;
    assert_eq!(status, 404, "unknown routes stay 404");

    let provisioned = fx.plane.provision_tenant("uico", "admin@uico.test", "s3cret-admin-pass", None, None, None).await?;
    let write_token = provisioned.token.clone();
    let tenant_id = provisioned.tenant.id.clone();

    // Data through the write token, as an API caller would load it.
    for sql in [
        "CREATE TABLE items (id BIGINT NOT NULL, name VARCHAR, salary BIGINT)",
        "INSERT INTO items VALUES (1, 'Alice', 100), (2, 'Bob', 80)",
    ] {
        let (status, out) = http_json(addr, &req("POST", "/api/execute", Some(&write_token), &json!({"sql": sql}))).await;
        assert_eq!(status, 200, "execute {sql} said {out}");
    }

    // Sign-in failures are one identical opaque body: wrong password,
    // unknown tenant, unknown login.
    let mut failure_bodies = Vec::new();
    for (tenant, login, password) in [
        ("uico", "admin@uico.test", "wrong-pass"),
        ("nosuchtenant", "admin@uico.test", "s3cret-admin-pass"),
        ("uico", "nobody@uico.test", "s3cret-admin-pass"),
    ] {
        let (status, _, body) = http_raw(addr, &req("POST", "/api/sign-in", None,
            &json!({"tenant": tenant, "login": login, "password": password}))).await;
        assert_eq!(status, 401, "sign-in {tenant}/{login} must fail");
        failure_bodies.push(body);
    }
    assert!(failure_bodies.windows(2).all(|w| w[0] == w[1]),
        "sign-in failure bodies differ: {failure_bodies:?}");
    assert_eq!(failure_bodies[0], "{\"error\":\"authentication failed\"}");

    // Good sign-in returns a working read-scope token.
    let (status, signed) = http_json(addr, &req("POST", "/api/sign-in", None,
        &json!({"tenant": "uico", "login": "admin@uico.test", "password": "s3cret-admin-pass"}))).await;
    assert_eq!(status, 200, "sign-in said {signed}");
    let read_token = signed["token"].as_str().unwrap().to_string();
    assert_eq!(signed["tenant_name"], "uico");

    let (status, session) = http_json(addr, &req("GET", "/api/session", Some(&read_token), &json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(session["login"], "admin@uico.test");
    assert_eq!(session["scopes"], json!(["read"]));

    let (status, out) = http_json(addr, &req("POST", "/api/execute", Some(&read_token),
        &json!({"sql": "SELECT name FROM items ORDER BY id"}))).await;
    assert_eq!(status, 200, "read execute said {out}");
    assert_eq!(out["rows"], json!([["Alice"], ["Bob"]]));

    // A read token cannot write, at the control plane, not just in the UI.
    let (status, _) = http_json(addr, &req("POST", "/api/execute", Some(&read_token),
        &json!({"sql": "INSERT INTO items VALUES (3, 'Eve', 10)"}))).await;
    assert_eq!(status, 403, "read token write must be denied");

    // Suspending the tenant ends every session the same opaque way.
    fx.plane.suspend_tenant(&tenant_id).await?;
    let (status, _, body) = http_raw(addr, &req("POST", "/api/sign-in", None,
        &json!({"tenant": "uico", "login": "admin@uico.test", "password": "s3cret-admin-pass"}))).await;
    assert_eq!(status, 401);
    assert_eq!(body, failure_bodies[0], "suspended sign-in must be the same opaque failure");
    let (status, _) = http_json(addr, &req("GET", "/api/tables", Some(&read_token), &json!({}))).await;
    assert_eq!(status, 401, "a suspended tenant's token must stop working at once");

    server.abort();
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worksheets_and_catalog_search_are_tenant_scoped() -> TestResult {
    let Some(fx) = setup("worksheets").await? else { return Ok(()); };
    let (addr, server) = fx.serve_http().await;

    let a = fx.plane.provision_tenant("aco", "admin@aco.test", "s3cret-admin-pass", None, None, None).await?;
    let _b = fx.plane.provision_tenant("bco", "admin@bco.test", "s3cret-admin-pass", None, None, None).await?;
    let a_signin = fx.plane.sign_in("aco", "admin@aco.test", "s3cret-admin-pass").await?;
    let b_signin = fx.plane.sign_in("bco", "admin@bco.test", "s3cret-admin-pass").await?;
    let (a_token, b_token) = (a_signin.token.clone(), b_signin.token.clone());

    // Catalog: A has a table, B does not. Describe and search see only
    // the caller's namespace.
    for sql in [
        "CREATE TABLE items (id BIGINT NOT NULL, name VARCHAR, salary BIGINT)",
        "INSERT INTO items VALUES (1, 'Alice', 100)",
    ] {
        let (status, out) = http_json(addr, &req("POST", "/api/execute", Some(&a.token), &json!({"sql": sql}))).await;
        assert_eq!(status, 200, "execute {sql} said {out}");
    }
    let (status, out) = http_json(addr, &req("POST", "/api/describe", Some(&a_token), &json!({"table": "items"}))).await;
    assert_eq!(status, 200);
    let col_names: Vec<&str> = out["columns"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(col_names, ["id", "name", "salary"]);

    let (status, out) = http_json(addr, &req("POST", "/api/search", Some(&a_token), &json!({"query": "SAL"}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["matches"], json!([{"table": "items", "columns": ["salary"]}]),
        "search is case-insensitive over names and columns: {out}");

    let (status, out) = http_json(addr, &req("POST", "/api/search", Some(&b_token), &json!({"query": "sal"}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["matches"], json!([]), "B must not see A's catalog: {out}");
    let (status, _) = http_json(addr, &req("POST", "/api/describe", Some(&b_token), &json!({"table": "items"}))).await;
    assert_eq!(status, 404, "B describing A's table must be not found");

    // Worksheets: create, list, update, delete, all scoped to the owner.
    let (status, saved) = http_json(addr, &req("POST", "/api/worksheets", Some(&a_token),
        &json!({"name": "Revenue check", "sql": "SELECT * FROM items"}))).await;
    assert_eq!(status, 200, "save said {saved}");
    let ws_id = saved["id"].as_str().unwrap().to_string();
    assert_eq!(saved["name"], "Revenue check");

    let (status, out) = http_json(addr, &req("GET", "/api/worksheets", Some(&a_token), &json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["worksheets"].as_array().unwrap().len(), 1);
    let (status, out) = http_json(addr, &req("GET", "/api/worksheets", Some(&b_token), &json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["worksheets"], json!([]), "B must not list A's worksheets");

    let (status, updated) = http_json(addr, &req("POST", "/api/worksheets", Some(&a_token),
        &json!({"id": ws_id, "name": "Revenue check v2", "sql": "SELECT id FROM items"}))).await;
    assert_eq!(status, 200);
    assert_eq!(updated["name"], "Revenue check v2");
    assert_eq!(updated["sql"], "SELECT id FROM items");

    // B cannot update or delete A's worksheet; both read as not found.
    let (status, _) = http_json(addr, &req("POST", "/api/worksheets", Some(&b_token),
        &json!({"id": ws_id, "name": "Hijack", "sql": "SELECT 1"}))).await;
    assert_eq!(status, 404, "B updating A's worksheet must be not found");
    let (status, _) = http_json(addr, &req("POST", "/api/worksheets/delete", Some(&b_token),
        &json!({"id": ws_id}))).await;
    assert_eq!(status, 404, "B deleting A's worksheet must be not found");

    let (status, _) = http_json(addr, &req("POST", "/api/worksheets/delete", Some(&a_token),
        &json!({"id": ws_id}))).await;
    assert_eq!(status, 200);
    let (status, out) = http_json(addr, &req("GET", "/api/worksheets", Some(&a_token), &json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(out["worksheets"], json!([]));

    // An empty name is a bad request, and no token is a 401.
    let (status, _) = http_json(addr, &req("POST", "/api/worksheets", Some(&a_token),
        &json!({"name": "  ", "sql": "SELECT 1"}))).await;
    assert_eq!(status, 400);
    let (status, _) = http_json(addr, &req("GET", "/api/worksheets", None, &json!({}))).await;
    assert_eq!(status, 401);

    server.abort();
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn analytics_http_and_mcp_share_owned_worksheets_and_cost_records() -> TestResult {
    let Some(fx) = setup("analytics").await? else { return Ok(()); };
    let tenant = fx.plane.provision_tenant("analytics", "owner", "analytics-password", None, None, None).await?;
    let other = fx.plane.provision_tenant("other", "owner", "other-password", None, None, None).await?;
    let member = fx.plane.create_user(&tenant.tenant.id, "member", "member-password", opensnow_control::Role::Member).await?;
    let member_token = fx.plane.issue_token(&tenant.tenant.id, &member.id, vec![opensnow_control::TokenScope::Write], None).await?.token;
    let read = fx.plane.sign_in("analytics", "owner", "analytics-password").await?.token;
    let (addr, server) = fx.serve_http().await;
    let request = |method, path, token, body| {
        let wire = req(method, path, token, &body);
        async move { http_json(addr, &wire).await }
    };
    async fn call(addr: std::net::SocketAddr, token: &str, name: &str, arguments: Value) -> (bool, Value) {
        let (status, response) = http_json(addr, &req("POST", "/mcp", Some(token), &json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}
        }))).await;
        assert_eq!(status, 200);
        let result = &response["result"];
        let text = result["content"][0]["text"].as_str().unwrap();
        let is_error = result["isError"].as_bool().unwrap();
        (is_error, serde_json::from_str(text).unwrap_or_else(|_| json!(text)))
    }

    let mut spec = json!({"$schema": "https://vega.github.io/schema/vega-lite/v5.json", "mark": "bar",
        "encoding": {"x": {"field": "category", "type": "nominal"}, "y": {"field": "total", "type": "quantitative"}}});
    let (status, good) = request("POST", "/api/worksheets", Some(&read), json!({
        "name": "Revenue", "sql": "SELECT 'west' AS category, 200 AS total", "chart_spec": spec
    })).await;
    assert_eq!(status, 200, "{good}");
    let (status, bad) = request("POST", "/api/worksheets", Some(&read), json!({
        "name": "Broken", "sql": "SELECT * FROM absent"
    })).await;
    assert_eq!(status, 200, "{bad}");
    let good_id = good["id"].as_str().unwrap();
    let bad_id = bad["id"].as_str().unwrap();
    let (status, board) = request("POST", "/api/dashboards", Some(&read), json!({
        "name": "Warehouse health", "worksheet_ids": [bad_id, good_id]
    })).await;
    assert_eq!(status, 200, "{board}");
    let board_id = board["id"].as_str().unwrap();
    let board_path = format!("/api/dashboards/{board_id}");
    let chart_path = format!("/api/chart-spec/{good_id}");
    for outsider in [&other.token, &member_token] {
        for path in [&board_path, &chart_path] {
            assert_eq!(request("GET", path, Some(outsider), json!({})).await.0, 404);
        }
        assert_eq!(request("POST", "/api/dashboards", Some(outsider), json!({
            "name": "Owned elsewhere", "worksheet_ids": [good_id]
        })).await.0, 404);
        assert_eq!(request("POST", "/api/chart-spec", Some(outsider), json!({
            "worksheet_id": good_id, "chart_spec": null
        })).await.0, 404);
        assert!(call(addr, outsider, "get_dashboard", json!({"dashboard_id": board_id})).await.0);
    }

    spec["mark"] = json!("line");
    let args = json!({"worksheet_id": good_id, "chart_spec": spec});
    let (error, refused) = call(addr, &read, "set_chart_spec", args.clone()).await;
    assert!(error && refused.as_str().unwrap().contains("token scope"));
    assert_eq!(call(addr, &tenant.token, "set_chart_spec", args.clone()).await, (false, args));
    let mut invalid_spec = spec.clone();
    invalid_spec["data"] = json!({"url": "https://example.invalid/data.json"});
    assert_eq!(request("POST", "/api/chart-spec", Some(&read), json!({
        "worksheet_id": good_id, "chart_spec": invalid_spec
    })).await.0, 400);
    let (status, worksheet) = request("POST", "/api/worksheets", Some(&read), json!({
        "id": good_id, "name": "Revenue updated", "sql": good["sql"]
    })).await;
    assert_eq!(status, 200);
    assert_eq!(worksheet["chart_spec"], spec);

    let (status, updated) = request("GET", &board_path, Some(&read), json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(updated["tiles"][0]["id"], bad_id);
    assert_eq!(updated["tiles"][1]["chart_spec"], spec);
    let (_, second) = request("POST", "/api/dashboards", Some(&read), json!({
        "name": "Another view", "worksheet_ids": [good_id]
    })).await;
    let second_id = second["id"].as_str().unwrap();
    let (error, second) = call(addr, &read, "get_dashboard", json!({"dashboard_id": second_id})).await;
    assert!(!error);
    assert_eq!(second["tiles"][0]["chart_spec"], spec);

    let refresh = |id| req("POST", "/api/dashboards/refresh-tile", Some(&read), &json!({
        "dashboard_id": board_id, "worksheet_id": id
    }));
    let (bad_wire, good_wire) = (refresh(bad_id), refresh(good_id));
    let (bad_refresh, good_refresh) = tokio::join!(http_json(addr, &bad_wire), http_json(addr, &good_wire));
    assert_eq!(bad_refresh.0, 500);
    let failed_cost = &bad_refresh.1["cost_record"];
    assert_eq!(failed_cost["status"], "failed");
    assert_eq!(good_refresh.0, 200, "{}", good_refresh.1);
    assert_eq!(good_refresh.1["rows"], json!([["west", "200"]]));
    let (status, history) = request("GET", "/api/cost-records", Some(&read), json!({})).await;
    assert_eq!(status, 200);
    let records = history["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert!(records.contains(failed_cost));
    let outcome = &good_refresh.1["outcome"];
    let completed = records.iter().find(|r| r["seq"] == outcome["cost_record_seq"]).unwrap();
    assert_eq!(completed["cost_dollars"], outcome["cost_dollars"]);
    let (error, latest) = call(addr, &read, "get_dashboard", json!({"dashboard_id": board_id})).await;
    assert!(!error);
    assert!(latest["tiles"][0]["latest_result"].is_null());
    assert_eq!(latest["tiles"][1]["latest_result"]["outcome"], *outcome);

    let (status, refresh_all) = request("POST", "/api/dashboards/refresh", Some(&read), json!({
        "dashboard_id": board_id
    })).await;
    assert_eq!(status, 200, "{refresh_all}");
    assert_eq!(refresh_all["tiles"][0]["status"], 500);
    assert_eq!(refresh_all["tiles"][1]["status"], 200);
    let charged = refresh_all["tiles"][0]["data"]["cost_record"]["cost_dollars"].as_f64().unwrap()
        + refresh_all["tiles"][1]["data"]["outcome"]["cost_dollars"].as_f64().unwrap();
    assert_eq!(refresh_all["last_refresh"]["cost_dollars"], charged);
    let (_, dashboards) = request("GET", "/api/dashboards", Some(&read), json!({})).await;
    let refreshed = dashboards["dashboards"].as_array().unwrap().iter().find(|d| d["id"] == board_id).unwrap();
    assert_eq!(refreshed["last_refresh"], refresh_all["last_refresh"]);

    let capped = fx.plane.provision_tenant("capped", "owner", "capped-password", Some(0), None, None).await?;
    let worksheet = fx.plane.save_worksheet(&capped.token, None, "Blocked", "SELECT 1").await?;
    let dashboard = fx.plane.save_dashboard(&capped.token, None, "Limits", &[worksheet.id.clone()]).await?;
    let (status, result) = request("POST", "/api/dashboards/refresh-tile", Some(&capped.token), json!({
        "dashboard_id": dashboard.id, "worksheet_id": worksheet.id
    })).await;
    assert_eq!(status, 403);
    assert_eq!(result["cost_cap"], true);
    assert!(result["cost_record"].is_null());

    assert_eq!(request("POST", "/api/worksheets/delete", Some(&read), json!({"id": bad_id})).await.0, 200);
    let (_, board_after_delete) = request("GET", &board_path, Some(&read), json!({})).await;
    assert_eq!(board_after_delete["worksheet_ids"], json!([good_id]));
    assert!(board_after_delete["last_refresh"].is_null());
    assert_eq!(request("POST", "/api/dashboards/delete", Some(&read), json!({"id": second_id})).await.0, 200);
    let second_path = format!("/api/dashboards/{second_id}");
    assert_eq!(request("GET", &second_path, Some(&read), json!({})).await.0, 404);

    fx.plane.suspend_tenant(&tenant.tenant.id).await?;
    for path in [&board_path, &chart_path] {
        assert_eq!(request("GET", path, Some(&read), json!({})).await, (401, json!({"error": "authentication failed"})));
    }
    server.abort();
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn definitions_http_worksheet_dashboard_cap_and_session() -> TestResult {
    let Some(fx) = setup("definitions").await? else { return Ok(()); };
    let owner = fx.plane.provision_tenant("alpha", "tom", "admin-password", None, None, None).await?;
    let other = fx.plane.provision_tenant("other", "bob", "other-password", None, None, None).await?;
    let read = fx.plane.sign_in("alpha", "tom", "admin-password").await?.token;
    let (addr, server) = fx.serve_http().await;
    let request = |method, path, token, body| {
        let wire = req(method, path, Some(token), &body);
        async move { http_json(addr, &wire).await }
    };
    let text = "name: sales\nkind: metric\nmeaning: Booked sales\nsql:\n  SELECT 8 AS amount";
    let input = json!({"definition_text": text});
    let sql = "SELECT * FROM metrics.sales";
    assert_eq!(request("POST", "/api/definitions", &read, input.clone()).await.0, 403);
    let (status, saved) = request("POST", "/api/definitions", &owner.token, input.clone()).await;
    assert_eq!(status, 200, "{saved}");
    let (status, listed) = request("GET", "/api/definitions", &read, json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(listed["definitions"], json!([saved]));
    let (_, found) = request("GET", "/api/definitions/sales", &read, json!({})).await;
    assert_eq!(found["definition_text"], text);
    assert_eq!(request("GET", "/api/definitions/sales", &other.token, json!({})).await.0, 404);
    assert_eq!(request("POST", "/api/execute", &other.token, json!({"sql":sql})).await,
               (404, json!({"error":"metric sales not found", "cost_record":null})));
    let (status, run) = request("POST", "/api/execute", &read, json!({"sql":sql})).await;
    assert_eq!(status, 200, "{run}");
    assert_eq!(run["definitions_used"], json!([{"name":"sales","status":"draft","version":1}]));
    assert_eq!(run["definitions"][0]["sql_text"], "SELECT 8 AS amount");
    let cert = json!({"name":"sales","status":"governed"});
    assert_eq!(request("POST", "/api/definitions/certify", &read, cert.clone()).await.0, 403);
    let (_, governed) = request("POST", "/api/definitions/certify", &owner.token, cert).await;
    assert_eq!(governed["certified_by"], "tom");
    let (status, head, bundle) = http_raw(addr, &req("GET", "/api/definitions/export", Some(&read), &json!({}))).await;
    assert_eq!(status, 200);
    assert!(head.contains("text/plain") && bundle.contains(text) && bundle.contains("governed"));
    assert!(!bundle.contains("ice."));
    let ws = fx.plane.save_worksheet(&read, None, "Sales", sql).await?;
    let board = fx.plane.save_dashboard(&read, None, "Scoreboard", &[ws.id.clone()]).await?;
    let (status, tile) = request("POST", "/api/dashboards/refresh-tile", &read,
        json!({"dashboard_id":board.id,"worksheet_id":ws.id})).await;
    assert_eq!(status, 200, "{tile}");
    assert_eq!(tile["rows"], run["rows"]);
    assert_eq!(tile["definitions_used"][0]["status"], "governed");
    let records = fx.plane.cost_records(&read).await?;
    assert_eq!(records.len(), 2);
    for (record, output) in records.iter().zip([run, tile]) {
        assert_eq!(json!(record.metric_refs), output["definitions_used"]);
        assert_eq!(record.seq, output["outcome"]["cost_record_seq"]);
        assert!(record.sql.as_ref().unwrap().contains("(SELECT 8 AS amount) AS sales"));
    }
    fx.plane.update_cost_cap(&owner.tenant.id, Some(0)).await?;
    let (status, refused) = request("POST", "/api/execute", &read, json!({"sql":sql})).await;
    assert_eq!(status, 403);
    assert!(refused["cost_record"].is_null());
    assert_eq!(fx.plane.cost_records(&read).await?.len(), 2);
    assert_eq!(request("POST", "/api/definitions/delete", &owner.token, json!({"name":"sales"})).await.0, 200);
    fx.plane.suspend_tenant(&owner.tenant.id).await?;
    for path in ["/api/definitions", "/api/definitions/sales", "/api/definitions/export"] {
        assert_eq!(request("GET", path, &read, json!({})).await, (401, json!({"error":"authentication failed"})));
    }
    server.abort();
    fx.teardown().await
}

#[path = "support/ai_provider.rs"]
mod ai_provider;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ai_admin_and_worksheet_isolation() -> TestResult {
    use opensnow_control::{Role, TokenScope};
    let Some(fx) = setup("ai_http").await? else {
        return Ok(());
    };
    let (addr, server) = fx.serve_http().await;
    let request = |method, path, token, body| {
        let wire = req(method, path, Some(token), &body);
        async move { http_json(addr, &wire).await }
    };
    let alpha = fx
        .plane
        .provision_tenant("alpha", "tom", "admin-password", None, None, None)
        .await?;
    let beta = fx
        .plane
        .provision_tenant("beta", "bob", "admin-password", None, None, None)
        .await?;
    let read = fx
        .plane
        .sign_in("alpha", "tom", "admin-password")
        .await?
        .token;
    let member = fx
        .plane
        .create_user(&alpha.tenant.id, "member", "member-password", Role::Member)
        .await?;
    let write = fx
        .plane
        .issue_token(&alpha.tenant.id, &member.id, vec![TokenScope::Write], None)
        .await?
        .token;
    let provider = ai_provider::Provider::start().await;
    let other = ai_provider::Provider::start().await;
    let endpoint = "/api/ai-provider";
    let test = "/api/ai-provider/test";
    let delete = "/api/ai-provider/delete";
    let run = "/api/execute";
    let query = json!({"sql":"SELECT ai_complete('hello')"});
    for path in [endpoint, test, delete] {
        for token in [&read, &write] {
            assert_eq!(request("POST", path, token, provider.form()).await.0, 403);
        }
        assert_eq!(
            request("POST", path, "bad", provider.form()).await,
            (401, json!({"error":"authentication failed"}))
        );
    }
    assert_eq!(provider.count(), 0);
    let (_, error) = request("POST", run, &read, query.clone()).await;
    assert!(error["error"].as_str().unwrap().contains("not set up"));
    let (code, response) = request("POST", test, &alpha.token, provider.form()).await;
    assert_eq!(code, 200, "{response}");
    assert!(response["elapsed_ms"].is_number());
    assert!(request("GET", endpoint, &read, json!({})).await.1["provider"].is_null());
    let (_, saved) = request("POST", endpoint, &alpha.token, provider.form()).await;
    assert_eq!(saved["provider"]["enabled"], false);
    assert_eq!(request("GET", endpoint, &read, json!({})).await.1, saved);
    assert!(
        !saved.to_string().contains("test-key-59") && !saved.to_string().contains("credential")
    );
    let (_, error) = request("POST", run, &read, query.clone()).await;
    assert!(error["error"].as_str().unwrap().contains("turned off"));
    assert!(error["cost_record"].is_null());
    assert_eq!(provider.count(), 1);
    // A saved key must never follow a form's changed endpoint.
    assert_eq!(
        request("POST", test, &alpha.token, json!({"base_url":other.url}))
            .await
            .0,
        400
    );
    assert_eq!(other.count(), 0);
    assert!(request("GET", endpoint, &beta.token, json!({})).await.1["provider"].is_null());
    request("POST", endpoint, &alpha.token, json!({"enabled":true})).await;
    let mut form = other.form();
    form["enabled"] = json!(true);
    form["name"] = json!("Beta");
    request("POST", endpoint, &beta.token, form).await;
    let (_, b) = request("POST", run, &beta.token, query.clone()).await;
    assert_eq!(b["ai_usage"]["provider"], "Beta", "{b}");
    let text =
        "name: reply\nkind: metric\nmeaning: Reply\nsql:\n  SELECT ai_complete('hello') AS answer";
    fx.plane.save_definition(&alpha.token, None, text).await?;
    let ws = fx
        .plane
        .save_worksheet(&read, None, "Inbox", "SELECT * FROM metrics.reply")
        .await?;
    let board = fx
        .plane
        .save_dashboard(&read, None, "Overview", &[ws.id.clone()])
        .await?;
    let (_, tile) = request(
        "POST",
        "/api/dashboards/refresh-tile",
        &read,
        json!({"dashboard_id":board.id,"worksheet_id":ws.id}),
    )
    .await;
    assert_eq!(tile["ai_usage"]["calls"], 1, "{tile}");
    assert_eq!(tile["definitions_used"][0]["name"], "reply");
    let (_, failed) = request(
        "POST",
        run,
        &read,
        json!({"sql":"SELECT ai_complete('401')"}),
    )
    .await;
    assert_eq!(failed["cost_record"]["ai_usage"]["calls"], 1);
    assert!(!failed.to_string().contains("private-provider-error"));
    let (_, history) = request("GET", "/api/cost-records", &read, json!({})).await;
    assert_eq!(history["records"].as_array().unwrap().len(), 2);
    assert_eq!(history["records"][1], failed["cost_record"]);
    assert_eq!(history["records"][0]["ai_usage"], tile["ai_usage"]);
    assert_eq!(provider.count(), 3);
    assert_eq!(other.count(), 1);
    fx.plane.update_cost_cap(&alpha.tenant.id, Some(0)).await?;
    assert_eq!(request("POST", run, &read, query).await.0, 403);
    assert_eq!(provider.count(), 3);
    assert_eq!(
        request("POST", delete, &alpha.token, json!({})).await.0,
        200
    );
    assert_eq!(
        request("GET", endpoint, &beta.token, json!({})).await.1["provider"]["name"],
        "Beta"
    );
    server.abort();
    fx.teardown().await
}

#[test]
fn chart_precision() {
    let status = std::process::Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/chart-precision.mjs"))
        .status()
        .expect("run chart precision checks with Node.js");
    assert!(status.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dashboard_refresh_stops_before_charging_for_skipped_tiles() -> TestResult {
    let Some(fx) = setup("budget").await? else { return Ok(()); };
    let (addr, server) = fx.serve_http().await;
    let many_rows = "WITH digits AS (SELECT 0 AS n UNION ALL SELECT 1 UNION ALL SELECT 2
        UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6
        UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9)
        SELECT 1 FROM digits a CROSS JOIN digits b CROSS JOIN digits c
        CROSS JOIN digits d CROSS JOIN digits e LIMIT 50000";
    // Hit the row limit exactly, then independently cross the byte limit with nine single rows.
    for (name, sql, executed, rows) in [
        ("rowlimit", many_rows, 2, 50_000),
        ("bytelimit", "SELECT repeat('x', 950000)", 9, 1),
    ] {
        let token = fx.plane.provision_tenant(name, "owner", "budget-password", None, None, None).await?.token;
        let mut ids = Vec::new();
        for i in 0..executed + 2 {
            ids.push(fx.plane.save_worksheet(&token, None, &format!("Tile {i}"), sql).await?.id);
        }
        let board = fx.plane.save_dashboard(&token, None, name, &ids).await?;
        let (status, _, body) = http_raw(addr, &req("POST", "/api/dashboards/refresh", Some(&token),
            &json!({"dashboard_id": board.id}))).await;
        assert_eq!(status, 200);
        assert!(body.len() < 9 * 1024 * 1024);
        let response: Value = serde_json::from_str(&body)?;
        let tiles = response["tiles"].as_array().unwrap();
        assert_eq!(tiles.len(), ids.len());
        let (status, history) = http_json(addr, &req("GET", "/api/cost-records", Some(&token), &json!({}))).await;
        assert_eq!(status, 200);
        let records = history["records"].as_array().unwrap();
        assert_eq!(records.len(), executed, "{name}: {}", tiles[0]["data"]["error"]);
        let mut charged = 0.0;
        for (i, tile) in tiles.iter().enumerate() {
            assert_eq!(tile["worksheet_id"], ids[i]);
            let data = &tile["data"];
            if i < executed {
                assert_eq!(tile["status"], 200);
                assert_eq!(data["rows"].as_array().unwrap().len(), rows);
                let outcome = &data["outcome"];
                assert!(records.iter().any(|record| record["seq"] == outcome["cost_record_seq"]));
                charged += outcome["cost_dollars"].as_f64().unwrap();
            } else {
                assert_eq!(tile["status"], 413);
                assert!(data["error"].as_str().unwrap().starts_with("dashboard refresh budget exceeded:"));
                assert!(data.get("cost_record").is_none());
            }
        }
        assert_eq!(response["last_refresh"]["cost_dollars"], charged);
    }
    server.abort();
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dashboard_save_limits_reject_excess_tiles_and_oversized_results() -> TestResult {
    let Some(fx) = setup("savelimits").await? else { return Ok(()); };
    let token = fx.plane.provision_tenant("limits", "owner", "limits-password", None, None, None).await?.token;
    let (addr, server) = fx.serve_http().await;
    let ws = fx.plane.save_worksheet(&token, None, "Large", "SELECT repeat('x', 1048576)").await?;
    let ids = vec![ws.id.clone(); opensnow_control::analytics::MAX_TILES_PER_DASHBOARD + 1];
    let (status, error) = http_json(addr, &req("POST", "/api/dashboards", Some(&token),
        &json!({"name": "Too many", "worksheet_ids": ids}))).await;
    assert_eq!(status, 400);
    assert!(error["error"].as_str().unwrap().contains("at most 24 tiles"));

    let board = fx.plane.save_dashboard(&token, None, "Large", std::slice::from_ref(&ws.id)).await?;
    let (status, error) = http_json(addr, &req("POST", "/api/dashboards/refresh-tile", Some(&token),
        &json!({"dashboard_id": board.id, "worksheet_id": ws.id}))).await;
    assert_eq!(status, 400);
    assert!(error["error"].as_str().unwrap().contains("tile result exceeds"));
    assert!(error["cost_record"]["seq"].is_number());
    let path = format!("/api/dashboards/{}", board.id);
    let (status, opened) = http_json(addr, &req("GET", &path, Some(&token), &json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(opened["tiles"][0]["id"], ws.id);
    assert!(opened["tiles"][0]["latest_result"].is_null());
    server.abort();
    fx.teardown().await
}
