//! A hosted store is bound to one tenant. Only provider construction reads secrets.
use crate::{
    attaches::{Attach, Summary},
    ControlError, Result,
};
use sqlx::{PgPool, SqlitePool};

pub enum AttachStore {
    Hosted(PgPool, String),
    Local(SqlitePool),
}
impl AttachStore {
    pub async fn names(&self) -> Result<Vec<String>> {
        Ok(match self {
            Self::Hosted(pool, id) => {
                sqlx::query_scalar(
                    "SELECT name FROM catalog_attaches WHERE tenant_id=$1 ORDER BY name",
                )
                .bind(id)
                .fetch_all(pool)
                .await?
            }
            Self::Local(pool) => {
                sqlx::query_scalar("SELECT name FROM opensnow_catalog_attaches ORDER BY name")
                    .fetch_all(pool)
                    .await?
            }
        })
    }
    pub async fn list(&self) -> Result<Vec<Summary>> {
        type Row = (
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            String,
        );
        let rows: Vec<Row> = match self {
            Self::Hosted(pool, id) => {
                sqlx::query_as(
                    "SELECT name, catalog_url, warehouse, auth_mode, expires_at, status,
                        last_refresh_at::text, created_at::text, updated_at::text
                 FROM catalog_attaches WHERE tenant_id=$1 ORDER BY name",
                )
                .bind(id)
                .fetch_all(pool)
                .await?
            }
            Self::Local(pool) => {
                sqlx::query_as(
                    "SELECT name, catalog_url, warehouse, auth_mode, expires_at, status,
                        last_refresh_at, created_at, updated_at
                 FROM opensnow_catalog_attaches ORDER BY name",
                )
                .fetch_all(pool)
                .await?
            }
        };
        Ok(rows
            .into_iter()
            .map(
                |(
                    name,
                    url,
                    warehouse,
                    auth_mode,
                    expires_at,
                    status,
                    last_refresh_at,
                    created_at,
                    updated_at,
                )| Summary {
                    name,
                    url,
                    warehouse,
                    auth_mode,
                    expires_at,
                    status,
                    last_refresh_at,
                    created_at,
                    updated_at,
                },
            )
            .collect())
    }
    pub(crate) async fn config(&self, name: &str) -> Result<Attach> {
        let (url, warehouse, auth_mode, secret, scope, expires_at) = match self {
            Self::Hosted(pool, id) => {
                sqlx::query_as(
                    "SELECT catalog_url, warehouse, auth_mode, secret, scope, expires_at
                 FROM catalog_attaches WHERE tenant_id=$1 AND name=$2",
                )
                .bind(id)
                .bind(name)
                .fetch_optional(pool)
                .await?
            }
            Self::Local(pool) => {
                sqlx::query_as(
                    "SELECT catalog_url, warehouse, auth_mode, secret, scope, expires_at
                 FROM opensnow_catalog_attaches WHERE name=?",
                )
                .bind(name)
                .fetch_optional(pool)
                .await?
            }
        }
        .ok_or(ControlError::NotFound)?;
        Ok(Attach {
            name: name.into(),
            url,
            warehouse,
            auth_mode,
            secret,
            scope,
            expires_at,
        })
    }
    pub(crate) async fn insert(&self, a: &Attach, user: &str) -> Result<()> {
        let key = uuid::Uuid::now_v7().to_string();
        let changed = match self {
            Self::Hosted(pool, id) => sqlx::query(
                "INSERT INTO catalog_attaches
                 (id,name,catalog_url,warehouse,auth_mode,secret,scope,expires_at,tenant_id,created_by)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT (tenant_id,name) DO NOTHING",
            ).bind(key).bind(&a.name).bind(&a.url).bind(&a.warehouse).bind(&a.auth_mode)
                .bind(&a.secret).bind(&a.scope).bind(&a.expires_at).bind(id).bind(user)
                .execute(pool).await.map(|r|r.rows_affected()),
            Self::Local(pool) => sqlx::query(
                "INSERT INTO opensnow_catalog_attaches
                 (id,name,catalog_url,warehouse,auth_mode,secret,scope,expires_at)
                 VALUES (?,?,?,?,?,?,?,?) ON CONFLICT (name) DO NOTHING",
            ).bind(key).bind(&a.name).bind(&a.url).bind(&a.warehouse).bind(&a.auth_mode)
                .bind(&a.secret).bind(&a.scope).bind(&a.expires_at)
                .execute(pool).await.map(|r|r.rows_affected()),
        }.map_err(|_|ControlError::InvalidState("could not save catalog".into()))?;
        if changed == 0 {
            return Err(ControlError::InvalidInput(
                "catalog name already in use".into(),
            ));
        }
        Ok(())
    }
    pub(crate) async fn update(&self, name: &str, action: Change) -> Result<()> {
        let (pg, sqlite) = match action {
            Change::Delete => (
                "DELETE FROM catalog_attaches WHERE tenant_id=$1 AND name=$2",
                "DELETE FROM opensnow_catalog_attaches WHERE name=?",
            ),
            Change::Refresh => (
                "UPDATE catalog_attaches SET last_refresh_at=now(), updated_at=now()
                 WHERE tenant_id=$1 AND name=$2",
                "UPDATE opensnow_catalog_attaches SET last_refresh_at=CURRENT_TIMESTAMP,
                 updated_at=CURRENT_TIMESTAMP WHERE name=?",
            ),
            Change::Failed => (
                "UPDATE catalog_attaches SET status='access failed', last_error='authentication failed',
                 updated_at=now() WHERE tenant_id=$1 AND name=$2",
                "UPDATE opensnow_catalog_attaches SET status='access failed', last_error='authentication failed',
                 updated_at=CURRENT_TIMESTAMP WHERE name=?",
            ),
        };
        let changed = match self {
            Self::Hosted(pool, id) => sqlx::query(pg)
                .bind(id)
                .bind(name)
                .execute(pool)
                .await?
                .rows_affected(),
            Self::Local(pool) => sqlx::query(sqlite)
                .bind(name)
                .execute(pool)
                .await?
                .rows_affected(),
        };
        if changed == 0 {
            return Err(ControlError::NotFound);
        }
        Ok(())
    }
}
pub(crate) enum Change {
    Delete,
    Refresh,
    Failed,
}
