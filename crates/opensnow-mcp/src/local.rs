//! Local mode: the same engine, catalog, and SQL guard as hosted,
//! embedded in one process with no account, no credentials, and no
//! Postgres. State lives under one directory: a SQLite catalog file
//! and a local warehouse. Reopening the directory reopens the database.

use std::sync::Arc;

use iceberg::NamespaceIdent;
use iceberg_datafusion::IcebergCatalogProvider;
use opensnow_control::{WarehouseSizing, service::guard_sql_with_attaches, attaches::{Registry, Action}, uses_storage_writer, Access, CostRecord, Definition, MetricRef, QueryResult};
use opensnow_control::definitions::resolve_metrics;
use opensnow_control::ai::{self, AiRuntime, AiStore};
use opensnow_engine::{EngineService, ResourceGroup, TenantCostSummary};
use opensnow_storage::{CatalogConfig, StorageCatalog};
use tokio::sync::Mutex;

pub const LOCAL_TENANT: &str = "local";
pub const LOCAL_NAMESPACE: &str = "local";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

struct LocalEngine {
    service: EngineService,
    shares: Registry,
    ai: Arc<AiRuntime>,
    ai_usage: std::collections::HashMap<u64, opensnow_control::ai::AiUsage>,
    refs: std::collections::HashMap<u64, Vec<MetricRef>>,
}

pub struct LocalDb {
    engine: Mutex<LocalEngine>,
    storage: Arc<StorageCatalog>,
    pub(crate) metadata: sqlx::SqlitePool,
    pub root: std::path::PathBuf,
}

impl LocalDb {
    pub async fn open(root: impl Into<std::path::PathBuf>, cost_cap_units: Option<u64>) -> Result<Self, BoxError> {
        Self::open_with_sizing(root, cost_cap_units, None).await
    }

