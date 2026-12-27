//! Tenant-local REST catalogs. Only the read facade holds a live client.
mod storage;

use crate::{
    attach_store::{AttachStore, Change},
    service::valid_ident,
    ControlError, Result,
};
use datafusion::{
    catalog::{
        CatalogProvider, MemoryCatalogProvider, MemoryCatalogProviderList, SchemaProvider,
        TableProvider,
    },
    error::DataFusionError,
    prelude::SessionContext,
};
use iceberg::{table::Table, Catalog, CatalogBuilder, NamespaceIdent, TableIdent};
use iceberg_catalog_rest::{OAuth2Manager, RestCatalogBuilder};
use iceberg_datafusion::IcebergStaticTableProvider;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[derive(Deserialize)]
pub struct Attach {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) warehouse: String,
    pub(crate) secret: String,
    #[serde(default = "credential")]
    pub(crate) auth_mode: String,
    #[serde(default = "scope")]
    pub(crate) scope: String,
    pub(crate) expires_at: Option<String>,
}
fn credential() -> String {
    "credential".into()
}
fn scope() -> String {
    "session:role:external".into()
}
#[derive(Serialize)]
pub struct Summary {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) warehouse: String,
    pub(crate) auth_mode: String,
    pub(crate) status: String,
    pub(crate) expires_at: Option<String>,
    pub(crate) last_refresh_at: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}
