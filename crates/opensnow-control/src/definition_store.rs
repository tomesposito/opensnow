//! Tenant-wide definitions. The database stores user IDs. Readers see the
//! corresponding logins, including on the snapshot returned by a write.
use sqlx::{FromRow, Row};

use crate::definitions::{export_bundle, validate_status};
use crate::types::is_unique_violation;
use crate::{
    validate_definition, ControlError, ControlPlane, ControlStore, Definition, Principal, Result,
    Role, TokenScope,
};

const COLUMNS: &str = "
    id, name, kind, definition_text, meaning, sql_text, status, version,
    (SELECT login FROM users WHERE tenant_id = definitions.tenant_id AND id = definitions.created_by) AS created_by,
    (SELECT login FROM users WHERE tenant_id = definitions.tenant_id AND id = definitions.certified_by) AS certified_by,
    certified_at::text, created_at::text, updated_at::text";

// Both stores select the same fields by name.
impl<'r, R: Row> FromRow<'r, R> for Definition
where
    &'static str: sqlx::ColumnIndex<R>,
    String: sqlx::Decode<'r, R::Database> + sqlx::Type<R::Database>,
    Option<String>: sqlx::Decode<'r, R::Database> + sqlx::Type<R::Database>,
    i64: sqlx::Decode<'r, R::Database> + sqlx::Type<R::Database>,
{
    fn from_row(row: &'r R) -> std::result::Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            kind: row.try_get("kind")?,
            definition_text: row.try_get("definition_text")?,
            meaning: row.try_get("meaning")?,
            sql_text: row.try_get("sql_text")?,
            status: row.try_get("status")?,
            version: row.try_get("version")?,
            created_by: row.try_get("created_by")?,
            certified_by: row.try_get("certified_by")?,
            certified_at: row.try_get("certified_at")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

impl ControlStore {
    pub(crate) async fn definitions(&self, tenant: &str) -> Result<Vec<Definition>> {
        Ok(sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM definitions WHERE tenant_id = $1 ORDER BY name"
        ))
        .bind(tenant)
        .fetch_all(self.pool())
        .await?)
    }
}

impl ControlPlane {
    pub async fn list_definitions(&self, token: &str) -> Result<Vec<Definition>> {
        let principal = self.authenticate_token(token).await?;
        self.store().definitions(&principal.tenant_id).await
    }

    pub async fn get_definition(&self, token: &str, name: &str) -> Result<Definition> {
        let principal = self.authenticate_token(token).await?;
        sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM definitions WHERE tenant_id=$1 AND name=$2"
        ))
        .bind(principal.tenant_id)
        .bind(name)
        .fetch_optional(self.store().pool())
        .await?
        .ok_or(ControlError::NotFound)
    }

    async fn definition_writer(&self, token: &str) -> Result<Principal> {
        let principal = self.authenticate_token(token).await?;
        if !principal.has_scope(TokenScope::Write) {
            return Err(ControlError::AccessDenied(
                "editing definitions requires write scope".into(),
            ));
        }
        Ok(principal)
    }

    pub async fn save_definition(
        &self,
        token: &str,
        id: Option<&str>,
        text: &str,
    ) -> Result<Definition> {
        let p = self.definition_writer(token).await?;
        let parsed = validate_definition(&p.namespace, text)?;
        let sql = if id.is_some() {
            "UPDATE definitions SET name=$2,kind=$3,definition_text=$4,meaning=$5,sql_text=$6,
                status='draft',version=version+1,certified_by=NULL,certified_at=NULL,updated_at=now()
             WHERE tenant_id=$1 AND id=$7"
        } else {
            "INSERT INTO definitions (tenant_id,name,kind,definition_text,meaning,sql_text,id,created_by)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
        };
        let sql = format!("{sql} RETURNING {COLUMNS}");
        let query = sqlx::query_as(&sql)
            .bind(p.tenant_id)
            .bind(parsed.name)
            .bind(parsed.kind)
            .bind(text)
            .bind(parsed.meaning)
            .bind(parsed.sql_text);
        let query = match id {
            Some(id) => query.bind(id),
            None => query.bind(uuid::Uuid::now_v7().to_string()).bind(p.user_id),
        };
        query
            .fetch_optional(self.store().pool())
            .await
            .map_err(|error| {
                if is_unique_violation(&error) {
                    ControlError::InvalidInput("definition name already exists".into())
                } else {
                    error.into()
                }
            })?
            .ok_or(ControlError::NotFound)
    }

    pub async fn certify_definition(
        &self,
        token: &str,
        name: &str,
        status: &str,
    ) -> Result<Definition> {
        let p = self.definition_writer(token).await?;
        if p.role != Role::Admin {
            return Err(ControlError::AccessDenied(
                "only an admin can change certification".into(),
            ));
        }
        validate_status(status)?;
        sqlx::query_as(&format!(
            "UPDATE definitions SET status=$3,certified_by=CASE WHEN $3='governed' THEN $4::text END,
             certified_at=CASE WHEN $3='governed' THEN now() END,updated_at=now()
             WHERE tenant_id=$1 AND name=$2 RETURNING {COLUMNS}"
        )).bind(p.tenant_id).bind(name).bind(status).bind(p.user_id)
            .fetch_optional(self.store().pool()).await?.ok_or(ControlError::NotFound)
    }

    pub async fn delete_definition(&self, token: &str, name: &str) -> Result<()> {
        let p = self.definition_writer(token).await?;
        // Keep the status test in the DELETE so a simultaneous certification
        // cannot turn a permitted draft deletion into a governed deletion.
        let deleted = sqlx::query(
            "DELETE FROM definitions WHERE tenant_id=$1 AND name=$2 AND (status='draft' OR $3)",
        )
        .bind(&p.tenant_id)
        .bind(name)
        .bind(p.role == Role::Admin)
        .execute(self.store().pool())
        .await?
        .rows_affected();
        if deleted == 0 {
            self.get_definition(token, name).await?;
            return Err(ControlError::AccessDenied(
                "only an admin can delete a governed definition".into(),
            ));
        }
        Ok(())
    }

    pub async fn export_definitions(&self, token: &str) -> Result<String> {
        Ok(export_bundle(&self.list_definitions(token).await?))
    }
}
