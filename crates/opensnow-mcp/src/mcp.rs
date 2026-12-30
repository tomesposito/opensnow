//! MCP server: JSON-RPC 2.0 with the tool set from SOLUTION_DESIGN.md
//! Section 6.3. One handler serves both transports: stdio over a local
//! database, and HTTP over the hosted control plane.
//!
//! Safety shape: `query` takes read statements only, `execute_write`
//! takes write statements only, and the hosted path still runs every
//! call through the control plane's token scope check. The default
//! token scope in the control plane is read, so a fresh agent token
//! cannot write until a write token is issued.

use std::sync::Arc;
use std::time::Instant;

use opensnow_control::{Access, ControlPlane, attaches::{Action, valid_table}};
use serde_json::{json, Value};

use crate::local::LocalDb;
use crate::{query_result_to_json, record_to_json, summary_to_json};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

enum Mode {
    Local(LocalDb),
    Hosted(Arc<ControlPlane>),
}

pub struct McpServer {
    mode: Mode,
}

const DOCS: &[(&str, &str)] = &[
    ("COMPATIBILITY.md", include_str!("../../../docs/COMPATIBILITY.md")),
    ("COST-MODEL.md", include_str!("../../../docs/COST-MODEL.md")),
    ("ENGINE-SERVICE.md", include_str!("../../../docs/ENGINE-SERVICE.md")),
    ("CONTROL-PLANE.md", include_str!("../../../docs/CONTROL-PLANE.md")),
    ("METERING.md", include_str!("../../../docs/METERING.md")),
    ("MCP.md", include_str!("../../../docs/MCP.md")),
    ("ANALYTICS.md", include_str!("../../../docs/ANALYTICS.md")),
    ("WORKSHEETS-UI.md", include_str!("../../../docs/WORKSHEETS-UI.md")),
    ("SOLUTION_DESIGN.md", include_str!("../../../SOLUTION_DESIGN.md")),
];

pub(crate) fn parse_sizing(args: &Value, required: bool)
    -> opensnow_control::Result<Option<opensnow_control::WarehouseSizing>>
{
    if required && args.get("sizing").is_none() {
        return Err(opensnow_control::ControlError::InvalidInput("sizing is required".into()));
    }
    serde_json::from_value(args["sizing"].clone())
        .map_err(|e| opensnow_control::ControlError::InvalidInput(format!("invalid sizing: {e}")))
}

