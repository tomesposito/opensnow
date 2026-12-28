use super::{
    provider::{Compatible, Message, Provider, Tokens},
    AiUsage, Config, ControlError, Function, Result, CALL_LIMIT, FUNCTIONS, MONTHLY_LIMIT,
    NOT_SETUP, OFF, TIME_LIMIT,
};
use arrow::{
    array::{Array, Float64Array, StringArray},
    datatypes::DataType,
};
use async_trait::async_trait;
use datafusion::{
    common::{cast::as_string_array, DataFusionError, Result as DfResult},
    logical_expr::{
        async_udf::{AsyncScalarUDF, AsyncScalarUDFImpl},
        ColumnarValue, ScalarFunctionArgs, ScalarUDFImpl, Signature, Volatility,
    },
    prelude::SessionContext,
};
use futures::future::join_all;
use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct AiRuntime {
    slot: Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    config: Option<Config>,
    active: Option<Arc<Run>>,
}

struct Run {
    client: Box<dyn Provider>,
    budget: Mutex<Budget>,
}

// All partitions, call sites and invocations share this counter. Charge
// elapsed time with at least one request outstanding, not eight times the
// latency of a wave of eight requests.
#[derive(Default)]
struct Budget {
    calls: u64,
    tokens: Tokens,
    elapsed: Duration,
    since: Option<Instant>,
    in_flight: usize,
    failure: Option<&'static str>,
    closed: bool,
}

impl Budget {
    fn reserve(&mut self) -> DfResult<()> {
        if self.closed {
            return Err(error(OFF));
        }
        if let Some(reason) = self.failure {
            return Err(error(reason));
        }
        if self.calls >= 100 {
            return Err(error(CALL_LIMIT));
        }
        let now = Instant::now();
        if self.elapsed + self.since.map_or(Duration::ZERO, |t| now - t) >= Duration::from_secs(60)
        {
            return Err(error(TIME_LIMIT));
        }
        self.since.get_or_insert(now);
        self.calls += 1;
        self.in_flight += 1;
        Ok(())
    }

    fn complete(&mut self, result: std::result::Result<Tokens, &'static str>) {
        self.in_flight -= 1;
        if self.in_flight == 0 {
            self.elapsed += self.since.take().unwrap().elapsed();
        }
        match result {
            Err(reason) => {
                self.failure.get_or_insert(reason);
            }
            Ok(tokens) => {
                for (total, count) in [
                    (&mut self.tokens.prompt_tokens, tokens.prompt_tokens),
                    (&mut self.tokens.completion_tokens, tokens.completion_tokens),
                ] {
                    if let Some(n) = count {
                        *total = Some(total.unwrap_or_default().saturating_add(n));
                    }
                }
            }
        }
    }
}

/// Owned by the serialized execute path. Dropping it also disarms the
/// tenant's functions on early guard errors or cancellation.
pub struct Statement {
    runtime: Arc<AiRuntime>,
    run: Arc<Run>,
    config: Config,
}

pub struct Receipt {
    pub usage: AiUsage,
    pub(crate) id: String,
    pub(crate) failure: Option<&'static str>,
    pub(crate) update_status: bool,
}

impl Drop for Statement {
    fn drop(&mut self) {
        self.runtime.slot.lock().unwrap().active = None;
        self.run.budget.lock().unwrap().closed = true;
    }
}

impl Statement {
    pub fn finish(self) -> Option<Receipt> {
        let mut budget = self.run.budget.lock().unwrap();
        budget.closed = true;
        (budget.calls > 0).then(|| Receipt {
            usage: AiUsage {
                provider: self.config.name.clone(),
                model: self.config.model.clone(),
                calls: budget.calls,
                prompt_tokens: budget.tokens.prompt_tokens,
                completion_tokens: budget.tokens.completion_tokens,
            },
            id: self.config.id.clone(),
            failure: budget.failure,
            update_status: budget.failure.is_some() || self.config.last_error.is_some(),
        })
    }
}

impl AiRuntime {
    pub fn register(self: &Arc<Self>, ctx: &SessionContext) {
        for function in FUNCTIONS {
            let udf = AiFunction {
                function,
                runtime: self.clone(),
                signature: Signature::exact(
                    vec![DataType::Utf8; function.arity],
                    Volatility::Volatile,
                ),
            };
            ctx.register_udf(AsyncScalarUDF::new(Arc::new(udf)).into_scalar_udf());
        }
    }

    pub(crate) fn configure(&self, config: Option<Config>) {
        self.slot.lock().unwrap().config = config;
    }

    pub(crate) fn begin(self: &Arc<Self>, month_tokens: u64) -> Result<Statement> {
        let mut slot = self.slot.lock().unwrap();
        let config = slot
            .config
            .clone()
            .ok_or_else(|| ControlError::InvalidInput(NOT_SETUP.into()))?;
        if !config.enabled {
            return Err(ControlError::InvalidInput(OFF.into()));
        }
        if config
            .monthly_token_cap
            .is_some_and(|cap| month_tokens >= cap as u64)
        {
            return Err(ControlError::InvalidInput(MONTHLY_LIMIT.into()));
        }
        let run = Arc::new(Run {
            client: Box::new(Compatible::new(config.clone())?),
            budget: Mutex::default(),
        });
        slot.active = Some(run.clone());
        Ok(Statement {
            runtime: self.clone(),
            run,
            config,
        })
    }
}

