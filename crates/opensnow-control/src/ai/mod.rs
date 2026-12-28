//! SQL AI functions. The engine sees only volatile scalar functions. The
//! execute funnel owns admission, a single statement budget and its receipt.
mod guard;
mod management;
pub use management::Action;
mod provider;
mod runtime;
pub use crate::ai_store::AiStore;
pub use guard::check_sql;
pub use runtime::{AiRuntime, Receipt, Statement};

use crate::{ControlError, Result};
use serde::{Deserialize, Serialize};

const NOT_SETUP: &str = "AI is not set up for this tenant";
const OFF: &str = "AI is turned off for this tenant";
const MONTHLY_LIMIT: &str = "The monthly AI token cap has been reached for this tenant";
const CALL_LIMIT: &str =
    "This statement hit the AI limit of 100 provider calls. Filter or sample in a subquery first.";
const TIME_LIMIT: &str =
    "This statement hit the AI limit of 60 seconds of provider time. Try a smaller sample.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiUsage {
    pub provider: String,
    pub model: String,
    pub calls: u64,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Default, Clone, Serialize)]
pub struct Month {
    pub tokens: u64,
    pub calls: u64,
    pub statements: u64,
}

impl Month {
    pub fn add(&mut self, usage: &AiUsage) {
        self.statements += 1;
        self.calls += usage.calls;
        self.tokens = self
            .tokens
            .saturating_add(usage.prompt_tokens.unwrap_or_default())
            .saturating_add(usage.completion_tokens.unwrap_or_default());
    }
}

// Intentionally neither Debug nor Serialize. The only public shape is the
// explicit allowlist used by the connection view.
#[derive(Clone)]
pub(crate) struct Config {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub credential: String,
    pub monthly_token_cap: Option<i64>,
    pub enabled: bool,
    pub last_error: Option<String>,
    pub last_error_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct Function {
    name: &'static str,
    signature: &'static str,
    #[serde(skip)]
    instruction: Option<&'static str>,
    max_tokens: u32,
    #[serde(skip)]
    arity: usize,
}

const FUNCTIONS: [Function; 5] = [
    Function {name:"ai_complete", signature:"ai_complete(prompt) returns text", instruction:None, max_tokens:1024, arity:1},
    Function {name:"ai_summarize", signature:"ai_summarize(text) returns text", instruction:Some("Summarize the text briefly. Return only the summary."), max_tokens:512, arity:1},
    Function {name:"ai_sentiment", signature:"ai_sentiment(text) returns double, from -1 to 1", instruction:Some("Rate the sentiment of the text from -1 (negative) to 1 (positive). Return only one number."), max_tokens:16, arity:1},
    Function {name:"ai_classify", signature:"ai_classify(text, categories) returns text", instruction:Some("Classify the text. Return exactly one of these comma-separated categories: "), max_tokens:16, arity:2},
    Function {name:"ai_extract", signature:"ai_extract(text, question) returns text", instruction:Some("Answer the following question using only the text. Return only the answer. Question: "), max_tokens:512, arity:2},
];

impl AiStore {
    pub async fn restore(&self, runtime: &AiRuntime) -> Result<()> {
        runtime.configure(self.load().await?);
        Ok(())
    }

    /// Refresh the authoritative row while holding the engine lock. This
    /// also covers a catalog reopened by another process since registration.
    pub async fn admit(
        &self,
        runtime: &std::sync::Arc<AiRuntime>,
        local: &std::collections::HashMap<u64, (u64, AiUsage)>,
    ) -> Result<Statement> {
        let config = self.load().await?;
        let capped = config
            .as_ref()
            .is_some_and(|c| c.enabled && c.monthly_token_cap.is_some());
        runtime.configure(config);
        let tokens = if capped {
            self.month(local).await?.tokens
        } else {
            0
        };
        runtime.begin(tokens)
    }
}
