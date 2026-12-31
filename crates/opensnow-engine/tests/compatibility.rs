//! Issues #60 and #62. Exercise the same session and SQL path as COMPATIBILITY-FUNCTIONS.md.
use datafusion::arrow::{
    array::RecordBatch, datatypes::DataType, util::display::array_value_to_string,
};
use opensnow_engine::session;

async fn query(sql: &str) -> RecordBatch {
    let batches = session()
        .unwrap()
        .sql(sql)
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    assert_eq!(batches.len(), 1, "{sql}");
    batches.into_iter().next().unwrap()
}

async fn probe(expressions: &str, expected: &[Option<&str>]) {
    let batch = query(&format!("SELECT {expressions}")).await;
    assert_eq!(batch.num_rows(), 1);
    let actual: Vec<_> = batch
        .columns()
        .iter()
        .map(|column| (!column.is_null(0)).then(|| array_value_to_string(column, 0).unwrap()))
        .collect();
    assert_eq!(
        actual.iter().map(Option::as_deref).collect::<Vec<_>>(),
        expected,
        "{expressions}"
    );
}

#[tokio::test]
async fn integer_division_pending_d02() {
    // Same SQL has incompatible meanings. Keep testing both the core
    // expression and how to obtain the Snowflake result explicitly.
    probe(
        "7 / 2 AS core, 7::DOUBLE / 2 AS fractional, -10 % 3 AS remainder",
        &[Some("3"), Some("3.5"), Some("-1")],
    )
    .await;
}

#[tokio::test]
async fn array_subscript_pending_d02() {
    probe(
        "(ARRAY[10, 20, 30])[0], (ARRAY[10, 20, 30])[1], (ARRAY[10, 20, 30])[2]",
        &[None, Some("10"), Some("20")],
    )
    .await;
}

#[tokio::test]
async fn array_position() {
    probe("ARRAY_POSITION(ARRAY[10, 20, 30], 20)", &[Some("1")]).await;
}

#[tokio::test]
async fn array_slice() {
    probe("ARRAY_SLICE(ARRAY[1, 2, 3, 4], 1, 3)", &[Some("[2, 3]")]).await;
}

#[tokio::test]
async fn array_remove() {
    probe("ARRAY_REMOVE(ARRAY[1, 2, 2, 3], 2)", &[Some("[1, 3]")]).await;
}

#[tokio::test]
async fn regexp_replace() {
    probe("REGEXP_REPLACE('abc123', '[0-9]', '#')", &[Some("abc###")]).await;
}

#[tokio::test]
async fn concat() {
    probe("CONCAT('a', NULL), 'a' || NULL", &[None, None]).await;
}

#[tokio::test]
async fn substring() {
    probe(
        "SUBSTRING('abcdef', -2) AS long_form, SUBSTR('abcdef', -2) AS short_form",
        &[Some("ef"), Some("ef")],
    )
    .await;
}

#[tokio::test]
async fn negative_length() {
    probe("LEFT('abc', -1), RIGHT('abc', -1)", &[Some(""), Some("")]).await;
}

#[tokio::test]
async fn date_trunc() {
    let batch = query("SELECT DATE_TRUNC('month', DATE '2024-03-15')").await;
    let date = batch.column(0);
    assert_eq!(date.data_type(), &DataType::Date32);
    assert_eq!(array_value_to_string(date, 0).unwrap(), "2024-03-01");
}

#[tokio::test]
async fn to_char_date() {
    probe(
        "TO_CHAR(DATE '2024-04-05', 'Mon DD, YYYY')",
        &[Some("Apr 05, 2024")],
    )
    .await;
}

#[tokio::test]
async fn to_char_number() {
    probe(
        "TO_CHAR(12, '99'), TO_CHAR(-7, 'FM99')",
        &[Some(" 12"), Some("-7")],
    )
    .await;
}