fn tool_defs() -> Value {
    let sizing = json!({"type":["object","null"], "additionalProperties":false,
        "required":["memory_bytes","max_concurrent"], "properties":{
            "memory_bytes":{"type":"integer","minimum":1},
            "max_concurrent":{"type":"integer","minimum":1}
        }});
    let worksheet = json!({"type": "object", "properties": {"worksheet_id": {"type": "string"}}, "required": ["worksheet_id"]});
    let sql = json!({"type": "object", "properties": {"sql": {"type": "string"}}, "required": ["sql"]});
    let table = json!({"type": "object", "properties": {"table": {"type": "string"}}, "required": ["table"]});
    json!([
        {"name": "provision_database", "description": "Create a database and return its scoped token. Hosted: provisions a tenant in under 5 seconds. Local: returns the open local database.", "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}, "admin_login": {"type": "string"}, "admin_password": {"type": "string"}, "cost_cap_units": {"type": "integer"}, "sizing": sizing}}},
        {"name":"update_sizing", "description":"Hosted admins with write scope can resize their workspace. Send null to restore defaults.",
            "inputSchema":{"type":"object","required":["sizing"],"properties":{"sizing":sizing}}},
        {"name":"list_ai_functions","description":"Show five SQL AI functions, limits, provider, model and whether AI is enabled.","inputSchema":{"type":"object","properties":{}}},
        {"name":"get_ai_provider","description":"Read the AI connection and this month's reported usage. No credential is returned.","inputSchema":{"type":"object","properties":{}}},
        {"name":"set_ai_provider","description":"Connect or edit one OpenAI-compatible provider. Hosted requires admin and write scope. New connections start off. Blank credential keeps the saved key. test_only makes one small billable call and saves nothing.","inputSchema":{"type":"object","properties":{
            "name":{"type":"string"},"base_url":{"type":"string"},"model":{"type":"string"},
            "credential":{"type":"string","writeOnly":true},"monthly_token_cap":{"type":["integer","null"],"minimum":1},
            "enabled":{"type":"boolean"},"test_only":{"type":"boolean"}
        }}},
        {"name":"delete_ai_provider","description":"Delete the connection and stored credential. Hosted requires admin and write scope.","inputSchema":{"type":"object","properties":{}}},
        {"name":"attach_catalog","description":"Connect a read-only share. Requires write scope.","inputSchema":{"type":"object","required":["name","url","warehouse","secret"],"properties":{"name":{"type":"string"},"url":{"type":"string"},"warehouse":{"type":"string"},"secret":{"type":"string","writeOnly":true},"auth_mode":{"enum":["credential","token"],"default":"credential"},"scope":{"type":"string","default":"session:role:external"},"expires_at":{"type":"string"}}}},
        {"name":"list_attached_catalogs","description":"List shared catalogs, expiry and access status.","inputSchema":{"type":"object","properties":{}}},
        {"name":"detach_catalog","description":"Remove a share and its stored token. Requires write scope.","inputSchema":{"type":"object","required":["name"],"properties":{"name":{"type":"string"}}}},
        {"name": "list_tables", "description": "List your tables and read-only shared tables. The external array identifies shared names.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "describe_table", "description": "Show columns and types for a listed table. Shared tables include their source catalog and current snapshot.", "inputSchema": table},
        {"name": "search_schema", "description": "Find tables and columns whose names contain the query text, case-insensitive.", "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}},
        {"name": "sample_rows", "description": "Read sample rows from table or catalog.namespace.table (default 10, max 100).", "inputSchema": {"type": "object", "properties": {"table": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["table"]}},
        {"name": "query", "description": "Run one read-only SQL statement. Write statements are refused; use execute_write.", "inputSchema": sql},
        {"name": "execute_write", "description": "Run one write statement (create, insert, update, delete, merge, drop). Hosted: needs a write-scope token.", "inputSchema": sql},
        {"name": "list_definitions", "description": "List shared metrics and terms, with meaning, version and certification status.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "get_definition", "description": "Read the full definition text and certification stamp. Query a metric with FROM metrics.<name>.", "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}},
        {"name": "set_definition", "description": "Save a draft with name:, kind: (term or metric), meaning: and, for metrics, sql: followed by one read-only SELECT on unqualified tables. Supply id to edit. Requires write scope.", "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}, "definition_text": {"type": "string"}}, "required": ["definition_text"]}},
        {"name": "certify_definition", "description": "Certify a definition or return it to draft. Hosted: requires an admin with write scope.", "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}, "status": {"type": "string", "enum": ["governed", "draft"]}}, "required": ["name", "status"]}},
        {"name": "get_chart_spec", "description": "Read a worksheet's Vega-Lite v5 chart.", "inputSchema": worksheet},
        {"name": "set_chart_spec", "description": "Set a worksheet's Vega-Lite v5 chart or clear it with null. Hosted: requires write scope.", "inputSchema": {"type": "object", "properties": {"worksheet_id": {"type": "string"}, "chart_spec": {"type": ["object", "null"]}}, "required": ["worksheet_id", "chart_spec"]}},
        {"name": "list_dashboards", "description": "List the caller's dashboards.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "get_dashboard", "description": "Read one dashboard with its ordered tiles and latest results.", "inputSchema": {"type": "object", "properties": {"dashboard_id": {"type": "string"}}, "required": ["dashboard_id"]}},
        {"name": "cost_records", "description": "The caller's query log: every executed query with its cost in dollars.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "cost_summary", "description": "The caller's cost totals across all recorded queries.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "docs_search", "description": "Search the shipped opensnow docs and return matching lines.", "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}},
    ])
}

impl McpServer {
    pub fn local(db: LocalDb) -> Self { Self { mode: Mode::Local(db) } }
    pub fn hosted(plane: Arc<ControlPlane>) -> Self { Self { mode: Mode::Hosted(plane) } }

    fn require_token<'a>(&self, auth: Option<&'a str>) -> Result<Option<&'a str>, BoxError> {
        match self.mode {
            Mode::Local(_) => Ok(None),
            Mode::Hosted(_) => auth.filter(|t| !t.is_empty()).map(Some)
                .ok_or_else(|| -> BoxError { "authentication failed".into() }),
        }
    }

    async fn execute(&self, auth: Option<&str>, sql: &str, want: Access) -> Result<Value, BoxError> {
        let access = opensnow_control::service::classify_sql(sql)?;
        if access != want {
            return Err(match want {
                Access::Read => "query takes read statements only; use execute_write for writes".into(),
                Access::Write => "execute_write takes write statements only; use query for reads".into(),
            });
        }
        let result = match &self.mode {
            Mode::Local(db) => db.execute(sql).await?,
            Mode::Hosted(plane) => {
                let token = self.require_token(auth)?.unwrap();
                plane.execute_authenticated(token, sql).await.map_err(|e| -> BoxError { e.to_string().into() })?
            }
        };
        Ok(query_result_to_json(&result))
    }

    async fn list_tables(&self, auth: Option<&str>) -> Result<Value, BoxError> {
        let names = match &self.mode {
            Mode::Local(db) => db.list_tables().await?,
            Mode::Hosted(plane) => {
                let token = self.require_token(auth)?.unwrap();
                plane.list_tables(token).await.map_err(|e| -> BoxError { e.to_string().into() })?
            }
        };
        Ok(table_list(names))
    }

    async fn describe(&self, auth: Option<&str>, table: &str) -> Result<Value, BoxError> {
        if !opensnow_control::attaches::discovery_name(table) { return Err("bad table name".into()); }
        let (columns, snapshot) = match &self.mode {
            Mode::Local(db) => db.table_detail(table).await?,
            Mode::Hosted(plane) => {
                let (cols, snapshot) = plane.table_detail(self.require_token(auth)?.unwrap(), table).await?;
                (cols.into_iter().map(|c| (c.name, c.data_type)).collect(), snapshot)
            }
        };
        Ok(table_detail(table, columns, snapshot, "type"))
    }

    async fn call_tool(&self, name: &str, args: &Value, auth: Option<&str>) -> Result<Value, BoxError> {
        match name {
            "provision_database" => {
                match &self.mode {
                    Mode::Local(db) => Ok(json!({
                        "mode": "local", "namespace": crate::local::LOCAL_NAMESPACE,
                        "path": db.root.display().to_string(),
                        "note": "local mode needs no account and no token",
                    })),
                    Mode::Hosted(plane) => {
                        let tenant_name = args["name"].as_str().ok_or("name is required")?;
                        let login = args["admin_login"].as_str().ok_or("admin_login is required")?;
                        let password = args["admin_password"].as_str().ok_or("admin_password is required")?;
                        let cap = args["cost_cap_units"].as_u64();
                        let start = Instant::now();
                        let p = plane.provision_tenant(tenant_name, login, password, cap, None, parse_sizing(args, false)?).await
                            .map_err(|e| -> BoxError { e.to_string().into() })?;
                        Ok(json!({
                            "mode": "hosted", "sizing": p.tenant.sizing, "tenant_id": p.tenant.id, "tenant_name": p.tenant.name,
                            "namespace": p.tenant.namespace, "token": p.token,
                            "token_scopes": ["write"], "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
                            "note": "the token is shown once and never stored in plaintext",
                        }))
                    }
                }
            }
            "update_sizing" => {
                let Mode::Hosted(plane) = &self.mode else { return Err("open the local database with a size".into()); };
                let token = self.require_token(auth)?.unwrap();
                let tenant = plane.update_sizing_authenticated(token, parse_sizing(args, true)?).await?;
                Ok(json!({"tenant_id": tenant.id, "sizing": tenant.sizing}))
            }
            "list_ai_functions" | "get_ai_provider" | "set_ai_provider" | "delete_ai_provider" => {
                use opensnow_control::ai::Action;
                let action = match name {
                    "list_ai_functions" => Action::ListFunctions,
                    "get_ai_provider" => Action::Get,
                    "delete_ai_provider" => Action::Delete,
                    _ if args["test_only"] == true => Action::Test(args),
                    _ => Action::Save(args),
                };
                match &self.mode {
                    Mode::Local(db) => db.ai_provider(action).await,
                    Mode::Hosted(plane) => Ok(plane.ai_provider(self.require_token(auth)?.unwrap(), action).await?),
                }
            }
            "attach_catalog" | "list_attached_catalogs" | "detach_catalog" => {
                let action = match name {
                    "attach_catalog" => Action::create(args)?,
                    "detach_catalog" => Action::Detach(args["name"].as_str().ok_or("name is required")?.into()),
                    _ => Action::List,
                };
                match &self.mode {
                    Mode::Local(db) => db.catalogs(action).await,
                    Mode::Hosted(plane) => Ok(plane.catalogs(self.require_token(auth)?.unwrap(), action).await?),
                }
            }
            "list_tables" => self.list_tables(auth).await,
            "describe_table" => self.describe(auth, args["table"].as_str().ok_or("table is required")?).await,
            "search_schema" => {
                let query = args["query"].as_str().ok_or("query is required")?.to_ascii_lowercase();
                let tables = self.list_tables(auth).await?;
                let mut hits = Vec::new();
                for table in tables["tables"].as_array().cloned().unwrap_or_default() {
                    let table = table.as_str().unwrap_or_default().to_string();
                    let hit = |column: Option<&str>| {
                        let mut hit = json!({"table": table, "column": column});
                        if table.contains('.') { hit["external"] = json!(true); }
                        hit
                    };
                    if table.to_ascii_lowercase().contains(&query) { hits.push(hit(None)); }
                    if let Ok(desc) = self.describe(auth, &table).await {
                        if let Some(columns) = desc["columns"].as_array() {
                            for column in columns {
                                let col = column["name"].as_str().unwrap_or_default();
                                if col.to_ascii_lowercase().contains(&query) {
                                    hits.push(hit(Some(col)));
                                }
                            }
                        }
                    }
                }
                Ok(json!({"matches": hits}))
            }
            "sample_rows" => {
                let table = args["table"].as_str().ok_or("table is required")?;
                if !valid_table(table) {
                    return Err("bad table name".into());
                }
                let limit = args["limit"].as_u64().unwrap_or(10).min(100);
                self.execute(auth, &format!("SELECT * FROM {table} LIMIT {limit}"), Access::Read).await
            }
            "query" => self.execute(auth, args["sql"].as_str().ok_or("sql is required")?, Access::Read).await,
            "execute_write" => self.execute(auth, args["sql"].as_str().ok_or("sql is required")?, Access::Write).await,
            "list_definitions" => {
                let list = match &self.mode {
                    Mode::Local(db) => db.list_definitions().await?,
                    Mode::Hosted(plane) => plane.list_definitions(self.require_token(auth)?.unwrap()).await?,
                };
                Ok(Value::Array(list.iter().map(|d| json!({
                    "name": d.name, "kind": d.kind, "meaning": d.meaning, "status": d.status, "version": d.version
                })).collect()))
            }
            "get_definition" => {
                let name = args["name"].as_str().ok_or("name is required")?;
                Ok(json!(match &self.mode {
                    Mode::Local(db) => db.get_definition(name).await?,
                    Mode::Hosted(plane) => plane.get_definition(self.require_token(auth)?.unwrap(), name).await?,
                }))
            }
            "set_definition" => {
                let text = args["definition_text"].as_str().ok_or("definition_text is required")?;
                let id = args["id"].as_str();
                Ok(json!(match &self.mode {
                    Mode::Local(db) => db.save_definition(id, text).await?,
                    Mode::Hosted(plane) => plane.save_definition(self.require_token(auth)?.unwrap(), id, text).await?,
                }))
            }
            "certify_definition" => {
                let name = args["name"].as_str().ok_or("name is required")?;
                let status = args["status"].as_str().ok_or("status is required")?;
                Ok(json!(match &self.mode {
                    Mode::Local(db) => db.certify_definition(name, status).await?,
                    Mode::Hosted(plane) => plane.certify_definition(self.require_token(auth)?.unwrap(), name, status).await?,
                }))
            }
            "get_chart_spec" => {
                let id = args["worksheet_id"].as_str().ok_or("worksheet_id is required")?;
                let spec = match &self.mode {
                    Mode::Local(db) => db.chart_spec(id).await?,
                    Mode::Hosted(plane) => plane.worksheet(self.require_token(auth)?.unwrap(), id).await?.chart_spec,
                };
                Ok(json!({"worksheet_id": id, "chart_spec": spec}))
            }
            "set_chart_spec" => {
                let id = args["worksheet_id"].as_str().ok_or("worksheet_id is required")?;
                let spec = args.get("chart_spec").ok_or("chart_spec is required")?;
                let spec = (!spec.is_null()).then(|| spec.clone());
                match &self.mode {
                    Mode::Local(db) => db.set_chart_spec(id, spec.clone()).await?,
                    Mode::Hosted(plane) => plane.set_chart_spec(self.require_token(auth)?.unwrap(), id, spec.clone(), true).await?,
                }
                Ok(json!({"worksheet_id": id, "chart_spec": spec}))
            }
            "list_dashboards" => {
                let dashboards = match &self.mode {
                    Mode::Local(db) => db.dashboards(None).await?,
                    Mode::Hosted(plane) => plane.list_dashboards(self.require_token(auth)?.unwrap()).await?,
                };
                Ok(json!({"dashboards": dashboards}))
            }
            "get_dashboard" => {
                let id = args["dashboard_id"].as_str().ok_or("dashboard_id is required")?;
                match &self.mode {
                    Mode::Local(db) => db.dashboard(id).await,
                    Mode::Hosted(plane) => {
                        let (dashboard, tiles) = plane.dashboard(self.require_token(auth)?.unwrap(), id).await?;
                        Ok(crate::analytics::dashboard_json(dashboard, tiles))
                    }
                }
            }
            "cost_records" => {
                let records = match &self.mode {
                    Mode::Local(db) => db.cost_records().await?,
                    Mode::Hosted(plane) => {
                        let token = self.require_token(auth)?.unwrap();
                        plane.cost_records(token).await.map_err(|e| -> BoxError { e.to_string().into() })?
                    }
                };
                Ok(json!({"records": records.iter().map(record_to_json).collect::<Vec<_>>()}))
            }
            "cost_summary" => {
                let summary = match &self.mode {
                    Mode::Local(db) => db.cost_summary().await?,
                    Mode::Hosted(plane) => {
                        let token = self.require_token(auth)?.unwrap();
                        plane.cost_summary(token).await.map_err(|e| -> BoxError { e.to_string().into() })?
                    }
                };
                Ok(summary_to_json(&summary))
            }
            "docs_search" => {
                let query = args["query"].as_str().ok_or("query is required")?.to_ascii_lowercase();
                let mut hits = Vec::new();
                for (doc, text) in DOCS {
                    for line in text.lines() {
                        if line.to_ascii_lowercase().contains(&query) {
                            hits.push(json!({"doc": doc, "line": line.trim()}));
                            if hits.len() >= 20 { break; }
                        }
                    }
                    if hits.len() >= 20 { break; }
                }
                Ok(json!({"matches": hits}))
            }
            _ => Err(format!("unknown tool {name}").into()),
        }
    }

    /// Handles one JSON-RPC message. Returns None for notifications.
    pub async fn handle_jsonrpc(&self, body: &str, auth: Option<&str>) -> Option<String> {
        let request: Value = match serde_json::from_str(body) {
            Ok(v) => v,
            Err(e) => return Some(error_reply(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        let id = request["id"].clone();
        let method = request["method"].as_str().unwrap_or_default();
        if id.is_null() && !method.is_empty() {
            return None; // notification
        }
        let result: Result<Value, BoxError> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": request["params"]["protocolVersion"].as_str().unwrap_or("2025-03-26"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "opensnow", "version": "0.1.0"},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tool_defs()})),
            "tools/call" => {
                let name = request["params"]["name"].as_str().unwrap_or_default().to_string();
                let args = request["params"]["arguments"].clone();
                match self.call_tool(&name, &args, auth).await {
                    Ok(value) => Ok(json!({"content": [{"type": "text", "text": value.to_string()}], "isError": false})),
                    Err(e) => Ok(json!({"content": [{"type": "text", "text": e.to_string()}], "isError": true})),
                }
            }
            _ => return Some(error_reply(id, -32601, &format!("method not found: {method}"))),
        };
        match result {
            Ok(value) => Some(json!({"jsonrpc": "2.0", "id": id, "result": value}).to_string()),
            Err(e) => Some(error_reply(id, -32602, &e.to_string())),
        }
    }
}

fn error_reply(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

// Keep the original string array for clients that use names directly in SQL.
pub(crate) fn table_list(names: Vec<String>) -> Value {
    let external: Vec<_> = names.iter().filter(|n| n.contains('.')).collect();
    if external.is_empty() { return json!({"tables": names}); }
    json!({"tables": names, "external": external})
}

pub(crate) fn table_detail(name: &str, columns: Vec<(String, String)>, snapshot: Option<i64>, key: &str) -> Value {
    let mut result = json!({"table": name, "columns": columns.into_iter().map(|(name, ty)|
        json!({"name": name, (key): ty})).collect::<Vec<_>>()});
    if key == "data_type" { result.as_object_mut().unwrap().remove("table"); }
    if let Some((source, _)) = name.split_once('.') {
        result["external"] = json!(true);
        result["read_only"] = json!(true);
        result["source_catalog"] = json!(source);
        result["current_snapshot"] = json!(snapshot.map(|id| id.to_string()));
    }
    result
}
