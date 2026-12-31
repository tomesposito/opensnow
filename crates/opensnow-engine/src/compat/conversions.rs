//! Use the same conversion kernels for strict and error-tolerant calls.
use std::sync::Arc;

use datafusion::{
    arrow::{array::new_empty_array, datatypes::DataType},
    common::{exec_err, ScalarValue},
    error::Result,
    functions::datetime,
    logical_expr::{
        ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, TypeSignature,
        Volatility,
    },
    prelude::SessionContext,
};

use super::{dates, to_char::date_model};

pub(super) fn register(ctx: &SessionContext) {
    ctx.register_udf(datetime::to_date().as_ref().clone().with_aliases(["date"]));
    ctx.register_udf(datetime::to_time().as_ref().clone().with_aliases(["time"]));
    let timestamp = datetime::to_timestamp(&Default::default());
    ctx.register_udf(conversion("to_timestamp_ntz", timestamp.clone(), false));
    ctx.register_udf(conversion("try_to_timestamp", timestamp, true));
    ctx.register_udf(conversion("try_to_date", datetime::to_date(), true));
    ctx.register_udf(conversion("try_to_time", datetime::to_time(), true));
}

pub(super) fn strict(native: Arc<ScalarUDF>) -> ScalarUDF {
    conversion("datetime_conversion", native, false)
}

fn conversion(name: &'static str, native: Arc<ScalarUDF>, tolerant: bool) -> ScalarUDF {
    Conversion {
        name,
        native,
        tolerant,
        signature: Signature::one_of(
            vec![TypeSignature::Any(1), TypeSignature::Any(2)],
            Volatility::Immutable,
        ),
    }
    .into()
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct Conversion {
    name: &'static str,
    native: Arc<ScalarUDF>,
    tolerant: bool,
    signature: Signature,
}

impl Conversion {
    // A scalar model can be translated once and reused across the batch.
    fn convert(&self, mut args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let plain_timestamp = matches!(args.return_type(), DataType::Timestamp(_, None));
        let input = args.args[0].data_type();
        if plain_timestamp
            && args.args.len() == 1
            && matches!(input, DataType::Date32 | DataType::Date64)
        {
            return dates::timestamp(&args.args[0], None);
        }
        if let Some(ColumnarValue::Scalar(model)) = args.args.get_mut(1) {
            if model.is_null() {
                return Ok(ColumnarValue::Scalar(ScalarValue::try_from(
                    args.return_type(),
                )?));
            }
            let Some(Some(s)) = model.try_as_str() else {
                return exec_err!("{} requires a string format model", self.name);
            };
            let format = date_model(s, self.native.name())?;
            if plain_timestamp && input.is_string() && !s.contains('%') {
                return dates::timestamp(&args.args[0], Some(&format));
            }
            *model = ScalarValue::Utf8(Some(format));
        }
        self.native.invoke_with_args(args)
    }
}

impl ScalarUDFImpl for Conversion {
    fn name(&self) -> &str {
        self.name
    }
    fn signature(&self) -> &Signature {
        &self.signature
    }
    fn return_type(&self, types: &[DataType]) -> Result<DataType> {
        self.native.return_type(types)
    }
    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let null = ScalarValue::try_from(args.return_type())?;
        if !matches!(args.args.get(1), Some(ColumnarValue::Array(_))) {
            match self.convert(args.clone()) {
                Ok(value) => return Ok(value),
                Err(err) if !self.tolerant => return Err(err),
                Err(_) if matches!(args.args[0], ColumnarValue::Scalar(_)) => {
                    return Ok(ColumnarValue::Scalar(null));
                }
                Err(_) => {}
            }
        }

        // A bad input must only null its own row. Also handle models supplied
        // by a column, including TO_TIME whose kernel expects a scalar model.
        if args.number_rows == 0 {
            return Ok(ColumnarValue::Array(new_empty_array(args.return_type())));
        }
        let mut values = Vec::with_capacity(args.number_rows);
        for row in 0..args.number_rows {
            let mut single = args.clone();
            single.number_rows = 1;
            for arg in &mut single.args {
                if let ColumnarValue::Array(array) = arg {
                    *arg = ColumnarValue::Scalar(ScalarValue::try_from_array(array, row)?);
                }
            }
            let value = match self.convert(single) {
                Ok(ColumnarValue::Scalar(value)) => value,
                Ok(ColumnarValue::Array(a)) => ScalarValue::try_from_array(&a, 0)?,
                Err(_) if self.tolerant => null.clone(),
                Err(err) => return Err(err),
            };
            values.push(value);
        }
        Ok(ColumnarValue::Array(ScalarValue::iter_to_array(values)?))
    }
}