#[tokio::test]
async fn random() {
    let batch = query("SELECT RANDOM() FROM generate_series(1, 16)").await;
    assert_eq!(batch.column(0).data_type(), &DataType::Int64);
    let values = datafusion::common::cast::as_int64_array(batch.column(0)).unwrap();
    assert_eq!(values.len(), 16);
    assert_eq!(batch.column(0).null_count(), 0);
    assert!(values.values().iter().any(|&v| v != values.value(0)));
}

#[tokio::test]
async fn div0() {
    probe(
        "DIV0(10, 0), DIV0(7, 2), DIV0(1, NULL)",
        &[Some("0.0"), Some("3.5"), None],
    )
    .await;
}

#[tokio::test]
async fn w05_is_null() {
    probe("10 / NULLIF(0, 0)", &[None]).await;
}

#[tokio::test]
async fn array_bounds_and_nulls() {
    probe(
        "ARRAY_POSITION(20, ARRAY[20, 10, 20]) AS first_match,
           ARRAY_POSITION(ARRAY[1, 2], 3) AS missing,
           ARRAY_POSITION(ARRAY[1, NULL, 3], NULL) AS null_element,
           ARRAY_REMOVE(ARRAY[2, NULL, 2, 3], 2) AS keep_null,
           ARRAY_SLICE(ARRAY[1, 2, 3], 0, -1) AS skip_last,
           ARRAY_SLICE(ARRAY[1, 2, 3], -2, 6) AS last_two,
           ARRAY_SLICE(ARRAY[1, 2, 3], 2, 1) AS reversed,
           ARRAY_SLICE(ARRAY[1, 2, 3], NULL, 2) AS null_bound",
        &[
            Some("0"),
            None,
            Some("1"),
            Some("[, 3]"),
            Some("[1, 2]"),
            Some("[2, 3]"),
            Some("[]"),
            None,
        ],
    )
    .await;
}

#[tokio::test]
async fn core_overloads() {
    probe(
        "(ARRAY[1, 2, 3])[1:2] AS by_range,
           ARRAY_POSITION(ARRAY[2, 1, 2], 2, 2) AS by_start,
           REGEXP_REPLACE('aa', 'a', 'x', 'i') AS explicit_flags,
           CONCAT_WS('-', 'a', NULL, 'b') AS separated,
           SUBSTRING('abcdef' FROM 2 FOR 3) AS positive",
        &[
            Some("[1, 2]"),
            Some("3"),
            Some("xa"),
            Some("a-b"),
            Some("bcd"),
        ],
    )
    .await;
}

#[tokio::test]
async fn unicode_and_nulls() {
    probe(
        "SUBSTR('a🍊b', -2, 1) AS emoji,
           SUBSTRING('abc', -4) AS outside,
           SUBSTRING('abc', 0, 1) AS first_char,
           SUBSTR('abc', 2, -1) AS negative,
           LEFT(NULL, -1) AS missing, RIGHT('abc', NULL) AS unknown,
           LEFT('éab', 1) AS accent, RIGHT('éab', 2) AS ending,
           CONCAT('x', NULL, 'z') AS middle",
        &[
            Some("🍊"),
            Some(""),
            Some("a"),
            Some(""),
            None,
            None,
            Some("é"),
            Some("ab"),
            None,
        ],
    )
    .await;
}

#[tokio::test]
async fn timestamp_truncation_keeps_time_type() {
    let batch = query("SELECT DATE_TRUNC('hour', TIMESTAMP '2024-03-15 18:01:00')").await;
    assert!(matches!(
        batch.column(0).data_type(),
        DataType::Timestamp(..)
    ));
    assert_eq!(
        array_value_to_string(batch.column(0), 0).unwrap(),
        "2024-03-15T18:00:00"
    );
}