pub enum Action {
    Create(Attach),
    List,
    Detach(String),
    Refresh(String),
}
impl Action {
    pub fn create(body: &Value) -> Result<Self> {
        serde_json::from_value(body.clone())
            .map(Self::Create)
            .map_err(|_| invalid())
    }
}
fn invalid() -> ControlError {
    ControlError::InvalidInput("check the catalog name, address, warehouse and token".into())
}
fn remote_error(e: iceberg::Error) -> ControlError {
    // REST 0.11 exposes HTTP status as error context. Never forward its response body.
    let text = e.to_string();
    if [
        "status: 401",
        "status: 403",
        "code: 401",
        "code: 403",
        "operation: auth",
    ]
    .iter()
    .any(|marker| text.contains(marker))
    {
        ControlError::AuthFailed
    } else if e.kind() == iceberg::ErrorKind::TableNotFound {
        ControlError::NotFound
    } else {
        ControlError::InvalidInput("could not load shared catalog".into())
    }
}
pub fn discovery_name(name: &str) -> bool {
    name.split('.').count() != 2 && name.split('.').all(valid_ident)
}
pub fn valid_table(name: &str) -> bool {
    matches!(name.split('.').count(), 1 | 3) && name.split('.').all(valid_ident)
}
pub fn valid_name(namespace: &str, name: &str) -> bool {
    valid_ident(name)
        && !["ice", "metrics", namespace]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
}
struct Remote {
    client: Arc<dyn Catalog>,
    failed: AtomicBool,
}
impl Remote {
    async fn load(&self, id: &TableIdent) -> Result<Table> {
        self.client.load_table(id).await.map_err(|e| {
            let err = remote_error(e);
            if matches!(err, ControlError::AuthFailed) {
                self.failed.store(true, Ordering::Release)
            }
            err
        })
    }
}
struct SharedSchema {
    remote: Arc<Remote>,
    namespace: NamespaceIdent,
    tables: Vec<String>,
}
impl std::fmt::Debug for SharedSchema {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedSchema")
    }
}
#[async_trait::async_trait]
impl SchemaProvider for SharedSchema {
    fn table_names(&self) -> Vec<String> {
        self.tables.clone()
    }
    fn table_exist(&self, name: &str) -> bool {
        self.tables.iter().any(|s| s.eq_ignore_ascii_case(name))
    }
    async fn table(&self, name: &str) -> datafusion::error::Result<Option<Arc<dyn TableProvider>>> {
        let Some(name) = self.tables.iter().find(|s| s.eq_ignore_ascii_case(name)) else {
            return Ok(None);
        };
        let table = self
            .remote
            .load(&TableIdent::new(self.namespace.clone(), name.clone()))
            .await
            .map_err(|_| DataFusionError::Plan("table could not be loaded".into()))?;
        let provider = IcebergStaticTableProvider::try_new_from_table(table)
            .await
            .map_err(|_| DataFusionError::Plan("table could not be loaded".into()))?;
        Ok(Some(Arc::new(provider)))
    }
}
struct Entry {
    remote: Arc<Remote>,
    provider: Arc<MemoryCatalogProvider>,
    namespaces: usize,
    tables: HashMap<String, TableIdent>,
}
impl Entry {
    async fn build(a: &Attach) -> Result<Self> {
        let url = reqwest::Url::parse(&a.url).map_err(|_| invalid())?;
        let local_files = storage::loopback(&url);
        if !storage::valid_endpoint(&url, local_files)
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(a.auth_mode.as_str(), "credential" | "token")
            || a.secret.trim().is_empty()
            || a.warehouse.trim().is_empty()
        {
            return Err(invalid());
        }
        let uri = a.url.trim_end_matches('/');
        let mut props = HashMap::from([
            ("uri".into(), uri.into()),
            ("warehouse".into(), a.warehouse.clone()),
            (
                "header.X-Iceberg-Access-Delegation".into(),
                "vended-credentials".into(),
            ),
        ]);
        // REST copies catalog properties into FileIO, whose Debug output
        // includes them. Keep the secret solely in the client's auth manager.
        let auth = OAuth2Manager::new(format!("{uri}/v1/oauth/tokens"));
        let auth = if a.auth_mode == "credential" {
            props.insert("scope".into(), a.scope.clone());
            let (client, secret) = match a.secret.split_once(':') {
                Some((id, secret)) => (Some(id.to_owned()), secret),
                None => (None, a.secret.as_str()),
            };
            auth.with_credential(client, secret.to_owned())
        } else {
            auth.with_token(a.secret.clone())
        };
        let http = reqwest::Client::builder()
            .https_only(!local_files)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|_| invalid())?;
        let catalog = RestCatalogBuilder::default()
            .with_client(http)
            .with_auth_manager(auth)
            .with_storage_factory(Arc::new(storage::SharedFiles { local_files }))
            .load(&a.name, props)
            .await
            .map_err(remote_error)?;
        let remote = Arc::new(Remote {
            client: Arc::new(catalog),
            failed: AtomicBool::new(false),
        });
        let namespaces = remote
            .client
            .list_namespaces(None)
            .await
            .map_err(remote_error)?;
        let provider = Arc::new(MemoryCatalogProvider::new());
        let mut tables = HashMap::new();
        for ns in &namespaces {
            let ids = remote.client.list_tables(ns).await.map_err(remote_error)?;
            let mut names = vec![];
            for id in ids {
                if id.namespace() != ns
                    || !valid_ident(id.name())
                    || !ns.iter().all(|n| valid_ident(n))
                {
                    continue;
                }
                names.push(id.name().to_owned());
                tables.insert(format!("{}.{}.{}", a.name, ns, id.name()), id);
            }
            if ns.len() == 1 && valid_ident(&ns[0]) {
                provider
                    .register_schema(
                        &ns[0].to_ascii_lowercase(),
                        Arc::new(SharedSchema {
                            remote: remote.clone(),
                            namespace: ns.clone(),
                            tables: names,
                        }),
                    )
                    .map_err(|_| invalid())?;
            }
        }
        Ok(Self {
            remote,
            provider,
            namespaces: namespaces.len(),
            tables,
        })
    }
}

