//! Single-user mirror of hosted definitions, stored alongside worksheets.
use opensnow_control::definitions::{export_bundle, validate_status};
use opensnow_control::{validate_definition, ControlError, Definition, Result};

use crate::local::{LocalDb, LOCAL_NAMESPACE};

const COLUMNS: &str = "id,name,kind,definition_text,meaning,sql_text,status,version,
    NULL AS created_by,CASE WHEN certified_at IS NOT NULL THEN 'local' END AS certified_by,
    certified_at,created_at,updated_at";

impl LocalDb {
    pub async fn list_definitions(&self) -> Result<Vec<Definition>> {
        Ok(sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM opensnow_definitions ORDER BY name"
        ))
        .fetch_all(&self.metadata)
        .await?)
    }

    pub async fn get_definition(&self, name: &str) -> Result<Definition> {
        sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM opensnow_definitions WHERE name=?"
        ))
        .bind(name)
        .fetch_optional(&self.metadata)
        .await?
        .ok_or(ControlError::NotFound)
    }

    pub async fn save_definition(&self, id: Option<&str>, text: &str) -> Result<Definition> {
        let parsed = validate_definition(LOCAL_NAMESPACE, text)?;
        let sql = if id.is_some() {
            "UPDATE opensnow_definitions SET name=?,kind=?,definition_text=?,meaning=?,sql_text=?,
             status='draft',version=version+1,certified_at=NULL,updated_at=CURRENT_TIMESTAMP WHERE id=?"
        } else {
            "INSERT INTO opensnow_definitions (name,kind,definition_text,meaning,sql_text,id)
             VALUES (?,?,?,?,?,?)"
        };
        sqlx::query_as(&format!("{sql} RETURNING {COLUMNS}"))
            .bind(parsed.name)
            .bind(parsed.kind)
            .bind(text)
            .bind(parsed.meaning)
            .bind(parsed.sql_text)
            .bind(
                id.map(str::to_string)
                    .unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
            )
            .fetch_optional(&self.metadata)
            .await
            .map_err(|error| {
                if error
                    .as_database_error()
                    .is_some_and(|e| e.is_unique_violation())
                {
                    ControlError::InvalidInput("definition name already exists".into())
                } else {
                    error.into()
                }
            })?
            .ok_or(ControlError::NotFound)
    }

    pub async fn certify_definition(&self, name: &str, status: &str) -> Result<Definition> {
        validate_status(status)?;
        sqlx::query_as(&format!(
            "UPDATE opensnow_definitions SET status=?1,
             certified_at=CASE WHEN ?1='governed' THEN CURRENT_TIMESTAMP END,updated_at=CURRENT_TIMESTAMP
             WHERE name=?2 RETURNING {COLUMNS}"
        )).bind(status).bind(name).fetch_optional(&self.metadata).await?.ok_or(ControlError::NotFound)
    }

    pub async fn delete_definition(&self, name: &str) -> Result<()> {
        let deleted = sqlx::query("DELETE FROM opensnow_definitions WHERE name=?")
            .bind(name)
            .execute(&self.metadata)
            .await?
            .rows_affected();
        if deleted == 0 {
            return Err(ControlError::NotFound);
        }
        Ok(())
    }

    pub async fn export_definitions(&self) -> Result<String> {
        Ok(export_bundle(&self.list_definitions().await?))
    }
}
