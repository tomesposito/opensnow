//! The supported format elements are listed in COMPATIBILITY-FUNCTIONS.md.
//! Reject unknown elements instead of silently printing the model itself.
use std::sync::Arc;

use datafusion::{
    arrow::{
        array::{Array, ArrayRef, StringBuilder},
        datatypes::DataType,
        util::display::{ArrayFormatter, FormatOptions},
    },
    common::{cast::as_string_array, exec_err, ScalarValue},
    error::Result,
    functions::{datetime, utils::make_scalar_function},
    logical_expr::{
        ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
    },
};

pub(super) fn udf() -> ScalarUDF {
    ToChar(Signature::any(2, Volatility::Immutable)).into()
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct ToChar(Signature);

impl ScalarUDFImpl for ToChar {
    fn name(&self) -> &str {
        "to_char"
    }
    fn signature(&self) -> &Signature {
        &self.0
    }
    fn return_type(&self, _: &[DataType]) -> Result<DataType> {
        Ok(DataType::Utf8)
    }

    fn invoke_with_args(&self, mut args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let input = args.args[0].data_type();
        let model = args.args[1].data_type();
        if input.is_null() || model.is_null() {
            return Ok(ColumnarValue::Scalar(ScalarValue::Utf8(None)));
        }
        if !model.is_string() {
            return exec_err!("TO_CHAR requires a string format model");
        }
        args.args[1] = args.args[1].cast_to(&DataType::Utf8, None)?;
        if input.is_numeric() {
            return make_scalar_function(numbers, vec![])(&args.args);
        }
        if !matches!(input, DataType::Duration(_)) {
            args.args[1] = make_scalar_function(date_models, vec![])(&args.args[1..])?;
        }
        // The native formatter uses the first argument to decide whether
        // to return a scalar, even when the format varies by row.
        if let ColumnarValue::Array(formats) = &args.args[1] {
            args.args[0] = ColumnarValue::Array(args.args[0].to_array(formats.len())?);
        }
        datetime::to_char().invoke_with_args(args)
    }
}

fn date_models(args: &[ArrayRef]) -> Result<ArrayRef> {
    let mut result = StringBuilder::new();
    for model in as_string_array(&args[0])? {
        match model {
            Some(model) => result.append_value(date_model(model, "TO_CHAR")?),
            None => result.append_null(),
        }
    }
    Ok(Arc::new(result.finish()))
}

pub(super) fn date_model(model: &str, function: &str) -> Result<String> {
    // Keep native strftime models working. Match longer tokens first.
    if model.contains('%') {
        return Ok(model.to_owned());
    }
    const TOKENS: &[(&str, &str)] = &[
        ("YYYY", "%Y"),
        ("HH24", "%H"),
        ("HH12", "%I"),
        ("MMMM", "%B"),
        ("MON", "%b"),
        ("YY", "%y"),
        ("MM", "%m"),
        ("DD", "%d"),
        ("DY", "%a"),
        ("HH", "%I"),
        ("MI", "%M"),
        ("SS", "%S"),
        ("AM", "%p"),
        ("PM", "%p"),
    ];
    let mut out = String::new();
    let mut rest = model;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            let Some((literal, tail)) = rest[1..].split_once('"') else {
                return exec_err!("Unterminated literal in {function} date model: {model}");
            };
            out.push_str(literal);
            rest = tail;
        } else if !c.is_alphabetic() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else if let Some((token, replacement)) = TOKENS.iter().find(|(token, _)| {
            rest.get(..token.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(token))
        }) {
            out.push_str(replacement);
            rest = &rest[token.len()..];
        } else {
            return exec_err!("Unsupported {function} date model: {model}");
        }
    }
    Ok(out)
}

fn numbers(args: &[ArrayRef]) -> Result<ArrayRef> {
    let options = FormatOptions::default();
    let values = ArrayFormatter::try_new(args[0].as_ref(), &options)?;
    let mut result = StringBuilder::new();
    for (row, model) in as_string_array(&args[1])?.iter().enumerate() {
        match model {
            Some(model) if args[0].is_valid(row) => {
                let value = values.value(row).to_string();
                result.append_value(number(&value, model)?);
            }
            _ => result.append_null(),
        }
    }
    Ok(Arc::new(result.finish()))
}

// Work on decimal digits so an integer or DECIMAL never passes through f64.
fn number(value: &str, model: &str) -> Result<String> {
    let mask = model
        .to_ascii_uppercase()
        .replace('G', ",")
        .replace('D', ".");
    let compact = mask.starts_with("FM");
    let mask = mask.strip_prefix("FM").unwrap_or(&mask);
    let currency = mask.starts_with('$');
    let mask = mask.strip_prefix('$').unwrap_or(mask);
    let (whole, fraction) = mask.split_once('.').unwrap_or((mask, ""));
    if whole
        .split(',')
        .any(|group| group.is_empty() || !group.bytes().all(is_digit_mask))
        || !fraction.bytes().all(is_digit_mask)
    {
        return exec_err!("Unsupported TO_CHAR numeric model: {model}");
    }
    let width = whole.bytes().filter(|&b| is_digit_mask(b)).count();
    let scale = fraction.len();
    let negative = value.starts_with('-');
    let magnitude = value.trim_start_matches('-');
    let expanded;
    let magnitude = if magnitude.contains(['e', 'E']) {
        expanded = magnitude
            .parse::<f64>()
            .map_err(|e| datafusion::error::DataFusionError::Execution(e.to_string()))?
            .to_string();
        &expanded
    } else {
        magnitude
    };
    let (integer, decimal) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    let mut digits = [integer, decimal].concat().into_bytes();
    let round_up = decimal.as_bytes().get(scale).is_some_and(|&d| d >= b'5');
    digits.resize(integer.len() + scale, b'0');
    if round_up {
        let mut carry = true;
        for d in digits.iter_mut().rev() {
            if *d < b'9' {
                *d += 1;
                carry = false;
                break;
            }
            *d = b'0';
        }
        if carry {
            digits.insert(0, b'1');
        }
    }
    let overflow = digits.len() > width + scale || !digits.iter().all(u8::is_ascii_digit);
    let mut padded = vec![b'0'; (width + scale).saturating_sub(digits.len())];
    padded.extend(digits);
    // A sign occupies one column immediately before the first printed digit.
    let mut out = String::new();
    let mut index = 0;
    let mut started = false;
    for c in whole.chars() {
        if c == ',' {
            out.push(if started { ',' } else { ' ' });
            continue;
        }
        let d = padded[index];
        index += 1;
        if !started && !overflow && d == b'0' && c == '9' && index < width {
            out.push(' ');
            continue;
        }
        if !started {
            out.push(if negative { '-' } else { ' ' });
            if currency {
                out.push('$');
            }
            started = true;
        }
        out.push(if overflow { '#' } else { char::from(d) });
    }
    if mask.contains('.') {
        out.push('.');
        let last = padded[width..].iter().rposition(|&d| d != b'0');
        for (i, c) in fraction.chars().enumerate() {
            out.push(if overflow {
                '#'
            } else if c == '9' && last.is_none_or(|n| i > n) {
                ' '
            } else {
                char::from(padded[width + i])
            });
        }
    }
    if compact {
        out.retain(|c| c != ' ');
    }
    Ok(out)
}

fn is_digit_mask(c: u8) -> bool {
    matches!(c, b'0' | b'9')
}