pub struct Registry {
    store: AttachStore,
    entries: HashMap<String, Entry>,
}
impl Registry {
    pub async fn local(pool: sqlx::SqlitePool, ctx: &SessionContext) -> Result<Self> {
        Self::restore(AttachStore::Local(pool), ctx).await
    }
    pub(crate) async fn restore(store: AttachStore, ctx: &SessionContext) -> Result<Self> {
        let mut registry = Self {
            store,
            entries: HashMap::new(),
        };
        for name in registry.names().await? {
            // A revoked or unavailable share must not prevent native work or detach.
            let a = registry.store.config(&name).await?;
            match Entry::build(&a).await {
                Ok(entry) => registry.install(ctx, name, entry),
                Err(ControlError::AuthFailed) => {
                    registry.store.update(&name, Change::Failed).await?
                }
                Err(_) => continue,
            }
        }
        Ok(registry)
    }
    fn install(&mut self, ctx: &SessionContext, name: String, entry: Entry) {
        ctx.register_catalog(&name, entry.provider.clone());
        self.entries.insert(name, entry);
    }
    pub async fn names(&self) -> Result<Vec<String>> {
        self.store.names().await
    }
    pub fn tables(&self) -> impl Iterator<Item = String> + '_ {
        self.entries.values().flat_map(|e| e.tables.keys().cloned())
    }
    pub async fn apply(
        &mut self,
        ctx: &SessionContext,
        namespace: &str,
        user: &str,
        action: Action,
    ) -> Result<Value> {
        let (config, creating) = match action {
            Action::List => return Ok(json!({"attaches":self.store.list().await?})),
            Action::Detach(name) => {
                let name = name.to_ascii_lowercase();
                self.store.update(&name, Change::Delete).await?;
                self.entries.remove(&name);
                // The default list exposes its map but has no deregister_catalog method.
                if let Some(list) = ctx
                    .state()
                    .catalog_list()
                    .downcast_ref::<MemoryCatalogProviderList>()
                {
                    list.catalogs.remove(&name);
                } else {
                    ctx.register_catalog(&name, Arc::new(MemoryCatalogProvider::new()));
                }
                return Ok(json!({"detached":name}));
            }
            Action::Create(mut a) => {
                if !valid_name(namespace, &a.name) {
                    return Err(ControlError::InvalidInput(
                        "invalid or reserved catalog name".into(),
                    ));
                }
                a.name.make_ascii_lowercase();
                if self.names().await?.contains(&a.name) {
                    return Err(ControlError::InvalidInput(
                        "catalog name already in use".into(),
                    ));
                }
                (a, true)
            }
            Action::Refresh(name) => (self.store.config(&name.to_ascii_lowercase()).await?, false),
        };
        let entry = match Entry::build(&config).await {
            Ok(entry) => entry,
            Err(ControlError::AuthFailed) if !creating => {
                self.store.update(&config.name, Change::Failed).await?;
                return Err(ControlError::AuthFailed);
            }
            Err(ControlError::AuthFailed) => return Err(ControlError::AuthFailed),
            Err(_) => return Err(invalid()),
        };
        if creating {
            self.store.insert(&config, user).await?
        } else {
            self.store.update(&config.name, Change::Refresh).await?
        }
        let result = json!({"attached":config.name,"namespaces":entry.namespaces,"tables":entry.tables.len()});
        self.install(ctx, config.name, entry);
        Ok(result)
    }
    pub async fn describe(&self, name: &str) -> Result<Table> {
        let (catalog, _) = name.split_once('.').ok_or(ControlError::NotFound)?;
        let entry = self.entries.get(catalog).ok_or(ControlError::NotFound)?;
        let id = entry.tables.get(name).ok_or(ControlError::NotFound)?;
        let result = entry.remote.load(id).await;
        self.check_access(&[catalog.to_owned()]).await?;
        result
    }
    pub async fn check_access(&self, referenced: &[String]) -> Result<()> {
        let mut failed = false;
        for name in referenced {
            let Some(entry) = self.entries.get(name) else {
                // The token may already have been revoked at process restart.
                failed |= self
                    .store
                    .list()
                    .await?
                    .iter()
                    .any(|a| &a.name == name && a.status == "access failed");
                continue;
            };
            if entry.remote.failed.swap(false, Ordering::AcqRel) {
                self.store.update(name, Change::Failed).await?;
                failed = true;
            }
        }
        if failed {
            Err(ControlError::AuthFailed)
        } else {
            Ok(())
        }
    }
}
