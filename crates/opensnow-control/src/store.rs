//! Postgres control plane store. Every tenant-scoped read filters by
//! tenant id in the query itself. Schema setup is explicit and idempotent:
//! plain SQL, no migration framework.
use sqlx::{PgPool, Row};
use crate::{CostRecord, WarehouseSizing};
use opensnow_engine::{CostRecordKind, CostRecordStatus, TenantCostSummary};
use crate::types::{scopes_from_string, scopes_to_string, ControlError, Result, Role, TenantRecord, TenantStatus, TokenRecord, TokenScope, UserRecord, WorksheetRecord};

pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS tenants (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL,
    cost_cap_units BIGINT,
    namespace TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS memory_bytes BIGINT;
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS max_concurrent BIGINT;
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    login TEXT NOT NULL,
    credential_hash TEXT NOT NULL,
    role TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, login)
);
CREATE TABLE IF NOT EXISTS tokens (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    user_id TEXT NOT NULL REFERENCES users(id),
    token_hash TEXT NOT NULL UNIQUE,
    scopes TEXT NOT NULL,
    revoked BOOLEAN NOT NULL DEFAULT false,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS tokens_tenant_idx ON tokens (tenant_id);
CREATE INDEX IF NOT EXISTS users_tenant_idx ON users (tenant_id);
CREATE TABLE IF NOT EXISTS query_cost_records (
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    seq BIGINT NOT NULL,
    sql_text TEXT,
    service TEXT,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    rows_returned BIGINT NOT NULL,
    bytes_returned BIGINT NOT NULL,
    elapsed_ms DOUBLE PRECISION NOT NULL,
    vcpu_seconds DOUBLE PRECISION NOT NULL,
    cost_dollars DOUBLE PRECISION NOT NULL,
    started_at_unix_ms BIGINT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, seq)
);
CREATE INDEX IF NOT EXISTS query_cost_tenant_idx ON query_cost_records (tenant_id, seq);
ALTER TABLE query_cost_records ADD COLUMN IF NOT EXISTS metric_refs JSONB;
ALTER TABLE query_cost_records ADD COLUMN IF NOT EXISTS ai_usage JSONB;
CREATE TABLE IF NOT EXISTS ai_providers (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL UNIQUE REFERENCES tenants(id),
    name TEXT NOT NULL, base_url TEXT NOT NULL, model TEXT NOT NULL,
    credential TEXT NOT NULL, monthly_token_cap BIGINT CHECK (monthly_token_cap > 0),
    enabled BOOLEAN NOT NULL DEFAULT false,
    last_error TEXT, last_error_at TIMESTAMPTZ,
    created_by TEXT NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS catalog_attaches (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL, catalog_url TEXT NOT NULL, warehouse TEXT NOT NULL,
    auth_mode TEXT NOT NULL, secret TEXT NOT NULL, scope TEXT NOT NULL,
    expires_at TEXT, status TEXT NOT NULL DEFAULT 'active', last_error TEXT,
    last_refresh_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    created_by TEXT NOT NULL REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (tenant_id, name)
);
CREATE TABLE IF NOT EXISTS definitions (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('metric','term')),
    definition_text TEXT NOT NULL,
    meaning TEXT NOT NULL,
    sql_text TEXT,
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','governed')),
    version BIGINT NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL REFERENCES users(id),
    certified_by TEXT REFERENCES users(id),
    certified_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);