#[tokio::test]
async fn per_row_inputs() {
    let batch = query("SELECT n, DIV0(7, n), CONCAT('a', s), SUBSTR(s, n), LEFT(s, n), RIGHT(s, n),
        ARRAY_POSITION(ARRAY[-2, 0, 2], n), ARRAY_SLICE(ARRAY[1, 2, 3], n, 3),
        REGEXP_REPLACE(s, 'a', 'x'), DATE_TRUNC('month', d)
        FROM (VALUES (-2, 'aab', DATE '2024-03-14'), (0, NULL, NULL), (2, 'baa', DATE '2024-04-05')) AS t(n,s,d)
        ORDER BY n").await;
    assert_eq!(batch.column(9).data_type(), &DataType::Date32);
    let expected = [
        [
            "-2",
            "-3.5",
            "aaab",
            "ab",
            "",
            "",
            "0",
            "[2, 3]",
            "xxb",
            "2024-03-01",
        ],
        [
            "0",
            "0.0",
            "NULL",
            "NULL",
            "NULL",
            "NULL",
            "1",
            "[1, 2, 3]",
            "NULL",
            "NULL",
        ],
        [
            "2",
            "3.5",
            "abaa",
            "aa",
            "ba",
            "aa",
            "2",
            "[3]",
            "bxx",
            "2024-04-01",
        ],
    ];
    assert_eq!(batch.num_rows(), expected.len());
    for (row, values) in expected.iter().enumerate() {
        for (column, value) in values.iter().enumerate() {
            let a = batch.column(column);
            let actual = if a.is_null(row) {
                "NULL".to_string()
            } else {
                array_value_to_string(a, row).unwrap()
            };
            assert_eq!(&actual, value, "row {row}, column {column}");
        }
    }
}

#[tokio::test]
async fn date_and_timestamp_formats() {
    probe(
        "TO_CHAR(DATE '2024-04-05', 'YYYY-MM-DD'),
           TO_CHAR(TIMESTAMP '2024-04-05 15:06:07', 'DD/MM/YY HH24:MI:SS'),
           TO_CHAR(DATE '2024-04-05', '%Y/%m/%d'),
           TO_CHAR(NULL, 'YYYY'), TO_CHAR(DATE '2024-04-05', NULL)",
        &[
            Some("2024-04-05"),
            Some("05/04/24 15:06:07"),
            Some("2024/04/05"),
            None,
            None,
        ],
    )
    .await;
    let batch = query(
        "SELECT TO_CHAR(DATE '2024-04-05', f) FROM (VALUES ('YYYY'), ('mon'), (NULL)) AS t(f)",
    )
    .await;
    let values = datafusion::common::cast::as_string_array(batch.column(0)).unwrap();
    assert_eq!(
        values.iter().collect::<Vec<_>>(),
        vec![Some("2024"), Some("Apr"), None]
    );
}

#[tokio::test]
async fn numeric_formats() {
    probe(
        "TO_CHAR(1234.5, 'FM9,999.00'), TO_CHAR(-12.391, '$99.0'),
           TO_CHAR(3987, '$99.0'), TO_CHAR(7, '000'), TO_CHAR(0.01, 'FM0.0'),
           TO_CHAR(9.99::DECIMAL(4,2), 'FM99.0'), TO_CHAR(9007199254740993, 'FM9999999999999999'),
           TO_CHAR(CAST(NULL AS INT), '99')",
        &[
            Some("1,234.50"),
            Some("-$12.4"),
            Some(" $##.#"),
            Some(" 007"),
            Some("0.0"),
            Some("10.0"),
            Some("9007199254740993"),
            None,
        ],
    )
    .await;
}

#[tokio::test]
async fn unsupported_models_error() {
    for sql in [
        "SELECT TO_CHAR(DATE '2024-04-05', 'YYYY-Q')",
        "SELECT TO_CHAR(7, 'XXXX')",
    ] {
        let err = session()
            .unwrap()
            .sql(sql)
            .await
            .unwrap()
            .collect()
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Unsupported TO_CHAR"), "{err}");
    }
}

#[tokio::test]
async fn positions_feed_slices_and_brackets() {
    probe(
        "ARRAY_SLICE(ARRAY[1, 2, 3], -5000000000, 5000000000),
         ARRAY_SLICE(ARRAY[1, 2, 3], ARRAY_POSITION(ARRAY[1, 2, 3], 2), 3),
         (ARRAY[10, 20])[ARRAY_POSITION(20, ARRAY[10, 20]) + 1]",
        &[Some("[1, 2, 3]"), Some("[2, 3]"), Some("20")],
    )
    .await;
}

// Each spelling has its own query so one missing name cannot hide another.
macro_rules! date_probe {
    ($name:ident, $expression:literal, $expected:literal) => {
        #[tokio::test]
        async fn $name() {
            probe($expression, &[Some($expected)]).await;
        }
    };
}

date_probe!(dateadd, "DATEADD(day, 7, DATE '2024-02-23')", "2024-03-01");
date_probe!(
    quoted_dateadd,
    "DATEADD('MONTH', -1, '2024-03-31')",
    "2024-02-29"
);
date_probe!(datediff, "DATEDIFF(month, '2024-01-31', '2024-02-01')", "1");
date_probe!(timeadd, "TIMEADD(minute, -1, TIME '00:00:30')", "23:59:30");
date_probe!(
    timediff,
    "TIMEDIFF('second', TIME '00:00:01.1', TIME '00:00:00.9')",
    "-1"
);
date_probe!(
    timestampadd,
    "TIMESTAMPADD(hour, 1, TIMESTAMP '2024-01-31 23:59:00')",
    "2024-02-01T00:59:00"
);
date_probe!(
    timestampdiff,
    "TIMESTAMPDIFF(hour, TIMESTAMP '2024-01-01 10:59:59', TIMESTAMP '2024-01-01 11:00:00')",
    "1"
);
date_probe!(add_months, "ADD_MONTHS('2024-01-31', 1)", "2024-02-29");

#[tokio::test]
async fn calendar_arithmetic() {
    probe(
        "ADD_MONTHS(DATE '2024-02-29', 1), DATEADD(month, 1, DATE '2024-02-29'),
         ADD_MONTHS('2024-01-30', -1), ADD_MONTHS(TIMESTAMP '2024-04-30 15:02:03', -1),
         DATEADD(year, 1, DATE '2024-02-29'), DATEADD(quarter, 2, DATE '2023-11-30'),
         DATEADD('wk', -1, DATE '1970-01-01'), DATEADD(hour, -1, DATE '1970-01-01'),
         DATEADD(second, 2, TIME '23:59:59.5')",
        &[
            Some("2024-03-31"),
            Some("2024-03-29"),
            Some("2023-12-30"),
            Some("2024-03-31T15:02:03"),
            Some("2025-02-28"),
            Some("2024-05-30"),
            Some("1969-12-25"),
            Some("1969-12-31T23:00:00"),
            Some("00:00:01.500"),
        ],
    )
    .await;
}

#[tokio::test]
async fn counts_boundaries_in_both_directions() {
    probe(
        "DATEDIFF(year, a, b), DATEDIFF('quarter', b, a), DATEDIFF(month, a, b),
         DATEDIFF(week, a, b), DATEDIFF('day', b, a), DATEDIFF(hour, a, b),
         DATEDIFF(minute, a, b), DATEDIFF(second, a, b),
         DATEDIFF(week, '2024-01-01', '2024-01-07'),
         DATEDIFF(day, DATE '2024-02-28', DATE '2024-03-01')
         FROM (VALUES (TIMESTAMP '2023-12-31 23:59:59.999', TIMESTAMP '2024-01-01 00:00:00')) t(a,b)",
        &[Some("1"),Some("-1"),Some("1"),Some("1"),Some("-1"),Some("1"),Some("1"),Some("1"),Some("0"),Some("2")],
    ).await;
}

date_probe!(year, "YEAR(DATE '2024-03-15')", "2024");
date_probe!(month, "MONTH('2024-03-15')", "3");
date_probe!(day, "DAY(DATE '2024-03-15')", "15");
date_probe!(
    dayofmonth,
    "DAYOFMONTH(TIMESTAMP '2024-03-15 12:00:01')",
    "15"
);
date_probe!(dayofweek, "DAYOFWEEK(DATE '2024-03-17')", "0");
date_probe!(dayofweekiso, "DAYOFWEEKISO(DATE '2024-03-17')", "7");
date_probe!(dayofyear, "DAYOFYEAR(DATE '2024-03-01')", "61");
date_probe!(quarter, "QUARTER(DATE '2024-04-01')", "2");
// With WEEK_START and WEEK_OF_YEAR_POLICY at 0, week 1 contains January 4.
date_probe!(week, "WEEK(DATE '2021-01-01')", "53");
date_probe!(weekiso, "WEEKISO(DATE '2018-12-31')", "1");
date_probe!(yearofweek, "YEAROFWEEK(DATE '2021-01-01')", "2020");
date_probe!(yearofweekiso, "YEAROFWEEKISO(DATE '2018-12-31')", "2019");
date_probe!(hour, "HOUR(TIME '23:45:56')", "23");
date_probe!(minute, "MINUTE(TIMESTAMP '2024-03-15 23:45:56')", "45");
date_probe!(second, "SECOND(TIME '23:45:56.987')", "56");

date_probe!(
    date_from_parts,
    "DATE_FROM_PARTS(2024, 2, 29)",
    "2024-02-29"
);
date_probe!(time_from_parts, "TIME_FROM_PARTS(10, 30, 45)", "10:30:45");
date_probe!(
    timestamp_from_parts,
    "TIMESTAMP_FROM_PARTS(2024, 3, 15, 10, 30, 45)",
    "2024-03-15T10:30:45"
);
date_probe!(
    timestamp_from_pair,
    "TIMESTAMP_FROM_PARTS(DATE '2024-03-15', TIME_FROM_PARTS(10, 30, 45, 123))",
    "2024-03-15T10:30:45.000000123"
);

#[tokio::test]
async fn invalid_parts_and_ranges() {
    for expression in [
        "DATE_FROM_PARTS(2024, 13, 1)",
        "DATE_FROM_PARTS(2024, 1, 32)",
        "DATE_FROM_PARTS(2023, 2, 29)",
        "TIME_FROM_PARTS(24, 0, 0)",
        "TIME_FROM_PARTS(0, 0, 0, -1)",
        "TIMESTAMP_FROM_PARTS(2024, 1, 32, 0, 0, 0)",
        "TIMESTAMP_FROM_PARTS(2024, 1, 1, 0, 0, 60)",
        "TIME_SLICE(DATE '2024-01-01', 0, 'DAY')",
        "NEXT_DAY('2024-03-15', 'x')",
        "DATEADD('year', 9223372036854775807, DATE '2024-01-01')",
        "DATEADD('day', 1, TIME '01:00:00')",
    ] {
        let df = session()
            .unwrap()
            .sql(&format!("SELECT {expression}"))
            .await
            .unwrap();
        assert!(df.collect().await.is_err(), "{expression}");
    }
}

date_probe!(dayname, "DAYNAME('2024-03-15')", "Fri");
date_probe!(monthname, "MONTHNAME('2024-03-15')", "Mar");
date_probe!(
    last_day,
    "LAST_DAY(TIMESTAMP '2024-02-01 10:00:00')",
    "2024-02-29"
);
date_probe!(next_day, "NEXT_DAY('2024-03-15', 'Friday')", "2024-03-22");
date_probe!(
    previous_day,
    "PREVIOUS_DAY('2024-03-15', ' fr')",
    "2024-03-08"
);
date_probe!(
    months_between,
    "MONTHS_BETWEEN('2024-03-31', '2024-02-29')",
    "1.0"
);
date_probe!(
    time_slice,
    "TIME_SLICE(TIMESTAMP '2024-02-15 12:37:03', 15, 'MINUTE')",
    "2024-02-15T12:30:00"
);

#[tokio::test]
async fn calendar_boundaries() {
    probe(
        "LAST_DAY(d, 'week'), LAST_DAY(d, 'quarter'), LAST_DAY(d, year),
         NEXT_DAY(d, 'MO'), PREVIOUS_DAY(d, 'Tuesday'),
         MONTHS_BETWEEN(TIMESTAMP '2024-04-15 12:00:00', d),
         MONTHS_BETWEEN('2024-03-16', d) * 31,
         MONTHS_BETWEEN(d, TIMESTAMP '2024-03-16 12:00:00') * 31
         FROM (VALUES (DATE '2024-03-15')) t(d)",
        &[
            Some("2024-03-17"),
            Some("2024-03-31"),
            Some("2024-12-31"),
            Some("2024-03-18"),
            Some("2024-03-12"),
            Some("1.0"),
            Some("1.0"),
            Some("-1.5"),
        ],
    )
    .await;
    probe(
        "TIME_SLICE(DATE '2019-02-28', 4, 'MONTH', 'END'),
         TIME_SLICE(DATE '1969-12-31', 15, 'year'),
         TIME_SLICE(DATE '1970-01-11', 2, 'week'),
         TIME_SLICE(TIMESTAMP '1969-12-31 23:59:59', 7, 'minute', 'start')",
        &[
            Some("2019-05-01"),
            Some("1955-01-01"),
            Some("1969-12-29"),
            Some("1969-12-31T23:53:00"),
        ],
    )
    .await;
}

#[tokio::test]
async fn epoch_spellings_and_core_parts() {
    probe(
        "DATE_PART('epoch_seconds', ts) = DATE_PART('epoch', ts),
         DATE_PART('EPOCH_SECOND', ts) = EXTRACT(EPOCH FROM ts),
         DATE_PART('dow', DATE '2024-03-17'), EXTRACT(YEAR FROM ts)
         FROM (VALUES (TIMESTAMP '1970-01-01 00:00:01')) t(ts)",
        &[Some("true"), Some("true"), Some("0"), Some("1970")],
    )
    .await;
}

date_probe!(date_call, "DATE('2024-03-15')", "2024-03-15");
date_probe!(time_call, "TIME('10:30:00')", "10:30:00");
date_probe!(
    timestamp_model,
    "TO_TIMESTAMP('15/03/2024', 'DD/MM/YYYY')",
    "2024-03-15T00:00:00"
);
date_probe!(
    timestamp_ntz,
    "TO_TIMESTAMP_NTZ('2024-03-15 10:30:00')",
    "2024-03-15T10:30:00"
);

#[tokio::test]
async fn timestamp_models_and_core_formats() {
    probe(
        "TO_TIMESTAMP('15-Mar-2024 22:14:30', 'DD-MON-YYYY HH24:MI:SS'),
         TO_TIMESTAMP_NTZ('15/03/2024', 'DD/MM/YYYY'),
         TO_TIMESTAMP('15/03/2024', '%d/%m/%Y'), TO_TIMESTAMP(1),
         TO_DATE('2024-03-15'), TO_TIME('10:30:00')",
        &[
            Some("2024-03-15T22:14:30"),
            Some("2024-03-15T00:00:00"),
            Some("2024-03-15T00:00:00"),
            Some("1970-01-01T00:00:01"),
            Some("2024-03-15"),
            Some("10:30:00"),
        ],
    )
    .await;
}

#[tokio::test]
async fn try_to_date() {
    probe("TRY_TO_DATE('bad'), TRY_TO_DATE(NULL), TRY_TO_DATE('2024-02-29'), TRY_TO_DATE('2023-02-29')",
          &[None, None, Some("2024-02-29"), None]).await;
}

#[tokio::test]
async fn try_to_time() {
    probe(
        "TRY_TO_TIME('bad'), TRY_TO_TIME(NULL), TRY_TO_TIME('10:30:00')",
        &[None, None, Some("10:30:00")],
    )
    .await;
}

#[tokio::test]
async fn try_to_timestamp() {
    probe(
        "TRY_TO_TIMESTAMP('bad'), TRY_TO_TIMESTAMP(NULL), TRY_TO_TIMESTAMP('2024-03-15 10:30:00'),
           TRY_TO_TIMESTAMP('15/03/2024', 'DD/MM/YYYY'), TRY_TO_TIMESTAMP('oops', 'YYYY-Q')",
        &[
            None,
            None,
            Some("2024-03-15T10:30:00"),
            Some("2024-03-15T00:00:00"),
            None,
        ],
    )
    .await;
}

#[tokio::test]
async fn timezone_functions_pending_decision() {
    let ctx = session().unwrap();
    for expression in [
        "CONVERT_TIMEZONE('UTC', 'America/Denver', TIMESTAMP '2024-03-15 10:30:00')",
        "CONVERT_TIMEZONE('UTC', TIMESTAMP '2024-03-15 10:30:00')",
        "TO_TIMESTAMP_LTZ('2024-03-15 10:30:00')",
        "TO_TIMESTAMP_TZ('2024-03-15 10:30:00+01:00')",
    ] {
        let err = ctx.sql(&format!("SELECT {expression}")).await.unwrap_err();
        assert!(err.to_string().contains("Invalid function"), "{err}");
    }
}

#[tokio::test]
async fn date_columns_and_nulls() {
    let batch = query(
        "SELECT DATEADD(day, n, d), DATEDIFF(month, d, DATE '2024-03-01'),
                YEAR(d), DAYNAME(d), ADD_MONTHS(d, n), TIME_SLICE(d, n, 'month'),
                DATE_FROM_PARTS(2024, n, 1), TIME_FROM_PARTS(n, 0, 0)
         FROM (VALUES (1, DATE '2024-01-31'), (2, DATE '2024-02-29'), (NULL, NULL)) t(n,d)
         ORDER BY n NULLS LAST",
    )
    .await;
    assert_eq!(batch.column(0).data_type(), &DataType::Date32);
    assert_eq!(batch.column(1).data_type(), &DataType::Int64);
    assert_eq!(batch.column(5).data_type(), &DataType::Date32);
    for (row, values) in [
        [
            "2024-02-01",
            "2",
            "2024",
            "Wed",
            "2024-02-29",
            "2024-01-01",
            "2024-01-01",
            "01:00:00",
        ],
        [
            "2024-03-02",
            "1",
            "2024",
            "Thu",
            "2024-04-30",
            "2024-01-01",
            "2024-02-01",
            "02:00:00",
        ],
    ]
    .iter()
    .enumerate()
    {
        for (col, expected) in values.iter().enumerate() {
            assert_eq!(
                array_value_to_string(batch.column(col), row).unwrap(),
                *expected
            );
        }
    }
    assert!(batch.columns().iter().all(|a| a.is_null(2)));
}

#[tokio::test]
async fn tenant_sql_only_normalizes_unit_arguments() {
    use opensnow_engine::{EngineService, ResourceGroup};
    let mut service = EngineService::new();
    service
        .register_tenant("dates", ResourceGroup::default())
        .unwrap();
    let sql = "WITH dates AS (SELECT DATE '2024-01-31' AS day)
               SELECT DATEADD(DAY, 1, day), day, 'DATEADD(day, 1, day)' FROM dates";
    let result = service.execute("dates", sql).await.unwrap();
    let [batch] = result.batches.as_slice() else {
        panic!("expected one batch")
    };
    for (i, expected) in ["2024-02-01", "2024-01-31", "DATEADD(day, 1, day)"]
        .iter()
        .enumerate()
    {
        assert_eq!(
            array_value_to_string(batch.column(i), 0).unwrap(),
            *expected
        );
    }
    assert!(session().unwrap().sql("SELECT day").await.is_err());
}

#[tokio::test]
async fn conversions_with_mixed_rows() {
    let batch = query(
        "SELECT TRY_TO_DATE(d, f), TRY_TO_TIMESTAMP(d, f), TRY_TO_TIME(t)
         FROM (VALUES (1, '29/02/2024', 'DD/MM/YYYY', '09:02:00'),
                      (2, '31/02/2024', 'DD/MM/YYYY', 'bad'),
                      (3, '2025-01-02', '%Y-%m-%d', '23:59'),
                      (4, NULL, 'YYYY-MM-DD', NULL)) x(n,d,f,t)
         ORDER BY n",
    )
    .await;
    assert_eq!(batch.num_rows(), 4);
    for (i, (first, third)) in [
        ("2024-02-29", "2025-01-02"),
        ("2024-02-29T00:00:00", "2025-01-02T00:00:00"),
        ("09:02:00", "23:59:00"),
    ]
    .iter()
    .enumerate()
    {
        let col = batch.column(i);
        assert_eq!(array_value_to_string(col, 0).unwrap(), *first);
        assert_eq!(array_value_to_string(col, 2).unwrap(), *third);
        assert!(col.is_null(1) && col.is_null(3));
    }
    probe(
        "TRY_TO_DATE('15/03/2024', 'DD/MM/YYYY'),
           TRY_TO_TIME('08-30-45', 'HH24-MI-SS'),
           TRY_TO_TIMESTAMP('15/03/2024', NULL), TRY_TO_DATE(NULL, 'YYYY')",
        &[Some("2024-03-15"), Some("08:30:45"), None, None],
    )
    .await;
}

#[tokio::test]
async fn strict_conversions_still_error() {
    for expr in [
        "TO_DATE('bad')",
        "TO_TIME('bad')",
        "TO_TIMESTAMP('bad')",
        "TO_TIMESTAMP('31/02/2024', 'DD/MM/YYYY')",
    ] {
        let df = session()
            .unwrap()
            .sql(&format!("SELECT {expr}"))
            .await
            .unwrap();
        assert!(df.collect().await.is_err(), "{expr}");
    }
}

#[tokio::test]
async fn missing_minutes_and_typed_dates() {
    probe(
        "TO_TIMESTAMP('2024-11-11 13', 'YYYY-MM-DD HH24'),
         TRY_TO_TIMESTAMP('2024-11-11 01 PM', 'YYYY-MM-DD HH12 AM'),
         TO_TIMESTAMP_NTZ(DATE '2024-11-11'),
         TRY_TO_TIMESTAMP(DATE '1500-01-01')",
        &[
            Some("2024-11-11T13:00:00"),
            Some("2024-11-11T13:00:00"),
            Some("2024-11-11T00:00:00"),
            None,
        ],
    )
    .await;
}

#[tokio::test]
async fn slice_width_must_be_a_whole_number() {
    let df = session()
        .unwrap()
        .sql("SELECT TIME_SLICE(DATE '2024-01-01', 1.5, 'MONTH')")
        .await
        .unwrap();
    let error = df.collect().await.unwrap_err();
    assert!(error.to_string().contains("integer"), "{error}");
}

#[tokio::test]
async fn untyped_nulls_in_temporal_arguments() {
    probe(
        "DAYOFWEEK(NULL), MONTHNAME(NULL), DATEADD(day, -1, NULL),
         DATEDIFF(month, NULL, '2024-02-01'), ADD_MONTHS(NULL, 1),
         LAST_DAY('2024-03-15', NULL), NEXT_DAY(NULL, 'Fri'),
         MONTHS_BETWEEN('2024-03-01', NULL), TIME_SLICE(NULL, 10, 'minute'),
         TIMESTAMP_FROM_PARTS(NULL, TIME '10:30:00')",
        &[None; 10],
    )
    .await;
}
