use std::sync::Arc;

use datafusion::{
    arrow::{
        array::{Array, Int64Array, StringArray},
        compute::kernels::concat_elements::concat_elements_utf8_many,
        datatypes::DataType::{Int64, Utf8},
    },
    common::cast::{as_int64_array, as_string_array},
    error::Result,
    functions::utils::make_scalar_function,
    logical_expr::{
        create_udf, expr_fn::SimpleScalarUDF, ScalarUDF, Signature, TypeSignature::Exact,
        Volatility::Immutable,
    },
};

pub(super) fn concat() -> ScalarUDF {
    SimpleScalarUDF::new_with_signature(
        "concat",
        Signature::variadic(vec![Utf8], Immutable),
        Utf8,
        Arc::new(make_scalar_function(
            |args| {
                let strings = args
                    .iter()
                    .map(|a| as_string_array(a))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Arc::new(concat_elements_utf8_many(&strings)?))
            },
            vec![],
        )),
    )
    .into()
}

pub(super) fn nonnegative_length() -> ScalarUDF {
    create_udf(
        "nonnegative_length",
        vec![Int64],
        Int64,
        Immutable,
        Arc::new(make_scalar_function(
            |args| {
                let lengths: Int64Array = as_int64_array(&args[0])?.unary(|n| n.max(0));
                Ok(Arc::new(lengths))
            },
            vec![],
        )),
    )
}

pub(super) fn substring() -> ScalarUDF {
    SimpleScalarUDF::new_with_signature(
        "snowflake_substr",
        Signature::one_of(
            vec![Exact(vec![Utf8, Int64]), Exact(vec![Utf8, Int64, Int64])],
            Immutable,
        ),
        Utf8,
        Arc::new(make_scalar_function(
            |args| {
                let strings = as_string_array(&args[0])?;
                let starts = as_int64_array(&args[1])?;
                let lengths = args.get(2).map(|a| as_int64_array(a)).transpose()?;
                let result: StringArray = strings
                    .iter()
                    .zip(starts)
                    .enumerate()
                    .map(|(row, (s, start))| {
                        let len = match lengths {
                            Some(a) if a.is_null(row) => return None,
                            Some(a) => a.value(row).max(0) as usize,
                            None => usize::MAX,
                        };
                        Some(substring_chars(s?, start?, len))
                    })
                    .collect();
                Ok(Arc::new(result))
            },
            vec![],
        )),
    )
    .into()
}

// Character offsets, including for multi-byte UTF-8. Out-of-range starts
// give an empty string, and start zero is a synonym for the first character.
fn substring_chars(s: &str, start: i64, len: usize) -> &str {
    let first = if start < 0 {
        s.char_indices()
            .nth_back((start.unsigned_abs() - 1) as usize)
    } else {
        s.char_indices().nth(start.max(1) as usize - 1)
    };
    let Some((offset, _)) = first else { return "" };
    let tail = &s[offset..];
    if len >= tail.len() {
        return tail;
    }
    match tail.char_indices().nth(len) {
        Some((end, _)) => &tail[..end],
        None => tail,
    }
}