struct AiFunction {
    function: Function,
    signature: Signature,
    runtime: Arc<AiRuntime>,
}

impl fmt::Debug for AiFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
impl PartialEq for AiFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name() && Arc::ptr_eq(&self.runtime, &other.runtime)
    }
}
impl Eq for AiFunction {}
impl Hash for AiFunction {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name().hash(state);
        Arc::as_ptr(&self.runtime).hash(state);
    }
}

fn error(message: &str) -> DataFusionError {
    DataFusionError::Execution(message.into())
}

impl ScalarUDFImpl for AiFunction {
    fn name(&self) -> &str {
        self.function.name
    }
    fn signature(&self) -> &Signature {
        &self.signature
    }
    fn return_type(&self, _: &[DataType]) -> DfResult<DataType> {
        Ok(if self.name() == "ai_sentiment" {
            DataType::Float64
        } else {
            DataType::Utf8
        })
    }
    fn invoke_with_args(&self, _: ScalarFunctionArgs) -> DfResult<ColumnarValue> {
        Err(error("Use AI functions in SELECT or WHERE"))
    }
}

impl AiFunction {
    async fn row(&self, run: &Run, inputs: &[&StringArray], i: usize) -> DfResult<Option<String>> {
        if inputs.iter().any(|a| a.is_null(i)) {
            return Ok(None);
        }
        if inputs.iter().any(|a| a.value(i).chars().count() > 24_000) {
            return Err(error("Each AI argument is limited to 24,000 characters"));
        }
        let extra = inputs.get(1).map_or("", |a| a.value(i));
        let categories = || extra.split(',').map(str::trim);
        if self.name() == "ai_classify"
            && (categories().count() > 20 || categories().any(str::is_empty))
        {
            return Err(error(
                "ai_classify requires 1 to 20 nonempty comma-separated categories",
            ));
        }
        let mut messages = vec![];
        let instruction;
        if let Some(prefix) = self.function.instruction {
            instruction = format!("{prefix}{extra}");
            messages.push(Message {
                role: "system",
                content: &instruction,
            });
        }
        messages.push(Message {
            role: "user",
            content: inputs[0].value(i),
        });
        run.budget.lock().unwrap().reserve()?;
        let answer = run
            .client
            .complete(&messages, self.function.max_tokens)
            .await;
        let text = match answer {
            Ok(answer) => {
                run.budget.lock().unwrap().complete(Ok(answer.usage));
                answer.text
            }
            Err(reason) => {
                run.budget.lock().unwrap().complete(Err(reason));
                return Err(error(reason));
            }
        };
        if self.name() == "ai_classify" && !categories().any(|c| c == text) {
            return Err(error(
                "ai_classify expected exactly one of the supplied categories",
            ));
        }
        Ok(Some(text))
    }
}

#[async_trait]
impl AsyncScalarUDFImpl for AiFunction {
    fn ideal_batch_size(&self) -> Option<usize> {
        Some(16)
    }
    async fn invoke_async_with_args(&self, args: ScalarFunctionArgs) -> DfResult<ColumnarValue> {
        let run = self
            .runtime
            .slot
            .lock()
            .unwrap()
            .active
            .clone()
            .ok_or_else(|| error(NOT_SETUP))?;
        let arrays = args
            .args
            .into_iter()
            .map(|a| a.into_array(args.number_rows))
            .collect::<DfResult<Vec<_>>>()?;
        let inputs = arrays
            .iter()
            .map(|a| as_string_array(a))
            .collect::<DfResult<Vec<_>>>()?;
        let mut values = Vec::with_capacity(args.number_rows);
        // Finish the current wave even on error so its reported usage is
        // included. Do not launch the next wave on a failed statement.
        for start in (0..args.number_rows).step_by(8) {
            let rows = start..(start + 8).min(args.number_rows);
            for item in join_all(rows.map(|i| self.row(&run, &inputs, i))).await {
                values.push(item?);
            }
        }
        if self.name() == "ai_sentiment" {
            let scores = values
                .iter()
                .map(|v| {
                    v.as_ref()
                        .map(|s| {
                            s.trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|x| (-1.0..=1.0).contains(x))
                                .ok_or_else(|| error("ai_sentiment expected a number from -1 to 1"))
                        })
                        .transpose()
                })
                .collect::<DfResult<Vec<_>>>()?;
            Ok(ColumnarValue::Array(Arc::new(Float64Array::from(scores))))
        } else {
            Ok(ColumnarValue::Array(Arc::new(StringArray::from(values))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_provider_time_stops_new_calls_even_during_an_inflight_wave() {
        let mut budget = Budget::default();
        budget.reserve().unwrap();
        budget.reserve().unwrap();
        budget.since = Some(Instant::now() - Duration::from_secs(61));
        budget.complete(Ok(Tokens::default()));
        assert!(budget
            .reserve()
            .unwrap_err()
            .to_string()
            .contains(TIME_LIMIT));
        budget.complete(Ok(Tokens::default()));
        assert!(budget
            .reserve()
            .unwrap_err()
            .to_string()
            .contains(TIME_LIMIT));
        assert_eq!(budget.calls, 2);
    }
}
