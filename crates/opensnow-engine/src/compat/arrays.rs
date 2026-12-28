use std::sync::Arc;

use datafusion::{
    arrow::{
        array::{Int64Array, UInt64Array},
        datatypes::DataType,
    },
    common::cast::{as_int64_array, as_uint64_array},
    error::Result,
    functions::utils::make_scalar_function,
    functions_nested::{
        extract::array_slice_udf, position::array_position_udf, remove::array_remove_all_udf,
    },
    logical_expr::{
        ColumnarValue, ScalarFunctionArgs, ScalarUDFImpl, Signature, Volatility::Immutable,
    },
    prelude::SessionContext,
};

pub(super) fn register(ctx: &SessionContext) {
    ctx.register_udf(
        array_remove_all_udf()
            .as_ref()
            .clone()
            .with_aliases(["array_remove"]),
    );
    ctx.register_udf(Slice(array_slice_udf().signature().clone()).into());
    ctx.register_udf(
        Position(Signature::one_of(
            vec![
                Signature::array_and_element_and_optional_index(Immutable).type_signature,
                Signature::element_and_array(Immutable).type_signature,
            ],
            Immutable,
        ))
        .into(),
    );
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct Position(Signature);

impl ScalarUDFImpl for Position {
    fn name(&self) -> &str {
        "array_position"
    }
    fn signature(&self) -> &Signature {
        &self.0
    }
    fn return_type(&self, _: &[DataType]) -> Result<DataType> {
        Ok(DataType::UInt64)
    }

    fn invoke_with_args(&self, mut args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        // Preserve the Postgres three-argument overload with its start index.
        if args.args.len() == 3 {
            return array_position_udf().invoke_with_args(args);
        }
        // Accept both Snowflake's value-first spelling and the audit's array-first call.
        if !args.args[0].data_type().is_list() {
            args.args.swap(0, 1);
            args.arg_fields.swap(0, 1);
        }
        // Arrow needs a typed needle for the null-safe comparison.
        if args.args[1].data_type() == DataType::Null {
            if let DataType::List(field) | DataType::LargeList(field) = args.args[0].data_type() {
                args.args[1] = args.args[1].cast_to(field.data_type(), None)?;
            }
        }
        let position = array_position_udf().invoke_with_args(args)?;
        make_scalar_function(
            |values| {
                let result: UInt64Array =
                    as_uint64_array(&values[0])?.unary(|n| n.saturating_sub(1));
                Ok(Arc::new(result))
            },
            vec![],
        )(&[position])
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct Slice(Signature);

impl ScalarUDFImpl for Slice {
    fn name(&self) -> &str {
        "array_slice"
    }
    fn signature(&self) -> &Signature {
        &self.0
    }
    fn return_type(&self, types: &[DataType]) -> Result<DataType> {
        Ok(types[0].clone())
    }

    fn invoke_with_args(&self, mut args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        // Only the three-argument function. Bracket slices and the native
        // four-argument stride overload keep their original bounds.
        if args.args.len() == 3 {
            for i in [1, 2] {
                args.args[i] = make_scalar_function(
                    |values| {
                        let bounds: Int64Array =
                            as_int64_array(&values[0])?.unary(|n| match (i, n) {
                                (1, 0..) => n.saturating_add(1),
                                (2, ..0) => n.saturating_sub(1),
                                _ => n,
                            });
                        Ok(Arc::new(bounds))
                    },
                    vec![],
                )(&args.args[i..=i])?;
            }
        }
        array_slice_udf().invoke_with_args(args)
    }
}
