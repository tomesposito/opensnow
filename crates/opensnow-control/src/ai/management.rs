use super::{provider, AiRuntime, AiStore, AiUsage, Config, ControlError, Result, FUNCTIONS};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub enum Action<'a> {
    Get,
    ListFunctions,
    Save(&'a Value),
    Test(&'a Value),
    Delete,
}

impl Action<'_> {
    pub fn requires_admin(&self) -> bool {
        !matches!(self, Self::Get | Self::ListFunctions)
    }
}

#[derive(Deserialize)]
struct Form {
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    credential: Option<String>,
    monthly_token_cap: Option<i64>,
    enabled: Option<bool>,
}

fn invalid(reason: &str) -> ControlError {
    ControlError::InvalidInput(reason.into())
}

fn edit(input: &Value, previous: Option<Config>) -> Result<Config> {
    // Don't include serde's error, which can contain a submitted value.
    let form: Form = serde_json::from_value(input.clone())
        .map_err(|_| invalid("Invalid AI connection fields"))?;
    let mut c = previous.unwrap_or_else(|| Config {
        id: uuid::Uuid::now_v7().to_string(),
        name: String::new(),
        base_url: String::new(),
        model: String::new(),
        credential: String::new(),
        monthly_token_cap: None,
        enabled: false,
        last_error: None,
        last_error_at: None,
    });
    if let Some(name) = form.name {
        c.name = name.trim().to_owned();
    }
    if let Some(model) = form.model {
        c.model = model.trim().to_owned();
    }
    if c.name.is_empty() || c.model.is_empty() || c.name.contains('\0') || c.model.contains('\0') {
        return Err(invalid("An AI connection needs a name and model"));
    }
    let url = reqwest::Url::parse(form.base_url.as_deref().unwrap_or(&c.base_url).trim())
        .map_err(|_| invalid("Enter an HTTP or HTTPS base URL"))?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid(
            "Use an HTTP or HTTPS base URL without credentials, query parameters or fragments",
        ));
    }
    let endpoint = url.as_str().trim_end_matches('/');
    if let Some(key) = form.credential.filter(|k| !k.trim().is_empty()) {
        if !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid("Enter a valid provider credential"));
        }
        c.credential = key;
    } else if !c.credential.is_empty() && c.base_url != endpoint {
        // A test or an edit must not forward a stored key to a new URL.
        return Err(invalid(
            "Enter a new credential when changing endpoints, or delete and reconnect without a key",
        ));
    }
    c.base_url = endpoint.to_string();
    if let Some(enabled) = form.enabled {
        c.enabled = enabled;
    }
    if input.get("monthly_token_cap").is_some() {
        if form.monthly_token_cap.is_some_and(|n| n <= 0) {
            return Err(invalid(
                "The monthly token cap must be a positive whole number or blank",
            ));
        }
        c.monthly_token_cap = form.monthly_token_cap;
    }
    Ok(c)
}

impl AiStore {
    /// Called under the same lock as execution. Only save and delete replace
    /// the slot. A test uses the form values once without touching storage.
    pub async fn manage(
        &self,
        action: Action<'_>,
        user: &str,
        runtime: &AiRuntime,
        local: &HashMap<u64, (u64, AiUsage)>,
    ) -> Result<Value> {
        let mut config = self.load().await?;
        match action {
            Action::Test(form) => return provider::test(edit(form, config)?).await,
            Action::Save(form) => {
                let next = edit(form, config)?;
                self.save(&next, user).await?;
                config = self.load().await?;
                runtime.configure(config.clone());
            }
            Action::Delete => {
                self.delete().await?;
                runtime.configure(None);
                config = None;
            }
            Action::ListFunctions => {
                return Ok(json!({
                    "provider": config.as_ref().map(|c| &c.name),
                    "model": config.as_ref().map(|c| &c.model),
                    "enabled": config.as_ref().is_some_and(|c| c.enabled),
                    "functions": FUNCTIONS, "calls_per_statement_limit":100
                }))
            }
            Action::Get => {}
        }
        let provider = config.map(|c| {
            json!({
                "id":c.id, "name":c.name, "base_url":c.base_url, "model":c.model,
                "enabled":c.enabled, "monthly_token_cap":c.monthly_token_cap,
                "last_error":c.last_error, "last_error_at":c.last_error_at
            })
        });
        Ok(json!({"provider":provider, "month":self.month(local).await?, "functions":FUNCTIONS}))
    }
}
