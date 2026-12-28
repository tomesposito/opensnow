use super::{Config, ControlError, Result};
use async_trait::async_trait;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) const NO_ANSWER: &str = "the AI provider did not answer";
const REJECTED: &str = "the AI provider rejected the credential";
const RATE_LIMIT: &str = "the AI provider is rate limiting";

#[derive(Serialize)]
pub(super) struct Message<'a> {
    pub role: &'static str,
    pub content: &'a str,
}

#[derive(Default, Deserialize)]
pub(super) struct Tokens {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

pub(super) struct Completion {
    pub text: String,
    pub model: Option<String>,
    pub usage: Tokens,
}

#[async_trait]
pub(super) trait Provider: Send + Sync {
    async fn complete(
        &self,
        messages: &[Message<'_>],
        limit: u32,
    ) -> std::result::Result<Completion, &'static str>;
}

pub(super) struct Compatible {
    config: Config,
    client: Client,
}

impl Compatible {
    pub fn new(config: Config) -> Result<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| ControlError::InvalidState(NO_ANSWER.into()))?;
        Ok(Self { config, client })
    }
}

#[derive(Deserialize)]
struct Response {
    choices: Vec<Choice>,
    model: Option<String>,
    usage: Option<Tokens>,
}
#[derive(Deserialize)]
struct Choice {
    message: Content,
}
#[derive(Deserialize)]
struct Content {
    content: String,
}

#[async_trait]
impl Provider for Compatible {
    async fn complete(
        &self,
        messages: &[Message<'_>],
        limit: u32,
    ) -> std::result::Result<Completion, &'static str> {
        let config = &self.config;
        let mut request = self.client.post(format!("{}/chat/completions", config.base_url))
            .json(&json!({"model":config.model, "messages":messages, "temperature":0, "max_tokens":limit}));
        if !config.credential.is_empty() {
            request = request.bearer_auth(&config.credential);
        }
        let mut response = request.send().await.map_err(|_| NO_ANSWER)?;
        match response.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(REJECTED),
            StatusCode::TOO_MANY_REQUESTS => return Err(RATE_LIMIT),
            status if !status.is_success() => return Err(NO_ANSWER),
            _ => {}
        }
        // AsyncFuncExec output isn't charged to the engine pool. Bound
        // even chunked envelopes from endpoints that ignore max_tokens.
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| NO_ANSWER)? {
            if body.len() + chunk.len() > 256 * 1024 {
                return Err(NO_ANSWER);
            }
            body.extend_from_slice(&chunk);
        }
        let response: Response = serde_json::from_slice(&body).map_err(|_| NO_ANSWER)?;
        let text = response
            .choices
            .into_iter()
            .next()
            .ok_or(NO_ANSWER)?
            .message
            .content;
        let usage = response.usage.unwrap_or_default();
        if usage.completion_tokens.is_some_and(|n| n > limit.into())
            || (!config.credential.is_empty()
                && (text.contains(&config.credential)
                    || response
                        .model
                        .as_ref()
                        .is_some_and(|m| m.contains(&config.credential))))
        {
            return Err(NO_ANSWER);
        }
        Ok(Completion {
            text,
            usage,
            model: response.model,
        })
    }
}

pub(super) async fn test(config: Config) -> Result<Value> {
    let provider = Compatible::new(config)?;
    let start = Instant::now();
    let answer = provider
        .complete(
            &[Message {
                role: "user",
                content: "Hello",
            }],
            1,
        )
        .await
        .map_err(|e| ControlError::InvalidInput(e.into()))?;
    Ok(json!({"model":answer.model, "elapsed_ms":start.elapsed().as_millis()}))
}
