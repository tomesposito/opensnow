//! Snowflake functions for opensnow sessions. Keep the parser, operators,
//! and DataFusion's own contexts (including the storage writer) unchanged.
mod arrays;
mod conversions;
mod dates;
mod session;
pub use session::QuerySession;
mod strings;
mod to_char;

use std::sync::Arc;

use datafusion::{
    arrow::{
        array::{Float64Array, Int64Array},
        datatypes::DataType::{self, Date32, Date64, Float64, Int64},
    },
    common::{cast::as_float64_array, config::ConfigOptions, tree_node::Transformed, DFSchema},
    error::Result,
    functions::utils::make_scalar_function,
    logical_expr::{
        create_udf, expr_rewriter::FunctionRewrite, ColumnarValue, ExprSchemable,
        ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
    },
    prelude::{cast, lit, Expr, SessionContext},
};
use rand::Rng;

pub(super) fn register(ctx: &mut SessionContext) -> Result<()> {
    arrays::register(ctx);
    conversions::register(ctx);
    dates::register(ctx);
    ctx.register_udf(strings::concat());
    ctx.register_udf(div0());
    ctx.register_udf(to_char::udf());
    ctx.register_udf(Random(Signature::nullary(Volatility::Volatile)).into());
    datafusion::logical_expr::registry::FunctionRegistry::register_function_rewrite(
        ctx,
        Arc::new(Functions {
            substring: strings::substring(),
            length: strings::nonnegative_length(),
        }),
    )
}

// Run before implicit type coercion (in particular DATE -> TIMESTAMP).
// SQL SUBSTRING also has a dedicated planner that bypasses the UDF registry.
#[derive(Debug)]
struct Functions {
    substring: ScalarUDF,
    length: ScalarUDF,
}

impl FunctionRewrite for Functions {
    fn name(&self) -> &str {
        "opensnow_functions"
    }

    fn rewrite(
        &self,
        expr: Expr,
        schema: &DFSchema,
        _: &ConfigOptions,
    ) -> Result<Transformed<Expr>> {
        let Expr::ScalarFunction(mut call) = expr else {
            return Ok(Transformed::no(expr));
        };
        match (call.func.name(), call.args.as_slice()) {
            ("regexp_replace", [_, _, _]) => call.args.push(lit("g")),
            ("substr", _) => return Ok(Transformed::yes(self.substring.call(call.args))),
            ("left" | "right", [_, _]) => {
                let length = call.args.pop().unwrap();
                call.args.push(self.length.call(vec![length]));
            }
            ("to_timestamp", [arg]) if matches!(arg.get_type(schema)?, Date32 | Date64) => {
                return Ok(Transformed::yes(
                    conversions::strict(call.func).call(call.args),
                ));
            }
            ("to_timestamp" | "to_date" | "to_time", [_, _]) => {
                return Ok(Transformed::yes(
                    conversions::strict(call.func).call(call.args),
                ));
            }
            ("date_part", [Expr::Literal(part, _), _])
                if part.try_as_str().flatten().is_some_and(|s| {
                    s.eq_ignore_ascii_case("epoch_second")
                        || s.eq_ignore_ascii_case("epoch_seconds")
                }) =>
            {
                call.args[0] = lit("epoch");
            }
            ("date_trunc", [_, value]) => {
                let ty = value.get_type(schema)?;
                if matches!(ty, Date32 | Date64) {
                    return Ok(Transformed::yes(cast(Expr::ScalarFunction(call), ty)));
                }
                return Ok(Transformed::no(Expr::ScalarFunction(call)));
            }
            _ => return Ok(Transformed::no(Expr::ScalarFunction(call))),
        }
        Ok(Transformed::yes(Expr::ScalarFunction(call)))
    }
}

fn div0() -> ScalarUDF {
    create_udf(
        "div0",
        vec![Float64, Float64],
        Float64,
        Volatility::Immutable,
        Arc::new(make_scalar_function(
            |args| {
                let a = as_float64_array(&args[0])?;
                let b = as_float64_array(&args[1])?;
                let quotients: Float64Array = a
                    .iter()
                    .zip(b)
                    .map(|(a, b)| {
                        let (a, b) = (a?, b?);
                        Some(if b == 0.0 { 0.0 } else { a / b })
                    })
                    .collect();
                Ok(Arc::new(quotients))
            },
            vec![],
        )),
    )
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct Random(Signature);

impl ScalarUDFImpl for Random {
    fn name(&self) -> &str {
        "random"
    }
    fn signature(&self) -> &Signature {
        &self.0
    }
    fn return_type(&self, _: &[DataType]) -> Result<DataType> {
        Ok(Int64)
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let mut values = vec![0i64; args.number_rows];
        rand::thread_rng().fill(&mut values[..]);
        Ok(ColumnarValue::Array(Arc::new(Int64Array::from(values))))
    }
}
