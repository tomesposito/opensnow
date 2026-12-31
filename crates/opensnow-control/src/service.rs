//! Tenant lifecycle and the authenticated execute path. One auth check is
//! shared by the in-process SQL endpoint and any future UI caller. There is
//! no HTTP transport in this slice.
use std::{collections::{HashMap, VecDeque}, ops::ControlFlow, sync::Arc, time::Duration};
use iceberg::{NamespaceIdent, TableIdent};
use iceberg_datafusion::IcebergCatalogProvider;
use crate::ai::{self, AiRuntime, AiStore};
use crate::{CostRecord, QueryResult, Definition, definitions::resolve_metrics};
use opensnow_engine::{EngineService, ResourceGroup, TenantCostSummary};
use opensnow_storage::StorageCatalog;
use sha2::{Digest, Sha256};
use sqlparser::ast::{Ident, ObjectName, ObjectNamePart, Query, TableFactor, VisitMut, VisitorMut};
use sqlparser::{dialect::GenericDialect, parser::Parser};
use tokio::sync::Mutex;
use crate::{credentials, TableColumn, WarehouseSizing};
use crate::{attach_store::AttachStore, attaches::{Action, Registry}};
use crate::store::{self, ControlStore, NewTenant, NewToken, NewUser};
use crate::types::{ControlError, IssuedToken, Principal, ProvisionedTenant, Result, Role, TenantRecord, TenantStatus, TokenScope, WorksheetRecord};

const DEFAULT_TOKEN_TTL_SECONDS: i64 = 24 * 60 * 60;

pub fn namespace_for_tenant(tenant_id: &str) -> String {
    // Hash the full tenant id, not a prefix of it. Tenant ids are UUIDv7,
    // whose first 16 hex characters are the millisecond timestamp, the
    // version nibble, and only 12 varying bits, so a prefix derivation
    // collides for tenants provisioned in the same millisecond (issue #37).
    // The digest covers the id's random tail as well. Existing tenants keep
    // the namespace stored in their row; only new provisions use this.
    let digest = Sha256::digest(tenant_id.as_bytes());
    format!("t{}", &hex::encode(digest)[..16])
}

pub(crate) fn valid_ident(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63
        && s.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false)
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access { Read, Write }

/// Qualifies native references to the tenant namespace and rejects any
/// reference outside it. Fail closed: quoted identifiers, comments, and
/// multi-statement input are rejected before parsing, and any table
/// reference shape the AST rewrite cannot bind is rejected by it.
pub fn guard_sql(namespace: &str, sql: &str) -> Result<(String, Access)> {
    guard_sql_with_attaches(namespace, sql, &[]).map(|(sql, access, _)| (sql, access))
}

/// Also return referenced shares so failure handling only touches those catalogs.
pub fn guard_sql_with_attaches(namespace: &str, sql: &str, attaches: &[String]) -> Result<(String, Access, Vec<String>)> {
    let (mut stmt, access) = parse_statement(sql)?;
    let shared = qualify_statement(namespace, &mut stmt, attaches)?;
    Ok((stmt.to_string(), access, shared))
}

/// Tool routing may inspect statement kind before metric resolution. It
/// grants no access. Execution always guards the expanded SQL.
pub fn classify_sql(sql: &str) -> Result<Access> {
    Ok(parse_statement(sql)?.1)
}

pub(crate) fn parse_statement(sql: &str) -> Result<(sqlparser::ast::Statement, Access)> {
    if sql.contains("--") || sql.contains("/*") { return Err(ControlError::AccessDenied("comments are not accepted".into())); }
    // Quoted identifiers are never inspected by the rewrite below and
    // the guard itself never emits them, so any double quote fails
    // closed (issue #23). This also rejects double quotes inside string
    // literals; the raw text cannot tell the two apart.
    if sql.contains('"') { return Err(ControlError::AccessDenied("quoted identifiers are not accepted".into())); }
    let dialect = GenericDialect {};
    let mut statements = Parser::parse_sql(&dialect, sql).map_err(|e| ControlError::InvalidInput(e.to_string()))?;
    if statements.len() != 1 { return Err(ControlError::AccessDenied("exactly one statement is required".into())); }
    let stmt = statements.pop().unwrap();
    let access = match &stmt {
        sqlparser::ast::Statement::Query(_) => Access::Read,
        sqlparser::ast::Statement::Insert(_) | sqlparser::ast::Statement::CreateTable(_)
        | sqlparser::ast::Statement::Drop { .. } | sqlparser::ast::Statement::Delete(_)
        | sqlparser::ast::Statement::Update { .. } | sqlparser::ast::Statement::Merge { .. } => Access::Write,
        _ => return Err(ControlError::AccessDenied("statement type is not allowed".into())),
    };
    Ok((stmt, access))
}

/// Classifies guarded SQL using the same parser as the guard and writer.
/// Only these mutations use the copy-on-write storage route.
pub fn uses_storage_writer(sql: &str) -> Result<bool> {
    let statements = Parser::parse_sql(&GenericDialect {}, sql)
        .map_err(|e| ControlError::InvalidInput(e.to_string()))?;
    Ok(matches!(statements.as_slice(), [sqlparser::ast::Statement::Merge { .. }
        | sqlparser::ast::Statement::Update { .. } | sqlparser::ast::Statement::Delete(_)]))
}

/// Rewrites the parsed statement so every table reference names a table
/// in the tenant namespace, then renders it back to SQL. The rewrite
/// walks the AST, so every element of a comma separated FROM list is
/// visited, not just the name after a keyword (issue #22). Table
/// references inside subqueries, set operation branches, and the source
/// of INSERT INTO ... SELECT are visited the same way.
fn qualify_statement(namespace: &str, stmt: &mut sqlparser::ast::Statement, attaches: &[String]) -> Result<Vec<String>> {
    let mut qualifier = TableQualifier { namespace, attaches, shared: Vec::new(), cte_scopes: Vec::new(), qualified: 0, error: None };
    let flow = stmt.visit(&mut qualifier);
    if let Some(error) = qualifier.error { return Err(error); }
    if matches!(flow, ControlFlow::Break(())) {
        return Err(ControlError::AccessDenied("statement could not be qualified".into()));
    }
    if qualifier.qualified == 0 && !matches!(stmt, sqlparser::ast::Statement::Query(_)) {
        return Err(ControlError::AccessDenied("no table reference found".into()));
    }
    Ok(qualifier.shared)
}

#[derive(Default)]
struct CteScope {
    names: Vec<String>,
    visible: usize,
}

