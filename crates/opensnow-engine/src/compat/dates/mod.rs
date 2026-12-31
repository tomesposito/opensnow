mod calendar;

use std::sync::Arc;

use chrono::{
    format::{parse, Parsed, StrftimeItems},
    Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike,
};
use datafusion::{
    arrow::{
        array::{
            Array, ArrayRef, Date32Array, Float64Array, Int64Array, StringArray,
            Time64NanosecondArray, TimestampNanosecondArray,
        },
        datatypes::{
            DataType::{self, *},
            Field, FieldRef,
            TimeUnit::*,
        },
        temporal_conversions::time_to_time64ns,
    },
    common::{cast::*, exec_datafusion_err, exec_err, ScalarValue},
    error::Result,
    functions::{datetime, utils::make_scalar_function},
    logical_expr::{
        ColumnarValue, ReturnFieldArgs, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature,
        TypeSignature, Volatility,
    },
    prelude::SessionContext,
};

pub(super) use calendar::Unit;
use calendar::{is_month_end, months_between, weekday};

const TIMESTAMP: DataType = Timestamp(Nanosecond, None);
const TIME: DataType = Time64(Nanosecond);

pub(super) fn register(ctx: &SessionContext) {
    ctx.register_udf(udf("dateadd", &[3]).with_aliases(["timeadd", "timestampadd"]));
    ctx.register_udf(udf("datediff", &[3]).with_aliases(["timediff", "timestampdiff"]));
    ctx.register_udf(udf("add_months", &[2]));
    for name in [
        "year",
        "month",
        "day",
        "dayofmonth",
        "dayofweek",
        "dayofweekiso",
        "dayofyear",
        "week",
        "weekiso",
        "quarter",
        "yearofweek",
        "yearofweekiso",
        "hour",
        "minute",
        "second",
        "dayname",
        "monthname",
    ] {
        ctx.register_udf(udf(name, &[1]));
    }
    ctx.register_udf(udf("last_day", &[1, 2]));
    for name in ["next_day", "previous_day", "months_between"] {
        ctx.register_udf(udf(name, &[2]));
    }
    ctx.register_udf(udf("time_slice", &[3, 4]));
    ctx.register_udf(
        datetime::make_date()
            .as_ref()
            .clone()
            .with_aliases(["date_from_parts"]),
    );
    ctx.register_udf(udf("time_from_parts", &[3, 4]));
    ctx.register_udf(udf("timestamp_from_parts", &[2, 6, 7]));
}

