//! A store is bound to one authenticated tenant, or the single local catalog.
//! Only the runtime and management code can load the reversible credential.
use crate::{
    ai::{AiUsage, Config, Month, Receipt},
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

    pub async fn record_status(&self, receipt: &Receipt) -> Result<()> {
        if !receipt.update_status {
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
                sqlx::query("UPDATE opensnow_ai_providers SET last_error=?1,
                    last_error_at=CASE WHEN ?1 IS NULL THEN NULL ELSE CURRENT_TIMESTAMP END WHERE id='local'")
                    .bind(receipt.failure).execute(pool).await?;
            }
        }
        Ok(())
    }

    /// Both paths use the statement's start time and a UTC calendar month.
    pub async fn month(
        &self,
        local: &std::collections::HashMap<u64, (u64, AiUsage)>,
    ) -> Result<Month> {
        let mut month = Month::default();
        match self {
            Self::Hosted(pool, tenant) => {
                let (tokens,calls,statements):(i64,i64,i64) = sqlx::query_as(
                    "SELECT COALESCE(SUM(COALESCE((ai_usage->>'prompt_tokens')::numeric,0)
                             + COALESCE((ai_usage->>'completion_tokens')::numeric,0)),0)::bigint,
                            COALESCE(SUM((ai_usage->>'calls')::bigint),0)::bigint, COUNT(*)
                     FROM query_cost_records WHERE tenant_id=$1 AND ai_usage IS NOT NULL
                     AND started_at_unix_ms >= EXTRACT(EPOCH FROM date_trunc('month', now(), 'UTC'))*1000"
                ).bind(tenant).fetch_one(pool).await?;
                month = Month {
                    tokens: tokens as u64,
                    calls: calls as u64,
                    statements: statements as u64,
                };
            }
            Self::Local(pool) => {
                let start: i64 =
                    sqlx::query_scalar("SELECT unixepoch('now','start of month') * 1000")
                        .fetch_one(pool)
                        .await?;
                for (time, usage) in local.values() {
                    if *time >= start as u64 {
                        month.add(usage);
                    }
                }
            }
        }
        Ok(month)
    }
}