/// AST visitor that qualifies each relation it reaches. CTE names in
/// scope are left alone: a CTE reference names the query's own derived
/// result, not a stored table, so qualifying it would point it at a
/// table that does not exist. Every other relation must resolve to the
/// tenant namespace through qualify_name or the visit stops with the
/// error recorded in `error`.
struct TableQualifier<'a> {
    namespace: &'a str,
    attaches: &'a [String],
    cte_scopes: Vec<CteScope>,
    qualified: usize,
    shared: Vec<String>,
    error: Option<ControlError>,
}

impl TableQualifier<'_> {
    fn fail(&mut self, message: String) -> ControlFlow<()> {
        self.error = Some(ControlError::AccessDenied(message));
        ControlFlow::Break(())
    }

    fn is_cte(&self, name: &str) -> bool {
        let lowered = name.to_ascii_lowercase();
        self.cte_scopes.iter().any(|scope| scope.names[..scope.visible].contains(&lowered))
    }
}

impl VisitorMut for TableQualifier<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        use sqlparser::ast::SetExpr;
        match query.body.as_ref() {
            SetExpr::Select(select) if select.into.is_some() => return self.fail("SELECT INTO is not allowed".into()),
            SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_) | SetExpr::Merge(_) =>
                return self.fail("nested writes are not allowed".into()),
            _ => {}
        }
        // sqlparser visits the WITH definitions as the first direct child
        // queries, in order. RECURSIVE makes the current name visible too.
        let scope = match &query.with {
            Some(with) => CteScope {
                names: with.cte_tables.iter().map(|cte| cte.alias.name.value.to_ascii_lowercase()).collect(),
                visible: usize::from(with.recursive && !with.cte_tables.is_empty()),
            },
            None => CteScope::default(),
        };
        self.cte_scopes.push(scope);
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _query: &mut Query) -> ControlFlow<()> {
        self.cte_scopes.pop();
        // Advance only the immediate parent. Once all names are visible,
        // subqueries in the main body have no effect.
        if let Some(parent) = self.cte_scopes.last_mut() {
            if parent.visible < parent.names.len() {
                parent.visible += 1;
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<()> {
        match factor {
            TableFactor::Table { args, .. } => {
                if args.is_some() {
                    return self.fail("table functions are not accepted".into());
                }
                ControlFlow::Continue(())
            }
            TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => ControlFlow::Continue(()),
            _ => self.fail("table reference shape is not accepted".into()),
        }
    }

    fn pre_visit_relation(&mut self, relation: &mut ObjectName) -> ControlFlow<()> {
        let mut parts: Vec<String> = Vec::with_capacity(relation.0.len());
        for part in &relation.0 {
            match part {
                ObjectNamePart::Identifier(ident) if ident.quote_style.is_none() => parts.push(ident.value.clone()),
                _ => return self.fail("table reference shape is not accepted".into()),
            }
        }
        if parts.len() == 1 && self.is_cte(&parts[0]) { return ControlFlow::Continue(()); }
        if let [catalog, ns, table] = parts.as_slice() {
            if self.attaches.iter().any(|a| a.eq_ignore_ascii_case(catalog)) {
                // DML and DDL targets live outside a query. INSERT's source
                // has its own Query, so it can read a share.
                if self.cte_scopes.is_empty() {
                    return self.fail("shared tables are read-only".into());
                }
                if !valid_ident(ns) || !valid_ident(table) {
                    return self.fail("bad shared table name".into());
                }
                self.shared.push(catalog.to_ascii_lowercase());
                self.qualified += 1;
                return ControlFlow::Continue(());
            }
        }
        let joined = parts.join(".");
        match qualify_name(self.namespace, &joined) {
            Ok(qualified) => {
                *relation = ObjectName(qualified.split('.').map(|part| ObjectNamePart::Identifier(Ident::new(part))).collect());
                self.qualified += 1;
                ControlFlow::Continue(())
            }
            Err(error) => {
                self.error = Some(error);
                ControlFlow::Break(())
            }
        }
    }
}

fn qualify_name(namespace: &str, name: &str) -> Result<String> {
    let parts: Vec<&str> = name.split('.').collect();
    let table = match parts.as_slice() {
        [t] => *t,
        [ns, t] if *ns == namespace => *t,
        [cat, ns, t] if *cat == "ice" && *ns == namespace => *t,
        _ => return Err(ControlError::AccessDenied(format!("table {name} is outside the tenant namespace"))),
    };
    if !valid_ident(table) { return Err(ControlError::AccessDenied(format!("bad table name {table}"))); }
    Ok(format!("ice.{namespace}.{table}"))
}

#[derive(Default)]
struct HostedEngine {
    service: EngineService,
    shares: HashMap<String, Registry>,
    ai: HashMap<String, Arc<AiRuntime>>,
    // Keep provenance with the exact receipt until the idempotent insert
    // succeeds, including across transient database failures.
    pending: HashMap<String, VecDeque<CostRecord>>,
}

pub struct ControlPlane {
    store: ControlStore,
    engine: Mutex<HostedEngine>,
    storage: Arc<StorageCatalog>,
}

impl ControlPlane {
    pub fn new(store: ControlStore, storage: Arc<StorageCatalog>) -> Self {
        Self { store, engine: Mutex::new(HostedEngine::default()), storage }
    }

    pub fn store(&self) -> &ControlStore { &self.store }
    pub async fn is_registered(&self, tenant_id: &str) -> bool { self.engine.lock().await.service.is_registered(tenant_id) }

    pub async fn resource_group(&self, tenant_id: &str) -> Result<ResourceGroup> {
        Ok(self.engine.lock().await.service.resource_group(tenant_id)?.clone())
    }

    async fn register_engine_tenant(&self, tenant: &TenantRecord) -> Result<()> {
        let mut state = self.engine.lock().await;
        self.ensure_registered(tenant, &mut state).await
    }

    async fn ensure_registered(&self, tenant: &TenantRecord, state: &mut HostedEngine) -> Result<()> {
        self.sync_cost_records(&tenant.id, state).await?;
        let engine = &mut state.service;
        if engine.is_registered(&tenant.id) { return Ok(()); }
        // A request may have authenticated before a resize took the lock.
        let tenant = self.store.get_tenant_by_id(&tenant.id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status != TenantStatus::Active { return Err(ControlError::AuthFailed); }
        let runtime = state.ai.entry(tenant.id.clone()).or_default();
        self.ai_store(&tenant.id).restore(runtime).await?;
        let last_seq = self.store.max_cost_seq(&tenant.id).await?;
        let group = WarehouseSizing::resource_group(tenant.sizing, tenant.cost_cap_units);
        let provider = IcebergCatalogProvider::try_new(self.storage.catalog.clone()).await
            .map_err(|e| ControlError::Storage(e.into()))?;
        engine.register_tenant_with_cost_sequence(tenant.id.clone(), group, last_seq)?;
        // Keep every fallible step after registration inside the rollback boundary.
        let registry = async {
            let context = engine.context(&tenant.id)?;
            context.register_catalog("ice", Arc::new(provider));
            runtime.register(context);
            Registry::restore(self.attach_store(&tenant.id), context).await
        }.await;
        match registry {
            Ok(registry) => { state.shares.insert(tenant.id.clone(), registry); Ok(()) },
            Err(e) => {
                let _ = engine.unregister_tenant(&tenant.id);
                state.shares.remove(&tenant.id);
                Err(e)
            }
        }
    }

    fn ai_store(&self, id: &str) -> AiStore {
        AiStore::Hosted(self.store.pool().clone(), id.into())
    }

    pub async fn ai_provider(&self, token: &str, action: ai::Action<'_>) -> Result<serde_json::Value> {
        let p = self.authenticate_token(token).await?;
        let tenant = self.active_tenant(&p).await?;
        if action.requires_admin() && (p.role != Role::Admin || !p.has_scope(TokenScope::Write)) {
            return Err(ControlError::AccessDenied("AI provider management requires an admin with write scope".into()));
        }
        let mut state = self.engine.lock().await;
        self.sync_cost_records(&tenant.id, &mut state).await?;
        let runtime = state.ai.entry(tenant.id.clone()).or_default();
        self.ai_store(&tenant.id).manage(action, &p.user_id, runtime).await
    }

    fn attach_store(&self, id: &str) -> AttachStore {
        AttachStore::Hosted(self.store.pool().clone(), id.into())
    }

    pub async fn attach_names(&self, principal: &Principal) -> Result<Vec<String>> {
        let principal = self.revalidate_principal(principal).await?;
        self.attach_store(&principal.tenant_id).names().await
    }

    pub async fn catalogs(&self, token: &str, action: Action) -> Result<serde_json::Value> {
        let p = self.authenticate_token(token).await?;
        let tenant = self.active_tenant(&p).await?;
        if matches!(action, Action::List) {
            return Ok(serde_json::json!({"attaches": self.attach_store(&p.tenant_id).list().await?}));
        }
        if !p.has_scope(TokenScope::Write) {
            return Err(ControlError::AccessDenied("write scope required".into()));
        }
        let mut state = self.engine.lock().await;
        self.ensure_registered(&tenant, &mut state).await?;
        let HostedEngine { shares, service, .. } = &mut *state;
        shares.get_mut(&tenant.id).ok_or(ControlError::NotFound)?
            .apply(service.context(&tenant.id)?, &p.namespace, &p.user_id, action).await
    }

    async fn unregister_engine_tenant(&self, tenant_id: &str) {
        let mut state = self.engine.lock().await;
        let engine = &mut state.service;
        if engine.is_registered(tenant_id) { let _ = engine.unregister_tenant(tenant_id); }
        state.shares.remove(tenant_id);
        state.ai.remove(tenant_id);
    }

    /// One call provisions a tenant, its first admin user, and a first
    /// scoped token. Records are inserted in one transaction. The storage
    /// namespace and engine registration follow; on failure the tenant is
    /// marked deleted so nothing half-provisioned can authenticate.
    pub async fn provision_tenant(
        &self, name: &str, admin_login: &str, admin_password: &str,
        cost_cap_units: Option<u64>, token_ttl_seconds: Option<i64>, sizing: Option<WarehouseSizing>,
    ) -> Result<ProvisionedTenant> {
        if name.trim().is_empty() || admin_login.trim().is_empty() || admin_password.is_empty() {
            return Err(ControlError::InvalidInput("name, login, and password are required".into()));
        }
        let plaintext = credentials::generate_token();
        // A namespace collision retries on a fresh tenant id; it is not a
        // duplicate tenant name and must never be reported as one (#37).
        const MAX_PROVISION_ATTEMPTS: usize = 3;
        let mut attempt = 0;
        let (tenant_id, user_id, token_id, namespace) = loop {
            attempt += 1;
            let tenant_id = uuid::Uuid::now_v7().to_string();
            let user_id = uuid::Uuid::now_v7().to_string();
            let token_id = uuid::Uuid::now_v7().to_string();
            let namespace = namespace_for_tenant(&tenant_id);
            let mut tx = self.store.pool().begin().await?;
            let tres = async {
                store::insert_tenant(&mut tx, &NewTenant {
                    id: tenant_id.clone(), name: name.to_string(), cost_cap_units, sizing, namespace: namespace.clone(),
                }).await?;
                store::insert_user(&mut tx, &NewUser {
                    id: user_id.clone(), tenant_id: tenant_id.clone(), login: admin_login.to_string(),
                    credential_hash: credentials::hash_password(admin_password), role: Role::Admin,
                }).await?;
                store::insert_token(&mut tx, &NewToken {
                    id: token_id.clone(), tenant_id: tenant_id.clone(), user_id: user_id.clone(),
                    token_hash: credentials::hash_token(&plaintext),
                    scopes: vec![TokenScope::Write],
                    ttl_seconds: token_ttl_seconds.unwrap_or(DEFAULT_TOKEN_TTL_SECONDS),
                }).await
            }.await;
            if let Err(e) = tres {
                let _ = tx.rollback().await;
                if let ControlError::Database(d) = &e {
                    if let Some(constraint) = crate::types::unique_violation_constraint(d) {
                        // No constraint name to go on: settle it with a
                        // name lookup before deciding. A tenant with this
                        // name means the name clashed; no such tenant
                        // means the clash was the namespace. Never guess
                        // DuplicateTenant (#37).
                        let name_taken = if constraint.is_none() {
                            match self.store.get_tenant_by_name(name).await {
                                Ok(found) => found.is_some(),
                                Err(_) => return Err(e),
                            }
                        } else { false };
                        match decide_provision_violation(constraint.as_deref(), name_taken, attempt, MAX_PROVISION_ATTEMPTS) {
                            ProvisionViolation::RetryNamespace => continue,
                            ProvisionViolation::Fail(error) => return Err(error),
                            ProvisionViolation::Propagate => return Err(e),
                        }
                    }
                }
                return Err(e);
            }
            tx.commit().await?;
            break (tenant_id, user_id, token_id, namespace);
        };
        let tenant = self.store.get_tenant_by_id(&tenant_id).await?
            .ok_or_else(|| ControlError::InvalidState("tenant missing after provision".into()))?;
        let admin_user = self.store.get_user_by_id(&tenant_id, &user_id).await?
            .ok_or_else(|| ControlError::InvalidState("admin missing after provision".into()))?;
        let token_record = self.store.get_token_record(&tenant_id, &token_id).await?
            .ok_or_else(|| ControlError::InvalidState("token missing after provision".into()))?;
        let ready = async {
            self.storage.create_namespace(&NamespaceIdent::new(namespace.clone()))
                .await.map_err(|e| ControlError::Storage(e))?;
            self.register_engine_tenant(&tenant).await
        }.await;
        if let Err(e) = ready {
            let _ = self.store.update_tenant_status(&tenant_id, TenantStatus::Deleted).await;
            self.unregister_engine_tenant(&tenant_id).await;
            return Err(e);
        }
        Ok(ProvisionedTenant { tenant, admin_user, token: plaintext, token_record })
    }

    pub async fn create_user(&self, tenant_id: &str, login: &str, password: &str, role: Role) -> Result<crate::types::UserRecord> {
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status != TenantStatus::Active { return Err(ControlError::InvalidState("tenant is not active".into())); }
        if login.trim().is_empty() || password.is_empty() { return Err(ControlError::InvalidInput("login and password are required".into())); }
        let user_id = uuid::Uuid::now_v7().to_string();
        let mut tx = self.store.pool().begin().await?;
        let res = store::insert_user(&mut tx, &NewUser {
            id: user_id.clone(), tenant_id: tenant_id.to_string(), login: login.to_string(),
            credential_hash: credentials::hash_password(password), role,
        }).await;
        if let Err(e) = res {
            let _ = tx.rollback().await;
            if matches!(&e, ControlError::Database(d) if crate::types::is_unique_violation(d)) {
                return Err(ControlError::DuplicateUser);
            }
            return Err(e);
        }
        tx.commit().await?;
        self.store.get_user_by_id(tenant_id, &user_id).await?.ok_or(ControlError::NotFound)
    }

    pub async fn issue_token(&self, tenant_id: &str, user_id: &str, scopes: Vec<TokenScope>, ttl_seconds: Option<i64>) -> Result<IssuedToken> {
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status != TenantStatus::Active { return Err(ControlError::InvalidState("tenant is not active".into())); }
        if self.store.get_user_by_id(tenant_id, user_id).await?.is_none() { return Err(ControlError::NotFound); }
        let scopes = if scopes.is_empty() { vec![TokenScope::Read] } else { scopes };
        let token_id = uuid::Uuid::now_v7().to_string();
        let plaintext = credentials::generate_token();
        let mut tx = self.store.pool().begin().await?;
        store::insert_token(&mut tx, &NewToken {
            id: token_id.clone(), tenant_id: tenant_id.to_string(), user_id: user_id.to_string(),
            token_hash: credentials::hash_token(&plaintext), scopes,
            ttl_seconds: ttl_seconds.unwrap_or(DEFAULT_TOKEN_TTL_SECONDS),
        }).await?;
        tx.commit().await?;
        let record = self.store.get_token_record(tenant_id, &token_id).await?.ok_or(ControlError::NotFound)?;
        Ok(IssuedToken { record, token: plaintext })
    }

    pub async fn revoke_token(&self, tenant_id: &str, token_id: &str) -> Result<()> {
        self.store.revoke_token(tenant_id, token_id).await
    }

    /// The shared auth check. Token, expiry, revocation, tenant status, and
    /// user status are checked on every call. Every failure is AuthFailed.
    pub async fn authenticate_token(&self, plaintext: &str) -> Result<Principal> {
        if plaintext.is_empty() { return Err(ControlError::AuthFailed); }
        let hash = credentials::hash_token(plaintext);
        let row = sqlx::query(
            "SELECT t.id AS token_id, t.tenant_id, t.user_id, t.scopes, tn.name AS tenant_name, tn.namespace, tn.status AS tenant_status, u.login, u.role, u.status AS user_status \
             FROM tokens t JOIN tenants tn ON tn.id = t.tenant_id JOIN users u ON u.id = t.user_id AND u.tenant_id = t.tenant_id \
             WHERE t.token_hash = $1 AND t.revoked = false AND t.expires_at > now()",
        ).bind(&hash).fetch_optional(self.store.pool()).await.map_err(|_| ControlError::AuthFailed)?;
        let row = row.ok_or(ControlError::AuthFailed)?;
        use sqlx::Row;
        let tenant_status: String = row.try_get("tenant_status").map_err(|_| ControlError::AuthFailed)?;
        let user_status: String = row.try_get("user_status").map_err(|_| ControlError::AuthFailed)?;
        if tenant_status != "active" || user_status != "active" { return Err(ControlError::AuthFailed); }
        let scopes_raw: String = row.try_get("scopes").map_err(|_| ControlError::AuthFailed)?;
        let scopes = crate::types::scopes_from_string(&scopes_raw).ok_or(ControlError::AuthFailed)?;
        let role_raw: String = row.try_get("role").map_err(|_| ControlError::AuthFailed)?;
        Ok(Principal {
            tenant_id: row.try_get("tenant_id").map_err(|_| ControlError::AuthFailed)?,
            tenant_name: row.try_get("tenant_name").map_err(|_| ControlError::AuthFailed)?,
            namespace: row.try_get("namespace").map_err(|_| ControlError::AuthFailed)?,
            user_id: row.try_get("user_id").map_err(|_| ControlError::AuthFailed)?,
            login: row.try_get("login").map_err(|_| ControlError::AuthFailed)?,
            role: Role::parse(&role_raw).ok_or(ControlError::AuthFailed)?,
            scopes,
            token_id: Some(row.try_get("token_id").map_err(|_| ControlError::AuthFailed)?),
        })
    }

    /// Re-checks a principal that was authenticated earlier, for callers that
    /// hold one across many statements (an open pgwire session is the main
    /// one). A token principal fails once its token is revoked or expired,
    /// and the returned principal carries the token's current scopes. A
    /// password principal has no token to revoke; it fails once its tenant
    /// or user is no longer active. Every failure is AuthFailed.
    pub async fn revalidate_principal(&self, principal: &Principal) -> Result<Principal> {
        let Some(token_id) = &principal.token_id else {
            self.active_tenant(principal).await?;
            let found = self.store.get_user_with_hash(&principal.tenant_id, &principal.login).await
                .map_err(|_| ControlError::AuthFailed)?;
            let (user, _) = found.ok_or(ControlError::AuthFailed)?;
            if user.id != principal.user_id || user.status != "active" { return Err(ControlError::AuthFailed); }
            return Ok(principal.clone());
        };
        let row = sqlx::query(
            "SELECT t.tenant_id, t.user_id, t.scopes, tn.name AS tenant_name, tn.namespace, tn.status AS tenant_status, u.login, u.role, u.status AS user_status \
             FROM tokens t JOIN tenants tn ON tn.id = t.tenant_id JOIN users u ON u.id = t.user_id AND u.tenant_id = t.tenant_id \
             WHERE t.id = $1 AND t.revoked = false AND t.expires_at > now()",
        ).bind(token_id).fetch_optional(self.store.pool()).await.map_err(|_| ControlError::AuthFailed)?;
        let row = row.ok_or(ControlError::AuthFailed)?;
        use sqlx::Row;
        let tenant_status: String = row.try_get("tenant_status").map_err(|_| ControlError::AuthFailed)?;
        let user_status: String = row.try_get("user_status").map_err(|_| ControlError::AuthFailed)?;
        if tenant_status != "active" || user_status != "active" { return Err(ControlError::AuthFailed); }
        let scopes_raw: String = row.try_get("scopes").map_err(|_| ControlError::AuthFailed)?;
        let scopes = crate::types::scopes_from_string(&scopes_raw).ok_or(ControlError::AuthFailed)?;
        let role_raw: String = row.try_get("role").map_err(|_| ControlError::AuthFailed)?;
        let fresh = Principal {
            tenant_id: row.try_get("tenant_id").map_err(|_| ControlError::AuthFailed)?,
            tenant_name: row.try_get("tenant_name").map_err(|_| ControlError::AuthFailed)?,
            namespace: row.try_get("namespace").map_err(|_| ControlError::AuthFailed)?,
            user_id: row.try_get("user_id").map_err(|_| ControlError::AuthFailed)?,
            login: row.try_get("login").map_err(|_| ControlError::AuthFailed)?,
            role: Role::parse(&role_raw).ok_or(ControlError::AuthFailed)?,
            scopes,
            token_id: Some(token_id.clone()),
        };
        if fresh.tenant_id != principal.tenant_id || fresh.user_id != principal.user_id {
            return Err(ControlError::AuthFailed);
        }
        Ok(fresh)
    }

    /// Password auth scoped to one tenant by tenant name. A missing login
    /// still pays one verification against a dummy hash.
    pub async fn authenticate_password(&self, tenant_name: &str, login: &str, password: &str) -> Result<Principal> {
        let tenant = self.store.get_tenant_by_name(tenant_name).await.map_err(|_| ControlError::AuthFailed)?
            .ok_or(ControlError::AuthFailed)?;
        if tenant.status != TenantStatus::Active { return Err(ControlError::AuthFailed); }
        let found = self.store.get_user_with_hash(&tenant.id, login).await.map_err(|_| ControlError::AuthFailed)?;
        let (user, stored) = match found {
            Some((u, h)) if u.status == "active" => (u, h),
            Some((u, _)) => { let _ = credentials::verify_password(password, &credentials::dummy_password_hash()); let _ = u; return Err(ControlError::AuthFailed); }
            None => { let _ = credentials::verify_password(password, &credentials::dummy_password_hash()); return Err(ControlError::AuthFailed); }
        };
        if !credentials::verify_password(password, &stored) { return Err(ControlError::AuthFailed); }
        Ok(Principal {
            tenant_id: tenant.id.clone(), tenant_name: tenant.name.clone(), namespace: tenant.namespace.clone(),
            user_id: user.id.clone(), login: user.login.clone(), role: user.role,
            scopes: vec![TokenScope::Read],
            token_id: None,
        })
    }

    /// Password sign-in for the UI (issue #11). Password auth returns a
    /// read-scope principal; sign-in issues that user a read-scope token
    /// with the default expiry, so the browser holds the same revocable,
    /// expiring credential as any API caller and nothing more. Every
    /// failure is AuthFailed, so sign-in failures stay opaque.
    pub async fn sign_in(&self, tenant_name: &str, login: &str, password: &str) -> Result<IssuedToken> {
        let principal = self.authenticate_password(tenant_name, login, password).await?;
        self.issue_token(&principal.tenant_id, &principal.user_id, vec![TokenScope::Read], None).await
    }

    /// The caller's own saved worksheets (issue #11, Q2). Any valid token
    /// scope may read and save worksheets; execution scope is separate.
    pub async fn list_worksheets(&self, plaintext_token: &str) -> Result<Vec<WorksheetRecord>> {
        let principal = self.authenticate_token(plaintext_token).await?;
        self.store.list_worksheets(&principal.tenant_id, &principal.user_id).await
    }

    /// Creates a worksheet when `id` is None, or updates one the caller
    /// owns. Updating another user's or tenant's worksheet is NotFound.
    pub async fn save_worksheet(
        &self, plaintext_token: &str, id: Option<&str>, name: &str, sql_text: &str,
    ) -> Result<WorksheetRecord> {
        self.save_worksheet_with_chart(plaintext_token, id, name, sql_text, None).await
    }

    pub async fn save_worksheet_with_chart(
        &self, plaintext_token: &str, id: Option<&str>, name: &str, sql_text: &str,
        chart: Option<Option<serde_json::Value>>,
    ) -> Result<WorksheetRecord> {
        let principal = self.authenticate_token(plaintext_token).await?;
        if let Some(Some(spec)) = &chart {
            crate::analytics::validate_chart(spec)?;
        }
        let name = name.trim();
        if name.is_empty() { return Err(ControlError::InvalidInput("worksheet name is required".into())); }
        match id {
            Some(id) => self.store.update_worksheet_data(
                &principal.tenant_id, &principal.user_id, id, name, sql_text, chart,
            ).await,
            None => {
                let record = WorksheetRecord {
                    id: uuid::Uuid::now_v7().to_string(),
                    tenant_id: principal.tenant_id.clone(), user_id: principal.user_id.clone(),
                    name: name.to_string(), sql_text: sql_text.to_string(), chart_spec: chart.flatten(),
                    created_at: String::new(), updated_at: String::new(),
                };
                self.store.insert_worksheet(&record).await?;
                self.store.get_worksheet(&principal.tenant_id, &principal.user_id, &record.id).await?
                    .ok_or_else(|| ControlError::InvalidState("worksheet missing after save".into()))
            }
        }
    }

    pub async fn delete_worksheet(&self, plaintext_token: &str, id: &str) -> Result<()> {
        let principal = self.authenticate_token(plaintext_token).await?;
        self.store.delete_worksheet(&principal.tenant_id, &principal.user_id, id).await
    }

    /// Auth, status, scope, namespace, and cost cap checks all happen before
    /// SQL execution. Write scope implies read.
    pub async fn execute_authenticated(&self, plaintext_token: &str, sql: &str) -> Result<QueryResult> {
        self.execute_authenticated_with_record(plaintext_token, sql, &mut None).await
    }

    pub async fn execute_authenticated_with_record(
        &self, plaintext_token: &str, sql: &str, receipt: &mut Option<CostRecord>,
    ) -> Result<QueryResult> {
        *receipt = None;
        let principal = self.authenticate_token(plaintext_token).await?;
        self.execute_for_principal(&principal, sql, receipt).await
    }

    async fn active_tenant(&self, principal: &Principal) -> Result<TenantRecord> {
        let tenant = self.store.get_tenant_by_id(&principal.tenant_id).await.map_err(|_| ControlError::AuthFailed)?
            .ok_or(ControlError::AuthFailed)?;
        if tenant.status != TenantStatus::Active || tenant.namespace != principal.namespace { return Err(ControlError::AuthFailed); }
        Ok(tenant)
    }

    pub async fn execute_for_principal(
        &self, principal: &Principal, sql: &str, receipt: &mut Option<CostRecord>,
    ) -> Result<QueryResult> {
        *receipt = None;
        let fresh = self.revalidate_principal(principal).await?;
        let principal = &fresh;
        let tenant = self.active_tenant(principal).await?;
        let (expanded, definitions) = resolve_metrics(sql, self.store.definitions(&principal.tenant_id)).await?;
        // Serialize the guard and execution with detach. On a cold start, reject
        // invalid names and writes before registering any remote providers.
        let mut state = self.engine.lock().await;
        let ai = if ai::check_sql(&expanded)? {
            // Pending receipts count toward the monthly cap even after a
            // failed sync. Keep admission, execution and drain serialized.
            self.sync_cost_records(&tenant.id, &mut state).await?;
            let runtime = state.ai.entry(tenant.id.clone()).or_default();
            Some(self.ai_store(&tenant.id).admit(runtime).await?)
        } else { None };
        let names = self.attach_names(principal).await?;
        let (rewritten, access, shared) = guard_sql_with_attaches(&principal.namespace, &expanded, &names)?;
        let allowed = match access {
            Access::Read => principal.has_scope(TokenScope::Read) || principal.has_scope(TokenScope::Write),
            Access::Write => principal.has_scope(TokenScope::Write),
        };
        if !allowed { return Err(ControlError::AccessDenied("token scope does not allow this statement".into())); }
        self.ensure_registered(&tenant, &mut state).await?;
        let engine = &state.service;
        let mut charge = None;
        let result = if uses_storage_writer(&rewritten)? {
            let mut affected = 0;
            let result = engine.execute_mutation_with_record(&principal.tenant_id, &rewritten, async {
                self.storage.refresh().await?;
                let provider = IcebergCatalogProvider::try_new(self.storage.catalog.clone()).await?;
                affected = self.storage.execute_counted_mutation(&rewritten).await?;
                engine.context(&principal.tenant_id)?.register_catalog("ice", Arc::new(provider));
                Ok(())
            }, &mut charge).await;
            result.map(|mut result| {
                result.rows_affected = Some(affected);
                result
            })
        } else {
            engine.execute_with_record(&principal.tenant_id, &rewritten, &mut charge).await
        };
        if !shared.is_empty() && charge.is_none() && matches!(result, Err(opensnow_engine::EngineError::CostCapExceeded)) {
            charge = Some(engine.record_cap_refusal(&principal.tenant_id, &rewritten)?);
        }
        let usage = ai.and_then(ai::Statement::finish);
        if let Some(record) = charge {
            let cost = CostRecord {
                record,
                ai_usage: usage.as_ref().map(|r| r.usage.clone()),
                metric_refs: definitions.iter().map(Definition::reference).collect(),
            };
            state.pending.entry(principal.tenant_id.clone()).or_default().push_back(cost.clone());
            *receipt = Some(cost);
        }
        // Flush on both paths. The original engine error wins on failure.
        let synced = self.sync_cost_records(&principal.tenant_id, &mut state).await;
        let status = match (&usage, receipt.as_ref()) {
            (Some(ai), Some(cost)) => self.ai_store(&tenant.id).record_outcome(ai, cost.started_at_unix_ms).await,
            _ => Ok(()),
        };
        if !shared.is_empty() && matches!(result, Err(ref e) if !matches!(e, opensnow_engine::EngineError::CostCapExceeded)) {
            state.shares.get(&tenant.id).ok_or(ControlError::NotFound)?.check_access(&shared).await?;
        }
        let result = result?;
        synced?;
        status?;
        Ok(QueryResult::new(result, definitions, usage.map(|r| r.usage)))
    }

    async fn sync_cost_records(&self, tenant_id: &str, state: &mut HostedEngine) -> Result<()> {
        if let Some(queue) = state.pending.get_mut(tenant_id) {
            while let Some(record) = queue.front() {
                self.store.insert_cost_record(tenant_id, record).await?;
                queue.pop_front();
            }
            state.pending.remove(tenant_id);
        }
        Ok(())
    }

    /// The caller's own tenant cost records, read from Postgres so they
    /// survive an engine restart. Any valid token scope may read them.
    pub async fn cost_records(&self, plaintext_token: &str) -> Result<Vec<CostRecord>> {
        let principal = self.authenticate_token(plaintext_token).await?;
        self.cost_records_for(&principal).await
    }

    async fn cost_records_for(&self, principal: &Principal) -> Result<Vec<CostRecord>> {
        {
            let mut state = self.engine.lock().await;
            self.sync_cost_records(&principal.tenant_id, &mut state).await?;
        }
        self.store.list_cost_records(&principal.tenant_id).await
    }

    /// The caller's own tenant cost totals, from the stored records.
    pub async fn cost_summary(&self, plaintext_token: &str) -> Result<TenantCostSummary> {
        let principal = self.authenticate_token(plaintext_token).await?;
        let _ = self.cost_records_for(&principal).await?;
        self.store.cost_summary(&principal.tenant_id).await
    }

    /// Table names visible to this principal. The catalog query is scoped
    /// to the principal's own namespace, so no other tenant's tables list.
    pub async fn list_tables(&self, plaintext_token: &str) -> Result<Vec<String>> {
        let principal = self.authenticate_token(plaintext_token).await?;
        self.list_tables_for_principal(&principal).await
    }

    pub async fn list_tables_for_principal(&self, principal: &Principal) -> Result<Vec<String>> {
        let fresh = self.revalidate_principal(principal).await?;
        let principal = &fresh;
        let tenant = self.active_tenant(principal).await?;
        self.register_engine_tenant(&tenant).await?;
        let mut names = self.native_tables_for_principal(principal).await?;
        let state = self.engine.lock().await;
        if let Some(registry) = state.shares.get(&tenant.id) { names.extend(registry.tables()); }
        names.sort();
        Ok(names)
    }

    pub async fn native_tables_for_principal(&self, principal: &Principal) -> Result<Vec<String>> {
        let fresh = self.revalidate_principal(principal).await?;
        let principal = &fresh;
        self.active_tenant(principal).await?;
        let namespace = NamespaceIdent::new(principal.namespace.clone());
        let idents = self.storage.catalog.list_tables(&namespace).await
            .map_err(|e| ControlError::Storage(e.into()))?;
        let mut names: Vec<String> = idents.iter().map(|t| t.name().to_string()).collect();
        names.sort();
        Ok(names)
    }

    /// Column names and types for one of the caller's tables, read from
    /// the catalog schema in the caller's own namespace.
    pub async fn describe_table(&self, plaintext_token: &str, table: &str) -> Result<Vec<crate::types::TableColumn>> {
        let principal = self.authenticate_token(plaintext_token).await?;
        self.describe_table_for_principal(&principal, table).await
    }

    pub async fn describe_table_for_principal(&self, principal: &Principal, table: &str) -> Result<Vec<crate::types::TableColumn>> {
        Ok(self.describe_table_fields(principal, table).await?.into_iter().map(|(column, _)| column).collect())
    }

    /// Catalog columns paired with their Iceberg required flag.
    pub async fn describe_table_fields(&self, principal: &Principal, table: &str) -> Result<Vec<(crate::types::TableColumn, bool)>> {
        let loaded = self.load_for_principal(principal, table).await?;
        Ok(Self::table_fields(&loaded))
    }

    pub async fn table_detail(&self, token: &str, table: &str) -> Result<(Vec<TableColumn>, Option<i64>)> {
        let p = self.authenticate_token(token).await?;
        let loaded = self.load_for_principal(&p, table).await?;
        Ok((Self::table_fields(&loaded).into_iter().map(|(c,_)| c).collect(), loaded.metadata().current_snapshot_id()))
    }

    async fn load_for_principal(&self, principal: &Principal, table: &str) -> Result<iceberg::table::Table> {
        let fresh = self.revalidate_principal(principal).await?;
        let principal = &fresh;
        let tenant = self.active_tenant(principal).await?;
        if table.contains('.') {
            self.register_engine_tenant(&tenant).await?;
            return self.engine.lock().await.shares.get(&tenant.id).ok_or(ControlError::NotFound)?.describe(table).await;
        }
        if !valid_ident(table) { return Err(ControlError::InvalidInput("bad table name".into())); }
        let ident = TableIdent::new(NamespaceIdent::new(principal.namespace.clone()), table.into());
        self.storage.catalog.load_table(&ident).await.map_err(|_| ControlError::NotFound)
    }

    fn table_fields(loaded: &iceberg::table::Table) -> Vec<(TableColumn, bool)> {
        let schema = loaded.metadata().current_schema();
        schema.as_struct().fields().iter().map(|f| (crate::types::TableColumn {
            name: f.name.clone(), data_type: Self::iceberg_type_name(&f.field_type),
        }, f.required)).collect()
    }

    pub async fn suspend_tenant(&self, tenant_id: &str) -> Result<TenantRecord> {
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status == TenantStatus::Deleted { return Err(ControlError::InvalidState("tenant is deleted".into())); }
        self.store.update_tenant_status(tenant_id, TenantStatus::Suspended).await?;
        self.unregister_engine_tenant(tenant_id).await;
        self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)
    }

    pub async fn unsuspend_tenant(&self, tenant_id: &str) -> Result<TenantRecord> {
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status != TenantStatus::Suspended { return Err(ControlError::InvalidState("tenant is not suspended".into())); }
        self.store.update_tenant_status(tenant_id, TenantStatus::Active).await?;
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        self.register_engine_tenant(&tenant).await?;
        Ok(tenant)
    }

    /// Marks the tenant deleted, revokes its tokens, and unregisters it
    /// from the engine. Control rows stay as a deleted tombstone. Storage
    /// tables and snapshots are not erased in this slice.
    pub async fn delete_tenant(&self, tenant_id: &str) -> Result<TenantRecord> {
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status == TenantStatus::Deleted { return Err(ControlError::InvalidState("tenant is already deleted".into())); }
        let mut tx = self.store.pool().begin().await?;
        sqlx::query("UPDATE tokens SET revoked = true, updated_at = now() WHERE tenant_id = $1")
            .bind(tenant_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE tenants SET status = 'deleted', updated_at = now() WHERE id = $1")
            .bind(tenant_id).execute(&mut *tx).await?;
        tx.commit().await?;
        self.unregister_engine_tenant(tenant_id).await;
        self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)
    }

    pub async fn update_sizing_authenticated(&self, token: &str, sizing: Option<WarehouseSizing>) -> Result<TenantRecord> {
        let p = self.authenticate_token(token).await?;
        if p.role != Role::Admin || !p.has_scope(TokenScope::Write) {
            return Err(ControlError::AccessDenied("resizing requires an admin with write scope".into()));
        }
        self.update_sizing(&p.tenant_id, sizing).await
    }

    pub async fn update_sizing(&self, tenant_id: &str, sizing: Option<WarehouseSizing>) -> Result<TenantRecord> {
        let group = WarehouseSizing::resource_group(sizing, None);
        group.validate().map_err(|_| ControlError::InvalidInput("invalid warehouse sizing".into()))?;
        let mut state = self.engine.lock().await;
        if !state.service.is_registered(tenant_id) {
            // Suspended and cold tenants pick up the new size at registration.
            return self.store.update_sizing(tenant_id, sizing).await;
        }
        let apply = state.service.prepare_resize(tenant_id, group.memory_bytes, group.max_concurrent)?;
        let tenant = self.store.update_sizing(tenant_id, sizing).await?;
        apply();
        if let Some(runtime) = state.ai.get(tenant_id) {
            runtime.register(state.service.context(tenant_id)?);
        }
        Ok(tenant)
    }

    pub async fn update_cost_cap(&self, tenant_id: &str, cap: Option<u64>) -> Result<TenantRecord> {
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status == TenantStatus::Deleted { return Err(ControlError::InvalidState("tenant is deleted".into())); }
        self.store.update_cost_cap(tenant_id, cap).await?;
        let tenant = self.store.get_tenant_by_id(tenant_id).await?.ok_or(ControlError::NotFound)?;
        if tenant.status == TenantStatus::Active {
            self.unregister_engine_tenant(tenant_id).await;
            self.register_engine_tenant(&tenant).await?;
        }
        Ok(tenant)
    }

    pub fn default_resource_group(cost_cap_units: Option<u64>) -> ResourceGroup {
        ResourceGroup { cost_cap_units, ..ResourceGroup::default() }
    }

    fn iceberg_type_name(t: &iceberg::spec::Type) -> String {
    use iceberg::spec::{PrimitiveType, Type};
    match t {
        Type::Primitive(p) => match p {
            PrimitiveType::Boolean => "BOOLEAN".into(),
            PrimitiveType::Int => "INT".into(),
            PrimitiveType::Long => "BIGINT".into(),
            PrimitiveType::Float => "FLOAT".into(),
            PrimitiveType::Double => "DOUBLE".into(),
            PrimitiveType::String => "VARCHAR".into(),
            PrimitiveType::Date => "DATE".into(),
            PrimitiveType::Timestamp => "TIMESTAMP".into(),
            PrimitiveType::Timestamptz => "TIMESTAMP WITH TIME ZONE".into(),
            PrimitiveType::Binary => "BINARY".into(),
            PrimitiveType::Uuid => "UUID".into(),
            other => format!("{other}"),
        },
        other => format!("{other}"),
    }
}

pub fn token_ttl_default() -> Duration { Duration::from_secs(DEFAULT_TOKEN_TTL_SECONDS as u64) }
}

/// What provisioning does with a unique violation from its insert
/// transaction (issue #37). The tenant name constraint is the expected
/// duplicate. The namespace constraint retries on a fresh tenant id and
/// reports its own error once attempts run out. Any other constraint
/// (a user or token clash inside a fresh tenant id cannot occur in
/// practice) propagates as the real database error rather than a false
/// duplicate-name claim. `name_taken` is consulted only when the error
/// carried no constraint name.
#[derive(Debug)]
pub(crate) enum ProvisionViolation {
    RetryNamespace,
    Fail(ControlError),
    Propagate,
}

pub(crate) fn decide_provision_violation(
    constraint: Option<&str>, name_taken: bool, attempt: usize, max_attempts: usize,
) -> ProvisionViolation {
    let retry_or_fail = |attempt: usize| {
        if attempt < max_attempts { ProvisionViolation::RetryNamespace }
        else { ProvisionViolation::Fail(ControlError::NamespaceCollision) }
    };
    match constraint {
        Some("tenants_namespace_key") => retry_or_fail(attempt),
        Some("tenants_name_key") => ProvisionViolation::Fail(ControlError::DuplicateTenant),
        Some(_) => ProvisionViolation::Propagate,
        None if name_taken => ProvisionViolation::Fail(ControlError::DuplicateTenant),
        None => retry_or_fail(attempt),
    }
}


#[cfg(test)]
mod namespace_tests {
    use super::namespace_for_tenant;
    use std::collections::HashSet;

    #[test]
    fn ids_differing_only_after_the_v7_prefix_get_different_namespaces() {
        // Both ids share the first 16 compact hex characters: the same
        // millisecond timestamp, the version nibble, and the same rand_a.
        // They differ only in the random tail. The old prefix derivation
        // mapped them to one namespace; the full-id hash must not (#37).
        let a = "01941f2a-0000-7000-8000-000000000001";
        let b = "01941f2a-0000-7000-bfff-ffffffffffff";
        assert_ne!(namespace_for_tenant(a), namespace_for_tenant(b));
    }

    #[test]
    fn same_millisecond_burst_gets_distinct_namespaces() {
        // UUIDv7-shaped ids from one millisecond, varying only in the
        // random tail, as a provisioning burst would generate.
        let mut seen = HashSet::new();
        for i in 0..10_000u64 {
            let id = format!("01941f2a-0000-7000-{:04x}-{:012x}", 0x8000u64 + (i >> 12), i & 0xfff_fff);
            assert!(seen.insert(namespace_for_tenant(&id)), "collision at {id}");
        }
        assert_eq!(seen.len(), 10_000);
    }

    #[test]
    fn namespace_shape_is_unchanged() {
        let ns = namespace_for_tenant("01941f2a-0000-7000-8000-000000000001");
        assert_eq!(ns.len(), 17);
        assert!(ns.starts_with('t'));
        assert!(ns[1..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn namespace_collision_error_is_not_a_duplicate_name() {
        let message = crate::types::ControlError::NamespaceCollision.to_string();
        assert!(!message.contains("name already exists"), "{message}");
    }

    #[test]
    fn provision_violation_decisions() {
        use super::{decide_provision_violation, ProvisionViolation};
        use crate::types::ControlError;
        // A namespace clash retries while attempts remain, then reports
        // its own error, never a duplicate name.
        assert!(matches!(decide_provision_violation(Some("tenants_namespace_key"), false, 1, 3),
            ProvisionViolation::RetryNamespace));
        assert!(matches!(decide_provision_violation(Some("tenants_namespace_key"), false, 3, 3),
            ProvisionViolation::Fail(ControlError::NamespaceCollision)));
        // A name clash is a duplicate on any attempt.
        assert!(matches!(decide_provision_violation(Some("tenants_name_key"), true, 1, 3),
            ProvisionViolation::Fail(ControlError::DuplicateTenant)));
        // No constraint name: the name lookup decides.
        assert!(matches!(decide_provision_violation(None, true, 1, 3),
            ProvisionViolation::Fail(ControlError::DuplicateTenant)));
        assert!(matches!(decide_provision_violation(None, false, 1, 3),
            ProvisionViolation::RetryNamespace));
        assert!(matches!(decide_provision_violation(None, false, 3, 3),
            ProvisionViolation::Fail(ControlError::NamespaceCollision)));
        // Any other constraint propagates as the real error.
        assert!(matches!(decide_provision_violation(Some("tokens_token_hash_key"), false, 1, 3),
            ProvisionViolation::Propagate));
    }
}

#[cfg(test)]
mod attach_tests {
    use super::*;

    #[test]
    fn guard_shared_sources_and_native_targets() {
        let names = vec!["shared".to_string()];
        let guard = |sql: &str| guard_sql_with_attaches("local", sql, &names);
        assert_eq!(guard("SELECT * FROM shared.db.events").unwrap().0, "SELECT * FROM shared.db.events");
        for sql in ["INSERT INTO shared.db.events VALUES (1)", "CREATE TABLE shared.db.events (id INT)",
            "SELECT id INTO shared.db.events FROM events", "UPDATE shared.db.events SET id=2", "DELETE FROM shared.db.events", "DROP TABLE shared.db.events",
            "SELECT * FROM other.db.events", "SELECT * FROM shared.events", "SELECT * FROM shared.db.sub.events"] {
            assert!(matches!(guard(sql), Err(ControlError::AccessDenied(_))), "{sql}");
        }
        for name in ["events", "local.events", "ice.local.events"] {
            assert_eq!(guard(&format!("SELECT * FROM {name}")).unwrap().0, "SELECT * FROM ice.local.events");
        }
        assert_eq!(guard("INSERT INTO events SELECT * FROM shared.db.events").unwrap().0,
            "INSERT INTO ice.local.events SELECT * FROM shared.db.events");
        for name in ["ice", "METRICS", "local", "not-valid"] {
            assert!(!crate::attaches::valid_name("local", name));
        }
    }
}
