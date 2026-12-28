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
async fn integer_division() {
    probe("7 / 2", &[Some("3.5")]).await;
}

#[tokio::test]
async fn array_subscript() {
    probe(
        "(ARRAY[10, 20, 30])[0], (ARRAY[10, 20, 30])[1]",
        &[Some("10"), Some("20")],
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
    assert_eq!(batch.column(0).null_count(), 0);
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
