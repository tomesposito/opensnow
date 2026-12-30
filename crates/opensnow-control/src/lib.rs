//! opensnow control plane: tenants, users, tokens, and authenticated
//! execution. See docs/CONTROL-PLANE.md and the issue #9 brief.

pub mod ai;
mod ai_store;
pub mod attaches;
mod attach_store;
pub mod analytics;
pub mod credentials;
mod definition_store;
pub mod definitions;
pub use definitions::{validate_definition, Definition, MetricRef};
mod execution;
pub use execution::{CostRecord, QueryResult};
pub mod service;
pub mod store;
pub mod types;

pub use service::{guard_sql, uses_storage_writer, namespace_for_tenant, Access, ControlPlane};
pub use store::ControlStore;
pub use opensnow_engine::{CostRecordKind, CostRecordStatus, MeteringRates, TenantCostSummary};
pub use types::{
    ControlError, IssuedToken, Principal, ProvisionedTenant, Result, Role,
    TableColumn, TenantRecord, TenantStatus, TokenRecord, TokenScope, UserRecord,
    WarehouseSizing, WorksheetRecord,
};
