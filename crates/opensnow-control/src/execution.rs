//! Attach definition provenance to engine outputs without changing engine
//! execution, admission, or accounting.
use arrow::{datatypes::SchemaRef, record_batch::RecordBatch};
use opensnow_engine::QueryOutcome;

use crate::{Definition, MetricRef};

#[derive(Debug)]
pub struct QueryResult {
    pub batches: Vec<RecordBatch>,
    pub schema: Option<SchemaRef>,
    pub rows_affected: Option<u64>,
    pub outcome: QueryOutcome,
    pub definitions_used: Vec<MetricRef>,
    /// In-flight worksheet detail only. History stores the references.
    pub definitions: Vec<Definition>,
}

impl QueryResult {
    pub fn new(result: opensnow_engine::QueryResult, definitions: Vec<Definition>) -> Self {
        Self {
            batches: result.batches,
            schema: result.schema,
            rows_affected: result.rows_affected,
            outcome: result.outcome,
            definitions_used: definitions.iter().map(Definition::reference).collect(),
            definitions,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CostRecord {
    pub record: opensnow_engine::CostRecord,
    pub metric_refs: Vec<MetricRef>,
}

impl std::ops::Deref for CostRecord {
    type Target = opensnow_engine::CostRecord;

    fn deref(&self) -> &Self::Target {
        &self.record
    }
}
