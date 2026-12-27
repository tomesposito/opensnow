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
    pub signed_reads: Arc<AtomicUsize>,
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
        // The resolving factory dispatches on URI scheme, including for local files.
        let location = format!("file://{}/warehouse/db", dir.path().display());
        storage
            .catalog
            .create_namespace(
                &NamespaceIdent::new("db".into()),
                [("location".into(), location)].into(),
            )
            .await
            .unwrap();
        storage.refresh().await.unwrap();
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
        let signed_reads = Arc::new(AtomicUsize::new(0));
        let reads = signed_reads.clone();
        let endpoint = url.clone();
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
                // Serve the real manifest list as a path-style S3 object. The
                // manifests and Parquet files it points to stay on local disk.
                if path.starts_with("/fixture/") {
                    assert!(request.starts_with("get "));
                    assert!(
                        request.contains("authorization: aws4-hmac-sha256 credential=temporary/")
                    );
                    assert!(request.contains("x-amz-security-token: session\r\n"));
                    assert!(!request.contains("fixture-pass"));
                    let table = source.catalog.load_table(&ident()).await.unwrap();
                    let snapshot = table
                        .metadata()
                        .snapshots()
                        .find(|s| path == format!("/fixture/{}.avro", s.snapshot_id()))
                        .unwrap();
                    let bytes = table
                        .file_io()
                        .new_input(snapshot.manifest_list())
                        .unwrap()
                        .read()
                        .await
                        .unwrap();
                    reads.fetch_add(1, Ordering::SeqCst);
                    let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                    socket.write_all(header.as_bytes()).await.unwrap();
                    socket.write_all(&bytes).await.unwrap();
                    continue;
                }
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
                    assert!(request.starts_with("get "), "unexpected catalog write");
                    (
                        "200 OK",
                        match path {
                            "/v1/config" => {
                                assert!(request.contains("/v1/config?warehouse=fixture "));
                                json!({"defaults":{},"overrides":{}})
                            }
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
                                let mut metadata = json!(table.metadata());
                                for snapshot in metadata["snapshots"].as_array_mut().unwrap() {
                                    snapshot["manifest-list"] = json!(format!(
                                        "s3://fixture/{}.avro",
                                        snapshot["snapshot-id"]
                                    ));
                                }
                                json!({
                                    "metadata-location":table.metadata_location(), "metadata":metadata,
                                    "config":{
                                        "s3.endpoint":endpoint, "s3.path-style-access":"true",
                                        "s3.region":"us-east-1", "s3.access-key-id":"temporary",
                                        "s3.secret-access-key":"key", "s3.session-token":"session",
                                        "s3.disable-config-load":"true", "s3.disable-ec2-metadata":"true"
                                    }
                                })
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
            signed_reads,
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