fn udf(name: &'static str, arities: &[usize]) -> ScalarUDF {
    let signatures = arities.iter().copied().map(TypeSignature::Any).collect();
    DateFunction {
        name,
        signature: Signature::one_of(signatures, Volatility::Immutable),
    }
    .into()
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct DateFunction {
    name: &'static str,
    signature: Signature,
}

impl ScalarUDFImpl for DateFunction {
    fn name(&self) -> &str {
        self.name
    }
    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _: &[DataType]) -> Result<DataType> {
        Ok(match self.name {
            "dayname" | "monthname" => Utf8,
            "months_between" => Float64,
            "last_day" | "next_day" | "previous_day" => Date32,
            "time_from_parts" => TIME,
            "timestamp_from_parts" => TIMESTAMP,
            "dateadd" | "add_months" | "time_slice" => TIMESTAMP,
            _ => Int64,
        })
    }

    fn return_field_from_args(&self, args: ReturnFieldArgs) -> Result<FieldRef> {
        let literal = |i: usize| {
            args.scalar_arguments[i]
                .and_then(ScalarValue::try_as_str)
                .flatten()
        };
        let mut ty = self.return_type(&[])?;
        if matches!(self.name, "dateadd" | "add_months" | "time_slice") {
            let i = if self.name == "dateadd" { 2 } else { 0 };
            let unit = if i == 2 {
                literal(0).and_then(Unit::parse)
            } else {
                Some(Unit::Day)
            };
            let input = args.arg_fields[i].data_type();
            // Preserve the temporal kind. A string column can contain timestamps,
            // so infer a narrower result only for a known literal.
            let kind = match input {
                Date32 | Date64 => Date32,
                Time32(_) | Time64(_) => TIME,
                _ if input.is_string() => match literal(i) {
                    Some(s) if s.parse::<NaiveDate>().is_ok() => Date32,
                    Some(s) if s.parse::<NaiveTime>().is_ok() => TIME,
                    _ => TIMESTAMP,
                },
                _ => TIMESTAMP,
            };
            ty = if kind == Date32 && unit.is_none_or(Unit::subday) {
                TIMESTAMP
            } else {
                kind
            };
        }
        Ok(Arc::new(Field::new(self.name, ty, true)))
    }

    fn invoke_with_args(&self, mut args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        // An Arrow NullArray has no physical validity bitmap, so is_null(row)
        // alone cannot detect an untyped SQL NULL.
        if args.args.iter().any(|a| a.data_type().is_null()) {
            return Ok(ColumnarValue::Scalar(ScalarValue::try_from(
                args.return_type(),
            )?));
        }
        let count = args.args.len();
        for (i, arg) in args.args.iter_mut().enumerate() {
            let ty = match (self.name, i) {
                ("time_from_parts", _) => Int64,
                ("timestamp_from_parts", _) if count > 2 => Int64,
                ("time_slice", 1) if !arg.data_type().is_integer() => {
                    return exec_err!("TIME_SLICE requires an integer width");
                }
                ("dateadd" | "time_slice", 1) => Int64,
                ("add_months", 1) => Float64,
                _ if arg.data_type().is_string() => Utf8,
                _ if matches!(arg.data_type(), Time32(_) | Time64(_)) => TIME,
                _ => continue,
            };
            *arg = arg.cast_to(&ty, None)?;
        }
        make_scalar_function(|arrays| self.evaluate(arrays, args.return_type()), vec![])(&args.args)
    }
}

// Skip null rows before reading any value, including optional arguments.
fn rows<T>(args: &[ArrayRef], f: impl Fn(usize) -> Result<T>) -> Result<Vec<Option<T>>> {
    (0..args[0].len())
        .map(|row| {
            if args.iter().any(|a| a.is_null(row)) {
                Ok(None)
            } else {
                f(row).map(Some)
            }
        })
        .collect()
}

