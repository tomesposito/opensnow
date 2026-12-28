//! Issue #60. Exercise the same session and SQL path as COMPATIBILITY-FUNCTIONS.md.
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
