use iceberg::{NamespaceIdent, TableIdent};

use opensnow_storage::{CatalogConfig, StorageCatalog};
use serde_json::json;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[allow(dead_code)]
pub struct Share {
    _dir: tempfile::TempDir,
    pub storage: Arc<StorageCatalog>,
    pub url: String,
    pub nested: Arc<AtomicBool>,
    pub lists: Arc<AtomicUsize>,
    pub revoked: Arc<AtomicBool>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Share {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl Share {
    pub async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(
            CatalogConfig::sqlite(
                "fixture",
                dir.path().join("db"),
                dir.path().join("warehouse"),
            )
            .unwrap()
            .connect()
            .await
            .unwrap(),
        );
        storage
            .create_namespace(&NamespaceIdent::new("db".into()))
            .await
            .unwrap();
        storage
            .sql("create table ice.db.events (id bigint)")
            .await
            .unwrap();
        storage
            .sql("insert into ice.db.events values (1)")
            .await
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let revoked = Arc::new(AtomicBool::new(false));
        let stop = revoked.clone();
        let nested = Arc::new(AtomicBool::new(false));
        let include_nested = nested.clone();
        let lists = Arc::new(AtomicUsize::new(0));
        let calls = lists.clone();
        let source = storage.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![];
                loop {
                    let mut part = [0; 4096];
                    let n = socket.read(&mut part).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&part[..n]);
                    if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.strip_prefix("content-length: ")?.parse::<usize>().ok()
                            })
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&buf).to_lowercase();
                let path = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .split('?')
                    .next()
                    .unwrap();
                let (status, body) = if path == "/v1/oauth/tokens"
                    && request.contains("client_secret=fixture-pass")
                    && request.contains("scope=session%3arole%3aexternal")
                    && !stop.load(Ordering::SeqCst)
                {
                    (
                        "200 OK",
                        json!({"access_token":"fixture-pass","token_type":"bearer","expires_in":3600}),
                    )
                } else if stop.load(Ordering::SeqCst)
                    || !request.contains("authorization: bearer fixture-pass\r\n")
                {
                    (
                        "401 Unauthorized",
                        json!({"error":{"message":"fixture-pass","type":"Unauthorized","code":401}}),
                    )
                } else {
                    (
                        "200 OK",
                        match path {
                            "/v1/config" => json!({"defaults":{},"overrides":{}}),
                            "/v1/namespaces" => {
                                calls.fetch_add(1, Ordering::SeqCst);
                                if include_nested.load(Ordering::SeqCst) {
                                    json!({"namespaces":[["db"],["db","archive"]]})
                                } else {
                                    json!({"namespaces":[["db"]]})
                                }
                            }
                            "/v1/namespaces/db%1farchive/tables" => {
                                json!({"identifiers":[{"namespace":["db","archive"],"name":"events"}]})
                            }
                            "/v1/namespaces/db/tables" => {
                                json!({"identifiers":[{"namespace":["db"],"name":"events"}]})
                            }
                            "/v1/namespaces/db/tables/events"
                            | "/v1/namespaces/db%1farchive/tables/events" => {
                                assert!(request
                                    .contains("x-iceberg-access-delegation: vended-credentials"));
                                let table = source.catalog.load_table(&ident()).await.unwrap();
                                json!({"metadata-location":table.metadata_location(),"metadata":table.metadata(),"config":{"s3.access-key-id":"temporary","s3.secret-access-key":"key","s3.session-token":"session"}})
                            }
                            _ => panic!("unexpected path {path}"),
                        },
                    )
                };
                let body = body.to_string();
                let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        Self {
            _dir: dir,
            storage,
            url,
            nested,
            lists,
            revoked,
            server,
        }
    }
}
pub fn ident() -> TableIdent {
    TableIdent::new(NamespaceIdent::new("db".into()), "events".into())
}

impl Share {
    pub fn args(&self) -> serde_json::Value {
        json!({"name":"shared","url":self.url,"warehouse":"fixture","auth_mode":"token","secret":"fixture-pass","expires_at":"2027-01-02"})
    }
}