CREATE TABLE IF NOT EXISTS worksheets (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    user_id TEXT NOT NULL REFERENCES users(id),
    name TEXT NOT NULL,
    sql_text TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS worksheets_owner_idx ON worksheets (tenant_id, user_id);
ALTER TABLE worksheets ADD COLUMN IF NOT EXISTS chart_spec JSONB;
ALTER TABLE worksheets ADD COLUMN IF NOT EXISTS latest_tile_result JSONB;
CREATE TABLE IF NOT EXISTS dashboards (
    id TEXT PRIMARY KEY,
    tenant_id TEXT NOT NULL REFERENCES tenants(id),
    user_id TEXT NOT NULL REFERENCES users(id),
    name TEXT NOT NULL,
    worksheet_ids TEXT[] NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
ALTER TABLE dashboards ADD COLUMN IF NOT EXISTS last_refresh JSONB;
CREATE INDEX IF NOT EXISTS dashboards_owner_idx ON dashboards (tenant_id, user_id);
"#;

fn tenant_from_row(row: &sqlx::postgres::PgRow) -> Result<TenantRecord> {
    let status_raw: String = row.try_get("status")?;
    let status = TenantStatus::parse(&status_raw)
        .ok_or_else(|| ControlError::InvalidState(format!("unknown tenant status {status_raw}")))?;
    let cap: Option<i64> = row.try_get("cost_cap_units")?;
    let cost_cap_units = match cap {
        None => None,
        Some(v) => Some(u64::try_from(v).map_err(|_| ControlError::InvalidState("negative cost cap".into()))?),
    };
    let sizing = match (row.try_get::<Option<i64>, _>("memory_bytes")?, row.try_get::<Option<i64>, _>("max_concurrent")?) {
        (None, None) => None,
        (Some(m), Some(c)) if m > 0 && c > 0 => Some(WarehouseSizing {
            memory_bytes: usize::try_from(m).map_err(|_| ControlError::InvalidState("invalid memory".into()))?,
            max_concurrent: usize::try_from(c).map_err(|_| ControlError::InvalidState("invalid concurrency".into()))?,
        }),
        _ => return Err(ControlError::InvalidState("invalid warehouse sizing".into())),
    };
    Ok(TenantRecord {
        sizing,
        id: row.try_get("id")?, name: row.try_get("name")?, status, cost_cap_units,
        namespace: row.try_get("namespace")?,
        created_at: row.try_get("created_at")?, updated_at: row.try_get("updated_at")?,
    })
}

fn user_from_row(row: &sqlx::postgres::PgRow) -> Result<UserRecord> {
    let role_raw: String = row.try_get("role")?;
    let role = Role::parse(&role_raw)
        .ok_or_else(|| ControlError::InvalidState(format!("unknown role {role_raw}")))?;
    Ok(UserRecord {
        id: row.try_get("id")?, tenant_id: row.try_get("tenant_id")?,
        login: row.try_get("login")?, role, status: row.try_get("status")?,
        created_at: row.try_get("created_at")?, updated_at: row.try_get("updated_at")?,
    })
}

fn token_from_row(row: &sqlx::postgres::PgRow) -> Result<TokenRecord> {
    let scopes_raw: String = row.try_get("scopes")?;
    let scopes = scopes_from_string(&scopes_raw)
        .ok_or_else(|| ControlError::InvalidState("unknown token scope".into()))?;
    Ok(TokenRecord {
        id: row.try_get("id")?, tenant_id: row.try_get("tenant_id")?,
        user_id: row.try_get("user_id")?, scopes, revoked: row.try_get("revoked")?,
        expires_at: row.try_get("expires_at")?,
        created_at: row.try_get("created_at")?, updated_at: row.try_get("updated_at")?,
    })
}

pub(crate) const WORKSHEET_COLS: &str = "id, tenant_id, user_id, name, sql_text, chart_spec, created_at::text AS created_at, updated_at::text AS updated_at";

pub(crate) fn worksheet_from_row(row: &sqlx::postgres::PgRow) -> Result<WorksheetRecord> {
    Ok(WorksheetRecord {
        id: row.try_get("id")?, tenant_id: row.try_get("tenant_id")?,
        user_id: row.try_get("user_id")?, name: row.try_get("name")?,
        sql_text: row.try_get("sql_text")?, chart_spec: row.try_get("chart_spec")?,
        created_at: row.try_get("created_at")?, updated_at: row.try_get("updated_at")?,
    })
}

const TENANT_COLS: &str = "id, name, status, cost_cap_units, memory_bytes, max_concurrent, namespace, created_at::text AS created_at, updated_at::text AS updated_at";
const USER_COLS: &str = "id, tenant_id, login, role, status, created_at::text AS created_at, updated_at::text AS updated_at";
const TOKEN_COLS: &str = "id, tenant_id, user_id, scopes, revoked, expires_at::text AS expires_at, created_at::text AS created_at, updated_at::text AS updated_at";

#[derive(Clone)]
pub struct ControlStore { pool: PgPool }

impl ControlStore {
    pub fn new(pool: PgPool) -> Self { Self { pool } }
    pub fn pool(&self) -> &PgPool { &self.pool }

    pub async fn ensure_schema(&self) -> Result<()> {
        // raw_sql uses the simple query protocol: SCHEMA_SQL holds several
        // CREATE statements, and a prepared statement accepts only one.
        sqlx::raw_sql(SCHEMA_SQL).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn get_tenant_by_id(&self, tenant_id: &str) -> Result<Option<TenantRecord>> {
        let row = sqlx::query(&format!("SELECT {TENANT_COLS} FROM tenants WHERE id = $1"))
            .bind(tenant_id).fetch_optional(&self.pool).await?;
        row.as_ref().map(tenant_from_row).transpose()
    }

    pub async fn get_tenant_by_name(&self, name: &str) -> Result<Option<TenantRecord>> {
        let row = sqlx::query(&format!("SELECT {TENANT_COLS} FROM tenants WHERE name = $1"))
            .bind(name).fetch_optional(&self.pool).await?;
        row.as_ref().map(tenant_from_row).transpose()
    }

    pub async fn get_user_by_login(&self, tenant_id: &str, login: &str) -> Result<Option<UserRecord>> {
        let row = sqlx::query(&format!("SELECT {USER_COLS} FROM users WHERE tenant_id = $1 AND login = $2"))
            .bind(tenant_id).bind(login).fetch_optional(&self.pool).await?;
        row.as_ref().map(user_from_row).transpose()
    }

    pub async fn get_user_by_id(&self, tenant_id: &str, user_id: &str) -> Result<Option<UserRecord>> {
        let row = sqlx::query(&format!("SELECT {USER_COLS} FROM users WHERE tenant_id = $1 AND id = $2"))
            .bind(tenant_id).bind(user_id).fetch_optional(&self.pool).await?;
        row.as_ref().map(user_from_row).transpose()
    }

    /// Credential lookup for password auth. Returns the stored hash with the
    /// user row. The hash never leaves the crate's auth path.
    pub async fn get_user_with_hash(&self, tenant_id: &str, login: &str) -> Result<Option<(UserRecord, String)>> {
        let row = sqlx::query(&format!("SELECT {USER_COLS}, credential_hash FROM users WHERE tenant_id = $1 AND login = $2"))
            .bind(tenant_id).bind(login).fetch_optional(&self.pool).await?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some((user_from_row(&r)?, r.try_get("credential_hash")?))),
        }
    }

    pub async fn get_token_record(&self, tenant_id: &str, token_id: &str) -> Result<Option<TokenRecord>> {
        let row = sqlx::query(&format!("SELECT {TOKEN_COLS} FROM tokens WHERE tenant_id = $1 AND id = $2"))
            .bind(tenant_id).bind(token_id).fetch_optional(&self.pool).await?;
        row.as_ref().map(token_from_row).transpose()
    }

    /// Stored hash for a token, for tests that prove plaintext is not stored.
    pub async fn stored_token_hash(&self, tenant_id: &str, token_id: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT token_hash FROM tokens WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id).bind(token_id).fetch_optional(&self.pool).await?;
        match row { None => Ok(None), Some(r) => Ok(Some(r.try_get("token_hash")?)) }
    }

    pub async fn update_tenant_status(&self, tenant_id: &str, status: TenantStatus) -> Result<()> {
        let done = sqlx::query("UPDATE tenants SET status = $2, updated_at = now() WHERE id = $1")
            .bind(tenant_id).bind(status.as_str()).execute(&self.pool).await?;
        if done.rows_affected() != 1 { return Err(ControlError::NotFound); }
        Ok(())
    }

    pub async fn update_sizing(&self, tenant_id: &str, sizing: Option<WarehouseSizing>) -> Result<TenantRecord> {
        let (memory, concurrency) = sizing_columns(sizing)?;
        let row = sqlx::query(&format!("UPDATE tenants SET memory_bytes = $2, max_concurrent = $3,
            updated_at = now() WHERE id = $1 AND status <> 'deleted' RETURNING {TENANT_COLS}"))
            .bind(tenant_id).bind(memory).bind(concurrency).fetch_optional(&self.pool).await?
            .ok_or(ControlError::NotFound)?;
        tenant_from_row(&row)
    }

    pub async fn update_cost_cap(&self, tenant_id: &str, cap: Option<u64>) -> Result<()> {
        let cap_i64: Option<i64> = match cap {
            None => None,
            Some(v) => Some(i64::try_from(v).map_err(|_| ControlError::InvalidInput("cost cap too large".into()))?),
        };
        let done = sqlx::query("UPDATE tenants SET cost_cap_units = $2, updated_at = now() WHERE id = $1")
            .bind(tenant_id).bind(cap_i64).execute(&self.pool).await?;
        if done.rows_affected() != 1 { return Err(ControlError::NotFound); }
        Ok(())
    }

    pub async fn revoke_token(&self, tenant_id: &str, token_id: &str) -> Result<()> {
        let done = sqlx::query("UPDATE tokens SET revoked = true, updated_at = now() WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id).bind(token_id).execute(&self.pool).await?;
        if done.rows_affected() != 1 { return Err(ControlError::NotFound); }
        Ok(())
    }

    /// Inserts one engine cost record for a tenant. The (tenant_id, seq)
    /// unique constraint makes re-syncing idempotent: a record already
    /// stored inserts nothing and is not an error.
    pub async fn insert_cost_record(&self, tenant_id: &str, record: &CostRecord) -> Result<()> {
        let seq = i64::try_from(record.seq).map_err(|_| ControlError::InvalidInput("cost record seq too large".into()))?;
        let rows = i64::try_from(record.rows_returned).map_err(|_| ControlError::InvalidInput("cost record rows too large".into()))?;
        let bytes = i64::try_from(record.bytes_returned).map_err(|_| ControlError::InvalidInput("cost record bytes too large".into()))?;
        let started = i64::try_from(record.started_at_unix_ms).map_err(|_| ControlError::InvalidInput("cost record timestamp too large".into()))?;
        sqlx::query(
            "INSERT INTO query_cost_records (tenant_id, seq, sql_text, service, kind, status, rows_returned, bytes_returned, elapsed_ms, vcpu_seconds, cost_dollars, started_at_unix_ms, metric_refs, ai_usage) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) ON CONFLICT (tenant_id, seq) DO NOTHING",
        )
        .bind(tenant_id).bind(seq).bind(&record.sql).bind(&record.service)
        .bind(record.kind.as_str()).bind(record.status.as_str())
        .bind(rows).bind(bytes).bind(record.elapsed.as_secs_f64() * 1000.0)
        .bind(record.vcpu_seconds).bind(record.cost_dollars).bind(started)
        .bind((!record.metric_refs.is_empty()).then(|| sqlx::types::Json(&record.metric_refs)))
        .bind(record.ai_usage.as_ref().map(sqlx::types::Json))
        .execute(&self.pool).await?;
        Ok(())
    }

    /// The highest stored sequence for a tenant, or 0 when none is stored.
    pub async fn max_cost_seq(&self, tenant_id: &str) -> Result<u64> {
        let row = sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM query_cost_records WHERE tenant_id = $1")
            .bind(tenant_id).fetch_one(&self.pool).await?;
        let max: i64 = row.try_get("max_seq")?;
        u64::try_from(max).map_err(|_| ControlError::InvalidState("negative cost record seq".into()))
    }

    /// Stored cost records for one tenant, in sequence order. The tenant
    /// filter is in the query itself, as everywhere in this crate.
    pub async fn list_cost_records(&self, tenant_id: &str) -> Result<Vec<CostRecord>> {
        let rows = sqlx::query(
            "SELECT seq, sql_text, service, kind, status, rows_returned, bytes_returned, elapsed_ms, vcpu_seconds, cost_dollars, started_at_unix_ms, metric_refs, ai_usage \
             FROM query_cost_records WHERE tenant_id = $1 ORDER BY seq",
        ).bind(tenant_id).fetch_all(&self.pool).await?;
        let mut records = Vec::with_capacity(rows.len());
        for row in &rows { records.push(cost_record_from_row(tenant_id, row)?); }
        Ok(records)
    }

    /// Totals over the stored records for one tenant, computed in SQL so
    /// they always match the stored rows a tenant reads back.
    pub async fn cost_summary(&self, tenant_id: &str) -> Result<TenantCostSummary> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS n, COALESCE(SUM(cost_dollars), 0) AS dollars, COALESCE(SUM(vcpu_seconds), 0) AS vcpu, \
             COALESCE(SUM(elapsed_ms), 0) AS ms, COALESCE(SUM(rows_returned), 0)::bigint AS rows_n, COALESCE(SUM(bytes_returned), 0)::bigint AS bytes_n \
             FROM query_cost_records WHERE tenant_id = $1",
        ).bind(tenant_id).fetch_one(&self.pool).await?;
        let n: i64 = row.try_get("n")?;
        let rows_n: i64 = row.try_get("rows_n")?;
        let bytes_n: i64 = row.try_get("bytes_n")?;
        let ms: f64 = row.try_get("ms")?;
        Ok(TenantCostSummary {
            record_count: u64::try_from(n).map_err(|_| ControlError::InvalidState("negative cost count".into()))?,
            total_cost_dollars: row.try_get("dollars")?,
            total_vcpu_seconds: row.try_get("vcpu")?,
            total_elapsed: std::time::Duration::from_secs_f64(ms / 1000.0),
            total_rows_returned: u64::try_from(rows_n).map_err(|_| ControlError::InvalidState("negative cost rows".into()))?,
            total_bytes_returned: u64::try_from(bytes_n).map_err(|_| ControlError::InvalidState("negative cost bytes".into()))?,
        })
    }

    /// Worksheets owned by one user in one tenant, oldest first. The owner
    /// filter is in the query itself, as everywhere in this crate.
    pub async fn list_worksheets(&self, tenant_id: &str, user_id: &str) -> Result<Vec<WorksheetRecord>> {
        let rows = sqlx::query(&format!(
            "SELECT {WORKSHEET_COLS} FROM worksheets WHERE tenant_id = $1 AND user_id = $2 ORDER BY created_at, id"
        )).bind(tenant_id).bind(user_id).fetch_all(&self.pool).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows { out.push(worksheet_from_row(row)?); }
        Ok(out)
    }

    pub async fn get_worksheet(&self, tenant_id: &str, user_id: &str, id: &str) -> Result<Option<WorksheetRecord>> {
        let row = sqlx::query(&format!(
            "SELECT {WORKSHEET_COLS} FROM worksheets WHERE tenant_id = $1 AND user_id = $2 AND id = $3"
        )).bind(tenant_id).bind(user_id).bind(id).fetch_optional(&self.pool).await?;
        row.as_ref().map(worksheet_from_row).transpose()
    }

    pub async fn insert_worksheet(&self, w: &WorksheetRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO worksheets (id, tenant_id, user_id, name, sql_text, chart_spec) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&w.id).bind(&w.tenant_id).bind(&w.user_id).bind(&w.name).bind(&w.sql_text).bind(&w.chart_spec)
        .execute(&self.pool).await?;
        Ok(())
    }

    /// Updates a worksheet only when the row belongs to the caller. A row
    /// owned by someone else updates nothing, and the caller sees NotFound.
    pub async fn update_worksheet(&self, tenant_id: &str, user_id: &str, id: &str, name: &str, sql_text: &str) -> Result<()> {
        self.update_worksheet_data(tenant_id, user_id, id, name, sql_text, None).await.map(|_| ())
    }

    pub(crate) async fn update_worksheet_data(
        &self, tenant_id: &str, user_id: &str, id: &str, name: &str, sql_text: &str,
        chart: Option<Option<serde_json::Value>>,
    ) -> Result<WorksheetRecord> {
        let replace_chart = chart.is_some();
        let row = sqlx::query(&format!(
            "UPDATE worksheets SET name = $4,
                latest_tile_result = CASE WHEN sql_text = $5 THEN latest_tile_result END,
                sql_text = $5, chart_spec = CASE WHEN $6 THEN $7 ELSE chart_spec END, updated_at = now()
             WHERE tenant_id = $1 AND user_id = $2 AND id = $3 RETURNING {WORKSHEET_COLS}",
        )).bind(tenant_id).bind(user_id).bind(id).bind(name).bind(sql_text)
            .bind(replace_chart).bind(chart.flatten()).fetch_optional(&self.pool).await?.ok_or(ControlError::NotFound)?;
        worksheet_from_row(&row)
    }

    pub async fn delete_worksheet(&self, tenant_id: &str, user_id: &str, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let done = sqlx::query(
            "DELETE FROM worksheets WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
        )
        .bind(tenant_id).bind(user_id).bind(id)
        .execute(&mut *tx).await?;
        if done.rows_affected() != 1 { return Err(ControlError::NotFound); }
        sqlx::query(
            "UPDATE dashboards SET worksheet_ids = array_remove(worksheet_ids, $3), last_refresh = NULL, updated_at = now() \
             WHERE tenant_id = $1 AND user_id = $2 AND $3 = ANY(worksheet_ids)",
        ).bind(tenant_id).bind(user_id).bind(id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

fn cost_record_from_row(tenant_id: &str, row: &sqlx::postgres::PgRow) -> Result<CostRecord> {
    let seq: i64 = row.try_get("seq")?;
    let rows: i64 = row.try_get("rows_returned")?;
    let bytes: i64 = row.try_get("bytes_returned")?;
    let started: i64 = row.try_get("started_at_unix_ms")?;
    let kind_raw: String = row.try_get("kind")?;
    let status_raw: String = row.try_get("status")?;
    let elapsed_ms: f64 = row.try_get("elapsed_ms")?;
    let record = opensnow_engine::CostRecord {
        tenant: tenant_id.to_string(),
        seq: u64::try_from(seq).map_err(|_| ControlError::InvalidState("negative cost record seq".into()))?,
        kind: CostRecordKind::parse(&kind_raw).ok_or_else(|| ControlError::InvalidState(format!("unknown cost record kind {kind_raw}")))?,
        status: CostRecordStatus::parse(&status_raw).ok_or_else(|| ControlError::InvalidState(format!("unknown cost record status {status_raw}")))?,
        sql: row.try_get("sql_text")?,
        service: row.try_get("service")?,
        started_at_unix_ms: u64::try_from(started).map_err(|_| ControlError::InvalidState("negative cost record timestamp".into()))?,
        elapsed: std::time::Duration::from_secs_f64(elapsed_ms / 1000.0),
        rows_returned: u64::try_from(rows).map_err(|_| ControlError::InvalidState("negative cost rows".into()))?,
        bytes_returned: u64::try_from(bytes).map_err(|_| ControlError::InvalidState("negative cost bytes".into()))?,
        vcpu_seconds: row.try_get("vcpu_seconds")?,
        cost_dollars: row.try_get("cost_dollars")?,
    };
    let refs: Option<sqlx::types::Json<Vec<crate::MetricRef>>> = row.try_get("metric_refs")?;
    let ai: Option<sqlx::types::Json<crate::ai::AiUsage>> = row.try_get("ai_usage")?;
    Ok(CostRecord { record, ai_usage: ai.map(|a| a.0), metric_refs: refs.map(|r| r.0).unwrap_or_default() })
}

/// Inputs for the single-transaction provisioning inserts.
pub struct NewTenant { pub id: String, pub name: String, pub cost_cap_units: Option<u64>, pub sizing: Option<WarehouseSizing>, pub namespace: String }
pub struct NewUser { pub id: String, pub tenant_id: String, pub login: String, pub credential_hash: String, pub role: Role }
pub struct NewToken { pub id: String, pub tenant_id: String, pub user_id: String, pub token_hash: String, pub scopes: Vec<TokenScope>, pub ttl_seconds: i64 }

fn sizing_columns(sizing: Option<WarehouseSizing>) -> Result<(Option<i64>, Option<i64>)> {
    let Some(size) = sizing else { return Ok((None, None)); };
    WarehouseSizing::resource_group(sizing, None).validate()
        .map_err(|_| ControlError::InvalidInput("invalid warehouse sizing".into()))?;
    let bigint = |n| i64::try_from(n).map_err(|_| ControlError::InvalidInput("warehouse size too large".into()));
    Ok((Some(bigint(size.memory_bytes)?), Some(bigint(size.max_concurrent)?)))
}

#[test]
fn sizing_validation_rejects_zero_limits() {
    for (memory_bytes, max_concurrent) in [(0, 1), (64 << 20, 0)] {
        let sizing = Some(WarehouseSizing { memory_bytes, max_concurrent });
        assert!(matches!(sizing_columns(sizing), Err(ControlError::InvalidInput(_))));
    }
}

pub async fn insert_tenant(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, t: &NewTenant) -> Result<()> {
    let cap: Option<i64> = match t.cost_cap_units {
        None => None,
        Some(v) => Some(i64::try_from(v).map_err(|_| ControlError::InvalidInput("cost cap too large".into()))?),
    };
    let (memory, concurrency) = sizing_columns(t.sizing)?;
    sqlx::query("INSERT INTO tenants (id, name, status, cost_cap_units, namespace, memory_bytes, max_concurrent)
        VALUES ($1, $2, 'active', $3, $4, $5, $6)")
        .bind(&t.id).bind(&t.name).bind(cap).bind(&t.namespace).bind(memory).bind(concurrency).execute(&mut **tx).await?;
    Ok(())
}

pub async fn insert_user(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, u: &NewUser) -> Result<()> {
    sqlx::query("INSERT INTO users (id, tenant_id, login, credential_hash, role, status) VALUES ($1, $2, $3, $4, $5, 'active')")
        .bind(&u.id).bind(&u.tenant_id).bind(&u.login).bind(&u.credential_hash).bind(u.role.as_str())
        .execute(&mut **tx).await?;
    Ok(())
}

pub async fn insert_token(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, t: &NewToken) -> Result<()> {
    sqlx::query("INSERT INTO tokens (id, tenant_id, user_id, token_hash, scopes, expires_at) VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))")
        .bind(&t.id).bind(&t.tenant_id).bind(&t.user_id).bind(&t.token_hash)
        .bind(scopes_to_string(&t.scopes)).bind(t.ttl_seconds as f64)
        .execute(&mut **tx).await?;
    Ok(())
}