fn temporal(a: &ArrayRef, row: usize, allow_time: bool) -> Result<NaiveDateTime> {
    let time = |t| NaiveDate::default().and_time(t);
    let value = match a.data_type() {
        Date32 => as_date32_array(a)?.value_as_datetime(row),
        Date64 => as_date64_array(a)?.value_as_datetime(row),
        Time64(Nanosecond) if allow_time => {
            as_time64_nanosecond_array(a)?.value_as_time(row).map(time)
        }
        Timestamp(Second, None) => as_timestamp_second_array(a)?.value_as_datetime(row),
        Timestamp(Millisecond, None) => as_timestamp_millisecond_array(a)?.value_as_datetime(row),
        Timestamp(Microsecond, None) => as_timestamp_microsecond_array(a)?.value_as_datetime(row),
        Timestamp(Nanosecond, None) => as_timestamp_nanosecond_array(a)?.value_as_datetime(row),
        Utf8 => {
            let s = as_string_array(a)?.value(row);
            s.parse::<NaiveDate>()
                .map(NaiveDateTime::from)
                .ok()
                .or_else(|| s.parse::<NaiveDateTime>().ok())
                .or_else(|| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").ok())
                .or_else(|| {
                    if allow_time {
                        s.parse::<NaiveTime>().ok().map(time)
                    } else {
                        None
                    }
                })
        }
        other => return exec_err!("Unsupported date or time type: {other}"),
    };
    value.ok_or_else(|| exec_datafusion_err!("Invalid date or time"))
}

fn unit(a: &ArrayRef, row: usize) -> Result<Unit> {
    let part = as_string_array(a)?.value(row);
    Unit::parse(part).ok_or_else(|| exec_datafusion_err!("Unsupported date or time unit: {part}"))
}

fn date_days(t: NaiveDateTime) -> i32 {
    // Chrono's entire date range fits in Arrow Date32.
    Unit::Day.index(t) as i32
}

// DataFusion falls back to the date alone when a format omits minutes,
// losing a supplied hour. Fill only the missing clock fields for Snowflake
// models. Native strftime input continues through DataFusion unchanged.
pub(super) fn timestamp(value: &ColumnarValue, format: Option<&str>) -> Result<ColumnarValue> {
    let input = if format.is_some() {
        value.cast_to(&Utf8, None)?
    } else {
        value.clone()
    };
    make_scalar_function(
        |args| {
            output(args, &TIMESTAMP, |r| {
                let Some(format) = format else {
                    return temporal(&args[0], r, false);
                };
                let s = as_string_array(&args[0])?.value(r);
                let mut parts = Parsed::new();
                let invalid = |_| exec_datafusion_err!("Invalid timestamp for format {format}");
                parse(&mut parts, s, StrftimeItems::new(format)).map_err(invalid)?;
                if parts.hour_mod_12().is_none() {
                    parts.set_hour(0).map_err(invalid)?;
                }
                if parts.minute().is_none() {
                    parts.set_minute(0).map_err(invalid)?;
                }
                parts.to_naive_datetime_with_offset(0).map_err(invalid)
            })
        },
        vec![],
    )(&[input])
}

fn output(
    args: &[ArrayRef],
    ty: &DataType,
    f: impl Fn(usize) -> Result<NaiveDateTime>,
) -> Result<ArrayRef> {
    Ok(match ty {
        Date32 => Arc::new(Date32Array::from(rows(args, |r| f(r).map(date_days))?)),
        Time64(_) => Arc::new(Time64NanosecondArray::from(rows(args, |r| {
            Ok(time_to_time64ns(f(r)?.time()))
        })?)),
        _ => Arc::new(TimestampNanosecondArray::from(rows(args, |r| {
            f(r)?
                .and_utc()
                .timestamp_nanos_opt()
                .ok_or_else(|| exec_datafusion_err!("Timestamp out of range"))
        })?)),
    })
}

impl DateFunction {
    fn evaluate(&self, args: &[ArrayRef], ty: &DataType) -> Result<ArrayRef> {
        match self.name {
            "dateadd" => output(args, ty, |r| {
                let part = unit(&args[0], r)?;
                let n = as_int64_array(&args[1])?.value(r);
                let t = temporal(&args[2], r, part.subday())?;
                part.add(t, n)
                    .ok_or_else(|| exec_datafusion_err!("DATEADD result out of range"))
            }),
            "datediff" => Ok(Arc::new(Int64Array::from(rows(args, |r| {
                let part = unit(&args[0], r)?;
                let a = temporal(&args[1], r, part.subday())?;
                let b = temporal(&args[2], r, part.subday())?;
                Ok(part.index(b) - part.index(a))
            })?))),
            "add_months" => output(args, ty, |r| {
                let t = temporal(&args[0], r, false)?;
                let n = as_float64_array(&args[1])?.value(r).round();
                if !n.is_finite() {
                    return exec_err!("Invalid month count");
                }
                let shifted = Unit::Month
                    .add(t, n as i64)
                    .ok_or_else(|| exec_datafusion_err!("ADD_MONTHS result out of range"))?;
                if is_month_end(t) {
                    Ok(Unit::Month.last_day(shifted)?.and_time(t.time()))
                } else {
                    Ok(shifted)
                }
            }),
            "time_slice" => output(args, ty, |r| {
                let t = temporal(&args[0], r, false)?;
                let width = as_int64_array(&args[1])?.value(r);
                let part = unit(&args[2], r)?;
                if *ty == Date32 && part.subday() {
                    return exec_err!("TIME_SLICE on a date requires day or larger");
                }
                let end = if let Some(a) = args.get(3) {
                    match as_string_array(a)?.value(r).to_ascii_lowercase().as_str() {
                        "start" => false,
                        "end" => true,
                        _ => return exec_err!("TIME_SLICE requires START or END"),
                    }
                } else {
                    false
                };
                part.slice(t, width, end)
            }),
            "last_day" => output(args, ty, |r| {
                let t = temporal(&args[0], r, false)?;
                let part = args
                    .get(1)
                    .map(|a| unit(a, r))
                    .transpose()?
                    .unwrap_or(Unit::Month);
                Ok(part.last_day(t)?.into())
            }),
            "next_day" | "previous_day" => output(args, ty, |r| {
                let t = temporal(&args[0], r, false)?;
                let day = as_string_array(&args[1])?.value(r);
                Ok(weekday(t.date(), day, self.name == "next_day")?.into())
            }),
            "months_between" => Ok(Arc::new(Float64Array::from(rows(args, |r| {
                Ok(months_between(
                    temporal(&args[0], r, false)?,
                    temporal(&args[1], r, false)?,
                ))
            })?))),
            "dayname" | "monthname" => Ok(Arc::new(StringArray::from(rows(args, |r| {
                let t = temporal(&args[0], r, false)?;
                Ok(if self.name == "dayname" {
                    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                        [t.weekday().num_days_from_monday() as usize]
                } else {
                    [
                        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
                        "Nov", "Dec",
                    ][t.month0() as usize]
                })
            })?))),
            "time_from_parts" | "timestamp_from_parts" => output(args, ty, |r| from_parts(args, r)),
            name => Ok(Arc::new(Int64Array::from(rows(args, |r| {
                let t = temporal(&args[0], r, matches!(name, "hour" | "minute" | "second"))?;
                Ok(match name {
                    "year" => i64::from(t.year()),
                    "month" => t.month().into(),
                    "day" | "dayofmonth" => t.day().into(),
                    "dayofweek" => t.weekday().num_days_from_sunday().into(),
                    "dayofweekiso" => t.weekday().number_from_monday().into(),
                    "dayofyear" => t.ordinal().into(),
                    "week" | "weekiso" => t.iso_week().week().into(),
                    "yearofweek" | "yearofweekiso" => t.iso_week().year().into(),
                    "quarter" => t.quarter().into(),
                    "hour" => t.hour().into(),
                    "minute" => t.minute().into(),
                    "second" => t.second().into(),
                    _ => return exec_err!("Unknown date part {name}"),
                })
            })?))),
        }
    }
}

fn from_parts(args: &[ArrayRef], r: usize) -> Result<NaiveDateTime> {
    if args.len() == 2 {
        let date = temporal(&args[0], r, false)?.date();
        return Ok(date.and_time(temporal(&args[1], r, true)?.time()));
    }
    let part = |i: usize| -> Result<u32> {
        u32::try_from(as_int64_array(&args[i])?.value(r))
            .map_err(|_| exec_datafusion_err!("Invalid date or time part"))
    };
    let (date, offset) = if args.len() >= 6 {
        let year = i32::try_from(as_int64_array(&args[0])?.value(r))
            .map_err(|_| exec_datafusion_err!("Invalid year"))?;
        let date = NaiveDate::from_ymd_opt(year, part(1)?, part(2)?)
            .ok_or_else(|| exec_datafusion_err!("Invalid date parts"))?;
        (date, 3)
    } else {
        (NaiveDate::default(), 0)
    };
    let nanos = if args.len() == offset + 4 {
        part(offset + 3)?
    } else {
        0
    };
    if nanos >= 1_000_000_000 {
        return exec_err!("Invalid nanoseconds");
    }
    date.and_hms_nano_opt(part(offset)?, part(offset + 1)?, part(offset + 2)?, nanos)
        .ok_or_else(|| exec_datafusion_err!("Invalid time parts"))
}