    pub async fn open_with_sizing(root: impl Into<std::path::PathBuf>, cost_cap_units: Option<u64>,
        sizing: Option<WarehouseSizing>) -> Result<Self, BoxError> {
        let group = WarehouseSizing::resource_group(sizing, cost_cap_units);
        group.validate()?;
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        let storage = Arc::new(
            CatalogConfig::sqlite("opensnow-local", root.join("catalog.db"), root.join("warehouse"))?
                .connect().await?,
        );
        let namespace = NamespaceIdent::new(LOCAL_NAMESPACE.into());
        if storage.create_namespace(&namespace).await.is_err() {
            // Reopening an existing database lands here. Confirm the
            // namespace is really there; any other failure propagates
            // as the list error instead of being hidden.
            let namespaces = storage.catalog.list_namespaces(None).await.map_err(|e| -> BoxError { Box::new(e) })?;
            if !namespaces.iter().any(|n| n.to_string() == LOCAL_NAMESPACE) {
                return Err("local namespace missing after create failure".into());
            }
        }
        let mut engine = EngineService::new();
        engine.register_tenant(LOCAL_TENANT, group)?;
        let provider = IcebergCatalogProvider::try_new(storage.catalog.clone()).await.map_err(|e| -> BoxError { Box::new(e) })?;
        engine.context(LOCAL_TENANT)?.register_catalog("ice", Arc::new(provider));
        let metadata = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(root.join("catalog.db")),
        ).await?;
        sqlx::raw_sql(
            "CREATE TABLE IF NOT EXISTS opensnow_worksheets (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, sql_text TEXT NOT NULL, chart_spec TEXT, latest_tile_result TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS opensnow_ai_providers (
                id TEXT PRIMARY KEY CHECK (id = 'local'),
                name TEXT NOT NULL, base_url TEXT NOT NULL, model TEXT NOT NULL,
                credential TEXT NOT NULL, monthly_token_cap INTEGER CHECK (monthly_token_cap > 0),
                enabled BOOLEAN NOT NULL DEFAULT false,
                last_error TEXT, last_error_at TEXT,
                usage_month TEXT, month_tokens INTEGER NOT NULL DEFAULT 0,
                month_calls INTEGER NOT NULL DEFAULT 0, month_statements INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS opensnow_catalog_attaches (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL UNIQUE, catalog_url TEXT NOT NULL, warehouse TEXT NOT NULL,
                 auth_mode TEXT NOT NULL, secret TEXT NOT NULL, scope TEXT NOT NULL,
                 expires_at TEXT, status TEXT NOT NULL DEFAULT 'active', last_error TEXT,
                 last_refresh_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS opensnow_definitions (
                id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE,
                kind TEXT NOT NULL CHECK (kind IN ('metric','term')),
                definition_text TEXT NOT NULL, meaning TEXT NOT NULL, sql_text TEXT,
                status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft','governed')),
                version INTEGER NOT NULL DEFAULT 1, certified_at TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS opensnow_dashboards (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, worksheet_ids TEXT NOT NULL,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );",
        ).execute(&metadata).await?;
        let ai = Arc::new(AiRuntime::default());
        AiStore::Local(metadata.clone()).restore(&ai).await?;
        ai.register(engine.context(LOCAL_TENANT)?);
        let shares = Registry::local(metadata.clone(), engine.context(LOCAL_TENANT)?).await?;
        Ok(Self { engine: Mutex::new(LocalEngine { shares, ai, service: engine, ai_usage: Default::default(), refs: Default::default() }), storage, metadata, root })
    }

    pub async fn resource_group(&self) -> Result<ResourceGroup, BoxError> {
        Ok(self.engine.lock().await.service.resource_group(LOCAL_TENANT)?.clone())
    }

    /// Runs one statement through the hosted guard, so table names are
    /// qualified and statement rules match the authenticated path.
    pub async fn execute(&self, sql: &str) -> Result<QueryResult, BoxError> {
        let (expanded, definitions) = resolve_metrics(sql, self.list_definitions()).await?;
        let mut state = self.engine.lock().await;
        let ai = if ai::check_sql(&expanded)? {
            Some(AiStore::Local(self.metadata.clone()).admit(&state.ai).await?)
        } else { None };
        let (rewritten, _, shared) = guard_sql_with_attaches(LOCAL_NAMESPACE, &expanded, &state.shares.names().await?)?;
        let engine = &state.service;
        let mut receipt = None;
        let result = if uses_storage_writer(&rewritten)? {
            engine.execute_mutation_with_record(LOCAL_TENANT, &rewritten, async {
                self.storage.refresh().await?;
                let provider = IcebergCatalogProvider::try_new(self.storage.catalog.clone()).await?;
                self.storage.execute(&rewritten).await?;
                engine.context(LOCAL_TENANT)?.register_catalog("ice", Arc::new(provider));
                Ok(())
            }, &mut receipt).await
        } else {
            engine.execute_with_record(LOCAL_TENANT, &rewritten, &mut receipt).await
        };
        if !shared.is_empty() && receipt.is_none() && matches!(result, Err(opensnow_engine::EngineError::CostCapExceeded)) {
            receipt = Some(engine.record_cap_refusal(LOCAL_TENANT, &rewritten)?);
        }
        let usage = ai.and_then(ai::Statement::finish);
        let status = if let (Some(record), Some(ai)) = (&receipt, &usage) {
            state.ai_usage.insert(record.seq, ai.usage.clone());
            AiStore::Local(self.metadata.clone()).record_outcome(ai, record.started_at_unix_ms).await
        } else { Ok(()) };
        if let Some(record) = receipt.filter(|_| !definitions.is_empty()) {
            state.refs.insert(record.seq, definitions.iter().map(Definition::reference).collect());
        }
        if !shared.is_empty() && matches!(result, Err(ref e) if !matches!(e, opensnow_engine::EngineError::CostCapExceeded)) {
            state.shares.check_access(&shared).await?;
        }
        let result = result?;
        status?;
        Ok(QueryResult::new(result, definitions, usage.map(|r| r.usage)))
    }

    pub fn classify(&self, sql: &str) -> Result<Access, BoxError> {
        Ok(opensnow_control::service::classify_sql(sql)?)
    }

    pub async fn ai_provider(&self, action: ai::Action<'_>) -> Result<serde_json::Value, BoxError> {
        let state = self.engine.lock().await;
        Ok(AiStore::Local(self.metadata.clone()).manage(action, "", &state.ai).await?)
    }

    pub async fn catalogs(&self, action: Action) -> Result<serde_json::Value, BoxError> {
        let mut state = self.engine.lock().await;
        let LocalEngine { shares, service, .. } = &mut *state;
        Ok(shares.apply(service.context(LOCAL_TENANT)?, LOCAL_NAMESPACE, "", action).await?)
    }

    pub async fn list_tables(&self) -> Result<Vec<String>, BoxError> {
        let namespace = NamespaceIdent::new(LOCAL_NAMESPACE.into());
        let idents = self.storage.catalog.list_tables(&namespace).await.map_err(|e| -> BoxError { Box::new(e) })?;
        let mut names: Vec<String> = idents.iter().map(|t| t.name().to_string()).collect();
        names.extend(self.engine.lock().await.shares.tables());
        names.sort();
        Ok(names)
    }

    pub async fn describe_table(&self, table: &str) -> Result<Vec<(String, String)>, BoxError> {
        Ok(self.table_detail(table).await?.0)
    }

    pub async fn table_detail(&self, table: &str) -> Result<(Vec<(String, String)>, Option<i64>), BoxError> {
        let loaded = if table.contains('.') {
            self.engine.lock().await.shares.describe(table).await?
        } else {
            if !opensnow_control::attaches::valid_table(table) {
                return Err("bad table name".into());
            }
            let ident = iceberg::TableIdent::new(NamespaceIdent::new(LOCAL_NAMESPACE.into()), table.into());
            self.storage.catalog.load_table(&ident).await.map_err(|e| -> BoxError { Box::new(e) })?
        };
        let schema = loaded.metadata().current_schema();
        Ok((schema.as_struct().fields().iter().map(|f| (f.name.clone(), type_name(&f.field_type))).collect(), loaded.metadata().current_snapshot_id()))
    }

    pub async fn cost_records(&self) -> Result<Vec<CostRecord>, BoxError> {
        let engine = self.engine.lock().await;
        Ok(engine.service.cost_records(LOCAL_TENANT)?.into_iter().map(|record| CostRecord {
            ai_usage: engine.ai_usage.get(&record.seq).cloned(),
            metric_refs: engine.refs.get(&record.seq).cloned().unwrap_or_default(), record,
        }).collect())
    }

    pub async fn cost_summary(&self) -> Result<TenantCostSummary, BoxError> {
        let engine = self.engine.lock().await;
        Ok(engine.service.cost_summary(LOCAL_TENANT)?)
    }
}

fn type_name(t: &iceberg::spec::Type) -> String {
    use iceberg::spec::{PrimitiveType, Type};
    match t {
        Type::Primitive(p) => match p {
            PrimitiveType::Boolean => "BOOLEAN".into(),
            PrimitiveType::Int => "INT".into(),
            PrimitiveType::Long => "BIGINT".into(),
            PrimitiveType::Float => "FLOAT".into(),
            PrimitiveType::Double => "DOUBLE".into(),
            PrimitiveType::String => "VARCHAR".into(),
            PrimitiveType::Date => "DATE".into(),
            PrimitiveType::Timestamp => "TIMESTAMP".into(),
            PrimitiveType::Timestamptz => "TIMESTAMP WITH TIME ZONE".into(),
            PrimitiveType::Binary => "BINARY".into(),
            PrimitiveType::Uuid => "UUID".into(),
            other => format!("{other}"),
        },
        other => format!("{other}"),
    }
}
