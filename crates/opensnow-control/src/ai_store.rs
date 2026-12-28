//! A store is bound to one authenticated tenant, or the single local catalog.
//! Only the runtime and management code can load the reversible credential.
use crate::{
    ai::{Config, Month, Receipt},
    Result,
};
use sqlx::{PgPool, SqlitePool};

pub enum AiStore {
    Hosted(PgPool, String),
    Local(SqlitePool),
}

impl AiStore {
    pub(crate) async fn load(&self) -> Result<Option<Config>> {
        type Row = (
            String,
            String,
            String,
            String,
            String,
            Option<i64>,
            bool,
            Option<String>,
            Option<String>,
        );
        let row: Option<Row> = match self {
            Self::Hosted(pool, tenant) => sqlx::query_as(
                "SELECT id,name,base_url,model,credential,monthly_token_cap,enabled,last_error,last_error_at::text
                 FROM ai_providers WHERE tenant_id=$1"
            ).bind(tenant).fetch_optional(pool).await?,
            Self::Local(pool) => sqlx::query_as(
                "SELECT id,name,base_url,model,credential,monthly_token_cap,enabled,last_error,last_error_at
                 FROM opensnow_ai_providers WHERE id='local'"
            ).fetch_optional(pool).await?,
        };
        Ok(row.map(
            |(
                id,
                name,
                base_url,
                model,
                credential,
                monthly_token_cap,
                enabled,
                last_error,
                last_error_at,
            )| Config {
                id,
                name,
                base_url,
                model,
                credential,
                monthly_token_cap,
                enabled,
                last_error,
                last_error_at,
            },
        ))
    }

    pub(crate) async fn save(&self, c: &Config, user: &str) -> Result<()> {
        match self {
            Self::Hosted(pool, tenant) => {
                sqlx::query(
                    "INSERT INTO ai_providers
                     (tenant_id,id,name,base_url,model,credential,monthly_token_cap,enabled,created_by)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
                     ON CONFLICT (tenant_id) DO UPDATE SET
                     name=excluded.name,base_url=excluded.base_url,model=excluded.model,credential=excluded.credential,
                     monthly_token_cap=excluded.monthly_token_cap,enabled=excluded.enabled,updated_at=CURRENT_TIMESTAMP"
                ).bind(tenant).bind(&c.id).bind(&c.name).bind(&c.base_url).bind(&c.model)
                 .bind(&c.credential).bind(c.monthly_token_cap).bind(c.enabled).bind(user).execute(pool).await?;
            }
            Self::Local(pool) => {
                sqlx::query(
                    "INSERT INTO opensnow_ai_providers (id,name,base_url,model,credential,monthly_token_cap,enabled)
                     VALUES ('local',?,?,?,?,?,?)
                     ON CONFLICT (id) DO UPDATE SET
                     name=excluded.name,base_url=excluded.base_url,model=excluded.model,credential=excluded.credential,
                     monthly_token_cap=excluded.monthly_token_cap,enabled=excluded.enabled,updated_at=CURRENT_TIMESTAMP"
                ).bind(&c.name).bind(&c.base_url).bind(&c.model).bind(&c.credential)
                 .bind(c.monthly_token_cap).bind(c.enabled).execute(pool).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn delete(&self) -> Result<()> {
        match self {
            Self::Hosted(pool, tenant) => {
                sqlx::query("DELETE FROM ai_providers WHERE tenant_id=$1")
                    .bind(tenant)
                    .execute(pool)
                    .await?;
            }
            Self::Local(pool) => {
                sqlx::query("DELETE FROM opensnow_ai_providers WHERE id='local'")
                    .execute(pool)
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn record_outcome(&self, receipt: &Receipt, started_at_ms: u64) -> Result<()> {
        if !receipt.update_status && matches!(self, Self::Hosted(..)) {
            return Ok(());
        }
        match self {
            Self::Hosted(pool, tenant) => {
                sqlx::query(
                    "UPDATE ai_providers SET last_error=$3,
                    last_error_at=CASE WHEN $3::text IS NULL THEN NULL ELSE CURRENT_TIMESTAMP END
                    WHERE tenant_id=$1 AND id=$2",
                )
                .bind(tenant)
                .bind(&receipt.id)
                .bind(receipt.failure)
                .execute(pool)
                .await?;
            }
            Self::Local(pool) => {
                // Engine history is in-memory locally. Persist only rolling
                // totals so closing the local process cannot reset its cap.
                let tokens = receipt
                    .usage
                    .prompt_tokens
                    .unwrap_or_default()
                    .saturating_add(receipt.usage.completion_tokens.unwrap_or_default());
                sqlx::query(
                    "UPDATE opensnow_ai_providers SET last_error=?1,
                    last_error_at=CASE WHEN ?1 IS NULL THEN NULL ELSE CURRENT_TIMESTAMP END,
                    usage_month=strftime('%Y-%m',?2/1000,'unixepoch'),
                    month_tokens=CASE WHEN usage_month=strftime('%Y-%m',?2/1000,'unixepoch')
                        THEN month_tokens + ?3 ELSE ?3 END,
                    month_calls=CASE WHEN usage_month=strftime('%Y-%m',?2/1000,'unixepoch')
                        THEN month_calls + ?4 ELSE ?4 END,
                    month_statements=CASE WHEN usage_month=strftime('%Y-%m',?2/1000,'unixepoch')
                        THEN month_statements + 1 ELSE 1 END
                    WHERE id='local'",
                )
                .bind(receipt.failure)
                .bind(started_at_ms as i64)
                .bind(i64::try_from(tokens).unwrap_or(i64::MAX))
                .bind(receipt.usage.calls as i64)
                .execute(pool)
                .await?;
            }
        }
        Ok(())
    }

    /// Both paths use the statement's start time and a UTC calendar month.
    pub(crate) async fn month(&self) -> Result<Month> {
        let (tokens,calls,statements):(i64,i64,i64) = match self {
            Self::Hosted(pool, tenant) => sqlx::query_as(
                    "SELECT COALESCE(SUM(COALESCE((ai_usage->>'prompt_tokens')::numeric,0)
                             + COALESCE((ai_usage->>'completion_tokens')::numeric,0)),0)::bigint,
                            COALESCE(SUM((ai_usage->>'calls')::bigint),0)::bigint, COUNT(*)
                     FROM query_cost_records WHERE tenant_id=$1 AND ai_usage IS NOT NULL
                     AND started_at_unix_ms >= EXTRACT(EPOCH FROM date_trunc('month', now(), 'UTC'))*1000"
                ).bind(tenant).fetch_one(pool).await?,
            Self::Local(pool) => sqlx::query_as(
                "SELECT month_tokens,month_calls,month_statements FROM opensnow_ai_providers
                 WHERE id='local' AND usage_month=strftime('%Y-%m','now')"
            ).fetch_optional(pool).await?.unwrap_or_default(),
        };
        Ok(Month {
            tokens: tokens as u64,
            calls: calls as u64,
            statements: statements as u64,
        })
    }
}
