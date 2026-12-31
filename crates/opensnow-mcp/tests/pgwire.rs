use std::ffi::OsString;
use std::io::{self, BufReader};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use opensnow_control::{ControlPlane, ControlStore, ProvisionedTenant};
use opensnow_mcp::pgwire::{load_tls_config, serve_pg_with_limits, PgLimits};
use opensnow_storage::CatalogConfig;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use sqlx::{ConnectOptions, PgConnection};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const LOGIN: &str = "analyst";
const PASSWORD: &str = "analyst-test-password";
const QUERY: &str = "SELECT d.name, AVG(f.amount) AS average FROM departments d
    JOIN facts f ON f.dept = d.id GROUP BY d.name ORDER BY d.name";

struct Fixture {
    plane: Arc<ControlPlane>,
    database: String,
    _temp: tempfile::TempDir,
}

async fn admin() -> Result<PgConnection, sqlx::Error> {
    sqlx::postgres::PgConnectOptions::new()
        .host("localhost")
        .port(5433)
        .username("postgres")
        .database("postgres")
        .connect()
        .await
}

impl Fixture {
    async fn start() -> TestResult<Option<Self>> {
        let mut admin = match admin().await {
            Ok(admin) => admin,
            Err(sqlx::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::NetworkUnreachable
                        | io::ErrorKind::HostUnreachable
                ) =>
            {
                println!("SKIP pgwire hosted fixture: {error}");
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let database = format!("opensnow_pgwire_{}", uuid::Uuid::now_v7().simple());
        sqlx::query(&format!("CREATE DATABASE {database}"))
            .execute(&mut admin)
            .await?;
        let uri = format!("postgres://postgres@localhost:5433/{database}");
        let store = ControlStore::new(sqlx::PgPool::connect(&uri).await?);
        store.ensure_schema().await?;
        let temp = tempfile::tempdir()?;
        let storage = CatalogConfig::postgres("pgwire-test", uri, temp.path().join("warehouse"))
            .connect()
            .await?;
        Ok(Some(Self {
            plane: Arc::new(ControlPlane::new(store, Arc::new(storage))),
            database,
            _temp: temp,
        }))
    }

    async fn tenant(&self, name: &str) -> TestResult<ProvisionedTenant> {
        Ok(self
            .plane
            .provision_tenant(name, LOGIN, PASSWORD, None, None, None)
            .await?)
    }

    async fn listener(&self, tls: Option<Arc<ServerConfig>>) -> TestResult<Listener> {
        self.listen(tls, PgLimits::default()).await
    }

    async fn limited(&self, limits: PgLimits) -> TestResult<Listener> {
        self.listen(None, limits).await
    }

    async fn listen(
        &self,
        tls: Option<Arc<ServerConfig>>,
        limits: PgLimits,
    ) -> TestResult<Listener> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        Ok(Listener {
            address,
            task: tokio::spawn(serve_pg_with_limits(
                listener,
                self.plane.clone(),
                tls,
                limits,
            )),
        })
    }

    async fn finish(self) -> TestResult {
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.database))
            .execute(&mut admin().await?)
            .await?;
        Ok(())
    }

    async fn costs(&self, tenant: &ProvisionedTenant) -> usize {
        self.plane.cost_records(&tenant.token).await.unwrap().len()
    }
}

struct Listener {
    address: std::net::SocketAddr,
    task: tokio::task::JoinHandle<io::Result<()>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Listener {
    async fn connect(&self, database: &str, password: &str) -> TestResult<Client<TcpStream>> {
        let stream = TcpStream::connect(self.address).await?;
        let mut client = Client(stream);
        let frames = client.auth(database, LOGIN, password).await?;
        assert_eq!(frames.last().unwrap().kind, b'Z', "{frames:?}");
        Ok(client)
    }
}

#[derive(Debug)]
struct Frame {
    kind: u8,
    body: Vec<u8>,
}

struct Client<T>(T);

fn push_string(out: &mut Vec<u8>, value: &str) {
    out.extend(value.as_bytes());
    out.push(0);
}

fn frame(out: &mut Vec<u8>, kind: u8, body: &[u8]) {
    out.push(kind);
    out.extend((body.len() as u32 + 4).to_be_bytes());
    out.extend(body);
}

impl<T: AsyncRead + AsyncWrite + Unpin> Client<T> {
    async fn send_startup(&mut self, body: &[u8]) -> TestResult {
        self.0.write_u32(body.len() as u32 + 4).await?;
        self.0.write_all(body).await?;
        self.0.flush().await?;
        Ok(())
    }

    async fn request(&mut self, code: u32) -> TestResult<u8> {
        self.send_startup(&code.to_be_bytes()).await?;
        Ok(self.0.read_u8().await?)
    }

    async fn receive(&mut self) -> TestResult<Frame> {
        let kind = self.0.read_u8().await?;
        let len = self.0.read_u32().await?;
        let mut body = vec![0; (len - 4) as usize];
        self.0.read_exact(&mut body).await?;
        Ok(Frame { kind, body })
    }

    async fn until(&mut self, last: u8) -> TestResult<Vec<Frame>> {
        let mut frames = Vec::new();
        loop {
            let reply =
                tokio::time::timeout(std::time::Duration::from_secs(30), self.receive()).await??;
            let done = reply.kind == last;
            if last != b'Z' {
                assert_ne!(reply.kind, b'E', "{reply:?}");
            }
            frames.push(reply);
            if done {
                return Ok(frames);
            }
        }
    }

    async fn send(&mut self, kind: u8, body: &[u8]) -> TestResult {
        let mut out = Vec::new();
        frame(&mut out, kind, body);
        self.0.write_all(&out).await?;
        self.0.flush().await?;
        Ok(())
    }

    async fn auth(
        &mut self,
        database: &str,
        login: &str,
        password: &str,
    ) -> TestResult<Vec<Frame>> {
        let mut body = 196608u32.to_be_bytes().to_vec();
        for value in [
            "user",
            login,
            "database",
            database,
            "client_encoding",
            "UTF8",
            "",
        ] {
            push_string(&mut body, value);
        }
        self.send_startup(&body).await?;
        let challenge = self.receive().await?;
        assert_eq!(challenge.kind, b'R');
        assert_eq!(challenge.body, 3u32.to_be_bytes());
        let mut secret = Vec::new();
        push_string(&mut secret, password);
        self.send(b'p', &secret).await?;
        let first = self.receive().await?;
        if first.kind == b'E' {
            return Ok(vec![first]);
        }
        assert_eq!(first.kind, b'R');
        assert_eq!(first.body, [0; 4]);
        let mut frames = self.until(b'Z').await?;
        frames.insert(0, first);
        Ok(frames)
    }

    async fn query(&mut self, query: &str) -> TestResult<Vec<Frame>> {
        let mut body = Vec::new();
        push_string(&mut body, query);
        self.send(b'Q', &body).await?;
        self.until(b'Z').await
    }

    async fn parse(&mut self, name: &str, sql: &str) -> TestResult {
        let mut body = Vec::new();
        push_string(&mut body, name);
        push_string(&mut body, sql);
        body.extend(0u16.to_be_bytes());
        self.send(b'P', &body).await
    }

    async fn bind(&mut self, name: &str, statement: &str) -> TestResult {
        let mut body = Vec::new();
        push_string(&mut body, name);
        push_string(&mut body, statement);
        body.extend([0; 6]);
        self.send(b'B', &body).await
    }

    async fn sync_limit_error(&mut self) -> TestResult {
        self.send(b'S', &[]).await?;
        assert_error(&self.until(b'Z').await?, "54000", "ERROR");
        Ok(())
    }

    async fn write_extended(
        &mut self,
        sql: &str,
        values: &[Option<&str>],
        binary: bool,
        execute: bool,
    ) -> TestResult {
        let mut messages = Vec::new();
        let mut parse = vec![0];
        push_string(&mut parse, sql);
        parse.extend(0u16.to_be_bytes());
        frame(&mut messages, b'P', &parse);

        let mut bind = vec![0, 0];
        bind.extend((values.len() as u16).to_be_bytes());
        bind.resize(bind.len() + values.len() * 2, 0); // pg sends one text format per value
        bind.extend((values.len() as u16).to_be_bytes());
        for value in values {
            match value {
                Some(value) => {
                    bind.extend((value.len() as i32).to_be_bytes());
                    bind.extend(value.as_bytes());
                }
                None => bind.extend((-1i32).to_be_bytes()),
            }
        }
        bind.extend(1u16.to_be_bytes());
        bind.extend(u16::from(binary).to_be_bytes());
        frame(&mut messages, b'B', &bind);
        frame(&mut messages, b'D', b"P\0");
        if execute {
            frame(&mut messages, b'E', &[0; 5]);
            frame(&mut messages, b'S', &[]);
        } else {
            frame(&mut messages, b'H', &[]);
        }
        self.0.write_all(&messages).await?;
        self.0.flush().await?;
        Ok(())
    }
}

fn rows(frames: &[Frame]) -> Vec<Vec<Option<String>>> {
    frames
        .iter()
        .filter(|reply| reply.kind == b'D')
        .map(|reply| {
            let count = u16::from_be_bytes(reply.body[..2].try_into().unwrap());
            let mut body = &reply.body[2..];
            (0..count)
                .map(|_| {
                    let len = i32::from_be_bytes(body[..4].try_into().unwrap());
                    body = &body[4..];
                    if len == -1 {
                        return None;
                    }
                    let (value, next) = body.split_at(len as usize);
                    body = next;
                    Some(std::str::from_utf8(value).unwrap().to_owned())
                })
                .collect()
        })
        .collect()
}

fn texts(frames: &[Frame]) -> Vec<String> {
    rows(frames)
        .into_iter()
        .flatten()
        .map(|value| value.unwrap())
        .collect()
}

fn assert_error(frames: &[Frame], code: &str, severity: &str) {
    let error = frames
        .iter()
        .find(|reply| reply.kind == b'E')
        .unwrap_or_else(|| panic!("{frames:?}"));
    let fields: Vec<_> = error.body.split(|byte| *byte == 0).collect();
    assert!(
        fields.contains(&format!("C{code}").as_bytes()),
        "{frames:?}"
    );
    assert!(
        fields.contains(&format!("S{severity}").as_bytes()),
        "{frames:?}"
    );
}

fn kinds(frames: &[Frame]) -> Vec<u8> {
    frames.iter().map(|reply| reply.kind).collect()
}

async fn seed(client: &mut Client<TcpStream>) -> TestResult {
    let frames = client
        .query(
            "CREATE TABLE departments (id BIGINT NOT NULL, name VARCHAR);
        CREATE TABLE facts (dept BIGINT NOT NULL, amount BIGINT);
        INSERT INTO departments VALUES (1, 'Engine;ering'), (2, 'Sales');
        INSERT INTO facts VALUES (1, 10), (1, 30), (2, 50);",
        )
        .await?;
    assert_eq!(kinds(&frames), b"CCCCZ", "{frames:?}");
    assert_eq!(frames[0].body, b"CREATE TABLE\0");
    assert_eq!(frames[3].body, b"INSERT 0 3\0");
    Ok(())
}

#[tokio::test]
async fn connection_cap_releases_slots_across_tenants() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let a = fixture.tenant("tenant_a").await?;
    let b = fixture.tenant("tenant_b").await?;
    let listener = fixture
        .limited(PgLimits {
            max_connections: 2,
            ..Default::default()
        })
        .await?;
    let mut first = listener.connect("tenant_a", &a.token).await?;
    let _second = listener.connect("tenant_a", &a.token).await?;
    let mut excess = TcpStream::connect(listener.address).await?;
    assert_eq!(
        timeout(Duration::from_secs(2), excess.read(&mut [0])).await??,
        0
    );

    first.send(b'X', &[]).await?;
    assert_eq!(
        timeout(Duration::from_secs(2), first.0.read(&mut [0])).await??,
        0
    );
    let mut other = listener.connect("tenant_b", &b.token).await?;
    assert_eq!(
        texts(&other.query("SELECT current_database()").await?),
        ["tenant_b"]
    );
    fixture.finish().await
}

#[tokio::test]
async fn idle_timeout_restarts_after_each_query() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture
        .limited(PgLimits {
            max_connections: 1,
            idle_timeout: Duration::from_secs(1),
            ..Default::default()
        })
        .await?;
    let mut idle = listener.connect("tenant_a", &tenant.token).await?;
    assert_eq!(
        timeout(Duration::from_secs(3), idle.0.read(&mut [0])).await??,
        0
    );

    let mut active = listener.connect("tenant_a", &tenant.token).await?;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert_eq!(texts(&active.query("SHOW TimeZone").await?), ["UTC"]);
    }
    fixture.finish().await
}

#[tokio::test]
async fn named_statement_and_portal_quotas_release_on_close() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture
        .limited(PgLimits {
            max_statements: 2,
            max_portals: 2,
            ..Default::default()
        })
        .await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    for name in ["", "a", "b", "", ""] {
        client.parse(name, "SELECT 1").await?;
        assert_eq!(client.receive().await?.kind, b'1');
    }
    client.parse("c", "SELECT 1").await?;
    client.sync_limit_error().await?;
    client.send(b'C', b"Sa\0").await?;
    client.parse("c", "SELECT 1").await?;
    assert_eq!(kinds(&client.until(b'1').await?), b"31");

    // Keep named portals across the Sync required after an extended error.
    client.query("BEGIN").await?;
    for name in ["", "a", "b", "", ""] {
        client.bind(name, "c").await?;
        assert_eq!(client.receive().await?.kind, b'2');
    }
    client.bind("c", "c").await?;
    client.sync_limit_error().await?;
    client.send(b'C', b"Pa\0").await?;
    client.bind("c", "c").await?;
    assert_eq!(kinds(&client.until(b'2').await?), b"32");
    fixture.finish().await
}

#[tokio::test]
async fn portal_budget_tracks_suspended_results_and_releases_on_completion_and_sync() -> TestResult
{
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let sql = "SELECT 1 UNION ALL SELECT 2 ORDER BY 1";
    let result = fixture
        .plane
        .execute_authenticated(&tenant.token, sql)
        .await?;
    let bytes = result
        .batches
        .iter()
        .map(|b| b.get_array_memory_size())
        .sum();
    assert!(bytes > 0);
    let listener = fixture
        .limited(PgLimits {
            max_retained_bytes: bytes,
            ..Default::default()
        })
        .await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    client.query("BEGIN").await?;
    client.parse("q", sql).await?;
    client.bind("a", "q").await?;
    client.send(b'D', b"Pa\0").await?;
    client.send(b'E', b"a\0\0\0\0\x01").await?;
    let first = client.until(b's').await?;
    assert_eq!(kinds(&first), b"12TDs");
    assert_eq!(texts(&first), ["1"]);
    client.bind("b", "q").await?;
    client.send(b'D', b"Pb\0").await?;
    client.sync_limit_error().await?;

    // Leave the failed transaction via extended ROLLBACK. A simple query
    // would clear the portals before we could resume the first one.
    client.parse("", "ROLLBACK").await?;
    client.bind("", "").await?;
    client.send(b'E', &[0; 5]).await?;
    assert_eq!(kinds(&client.until(b'C').await?), b"12C");
    client.send(b'E', b"a\0\0\0\0\0").await?;
    assert_eq!(texts(&client.until(b'C').await?), ["2"]);

    // Completion frees space. The rejected reply must be executed again.
    let before = fixture.costs(&tenant).await;
    client.send(b'D', b"Pb\0").await?;
    client.send(b'S', &[]).await?;
    assert_eq!(kinds(&client.until(b'Z').await?), b"TZ");
    assert_eq!(fixture.costs(&tenant).await, before + 1);

    client.bind("b", "q").await?;
    client.send(b'E', b"b\0\0\0\0\0").await?;
    assert_eq!(texts(&client.until(b'C').await?), ["1", "2"]);
    fixture.finish().await
}

#[tokio::test]
async fn text_budget_applies_to_execute_and_exempts_simple_queries() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture
        .limited(PgLimits {
            max_retained_bytes: 3,
            ..Default::default()
        })
        .await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    client.parse("", "SHOW client_encoding").await?;
    client.bind("", "").await?;
    client.send(b'E', &[0; 5]).await?;
    client.sync_limit_error().await?;
    assert_eq!(texts(&client.query("SHOW client_encoding").await?), ["UTF8"]);

    client.parse("", "SHOW TimeZone").await?;
    client.bind("", "").await?;
    client.send(b'E', &[0; 5]).await?;
    assert_eq!(texts(&client.until(b'C').await?), ["UTC"]);
    client.send(b'E', &[0; 5]).await?;
    assert_eq!(kinds(&client.until(b'C').await?), b"C");
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authentication_and_negotiation() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let a = fixture.tenant("tenant_a").await?;
    fixture.tenant("tenant_b").await?;
    let listener = fixture.listener(None).await?;
    let mut client = Client(TcpStream::connect(listener.address).await?);
    assert_eq!(client.request(80877104).await?, b'N');
    assert_eq!(client.request(80877103).await?, b'N');
    let connected = client.auth("tenant_a", LOGIN, &a.token).await?;
    assert_eq!(kinds(&connected), b"RSSSSSSSKZ");
    let key = &connected
        .iter()
        .find(|reply| reply.kind == b'K')
        .unwrap()
        .body;
    let pid = u32::from_be_bytes(key[..4].try_into().unwrap());
    assert_eq!(
        texts(&client.query("SELECT pg_backend_pid()").await?),
        [pid.to_string()]
    );

    let mut password_client = listener.connect("tenant_a", PASSWORD).await?;
    assert_eq!(
        texts(&password_client.query("SELECT current_user").await?),
        [LOGIN]
    );
    assert_error(
        &password_client
            .query("CREATE TABLE denied (id BIGINT)")
            .await?,
        "42501",
        "ERROR",
    );
    for (database, login, password) in [
        ("tenant_a", LOGIN, "wrong"),
        ("tenant_b", LOGIN, a.token.as_str()),
        ("tenant_a", "wrong-login", a.token.as_str()),
    ] {
        let mut client = Client(TcpStream::connect(listener.address).await?);
        let frames = client.auth(database, login, password).await?;
        assert_eq!(kinds(&frames), b"E");
        assert_error(&frames, "28P01", "FATAL");
        assert!(frames[0]
            .body
            .windows(b"Mauthentication failed\0".len())
            .any(|window| window == b"Mauthentication failed\0"));
        assert_eq!(client.0.read(&mut [0]).await?, 0);
    }
    let mut cancelled = Client(TcpStream::connect(listener.address).await?);
    let mut cancel = 80877102u32.to_be_bytes().to_vec();
    cancel.extend([0; 8]);
    cancelled.send_startup(&cancel).await?;
    assert_eq!(cancelled.0.read(&mut [0]).await?, 0);
    let mut missing_database = Client(TcpStream::connect(listener.address).await?);
    let mut startup = 196608u32.to_be_bytes().to_vec();
    for value in ["user", LOGIN, ""] {
        push_string(&mut startup, value);
    }
    missing_database.send_startup(&startup).await?;
    assert_error(&[missing_database.receive().await?], "28P01", "FATAL");

    fixture.plane.suspend_tenant(&a.tenant.id).await?;
    assert_error(&client.query("SELECT 1").await?, "28000", "ERROR");
    let mut suspended = Client(TcpStream::connect(listener.address).await?);
    assert_error(
        &suspended.auth("tenant_a", LOGIN, PASSWORD).await?,
        "28P01",
        "FATAL",
    );
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simple_query_matches_http_execution_and_meters_each_statement() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let before = fixture.costs(&tenant).await;
    seed(&mut client).await?;
    let actual = client.query(QUERY).await?;
    assert_eq!(kinds(&actual), b"TDDCZ", "{actual:?}");
    assert_eq!(actual[3].body, b"SELECT 2\0");
    assert_eq!(fixture.costs(&tenant).await, before + 5);
    let result = fixture
        .plane
        .execute_authenticated(&tenant.token, QUERY)
        .await?;
    let http = opensnow_mcp::query_result_to_json(&result);
    assert_eq!(serde_json::json!(rows(&actual)), http["rows"]);
    let updated = client
        .query("UPDATE facts SET amount = amount + 1 WHERE dept = 1")
        .await?;
    assert_eq!(kinds(&updated), b"CZ", "{updated:?}");
    assert_eq!(updated[0].body, b"UPDATE 2\0");
    assert_eq!(fixture.costs(&tenant).await, before + 7);

    let stopped = client
        .query("SELECT 1; COPY facts TO STDOUT; SELECT 2")
        .await?;
    assert_eq!(texts(&stopped), ["1"]);
    assert_error(&stopped, "0A000", "ERROR");
    assert_eq!(fixture.costs(&tenant).await, before + 8);
    fixture.finish().await
}

fn field_oids(frames: &[Frame]) -> Vec<u32> {
    let description = frames
        .iter()
        .find(|reply| reply.kind == b'T')
        .expect("row description frame");
    let mut body = &description.body[2..];
    let count = u16::from_be_bytes(description.body[..2].try_into().unwrap());
    (0..count)
        .map(|_| {
            let end = body.iter().position(|byte| *byte == 0).unwrap();
            body = &body[end + 1 + 6..];
            let oid = u32::from_be_bytes(body[..4].try_into().unwrap());
            body = &body[4 + 2 + 4 + 2..];
            oid
        })
        .collect()
}

// Issue #44: a UInt64 result above i64::MAX must not be advertised as
// bigint (OID 20), a signed type that cannot represent it. It goes out
// as numeric (OID 1700) with the exact decimal text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsigned_results_advertise_numeric_and_round_trip_exactly() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let frames = client
        .query(
            "SELECT 18446744073709551615 AS max_u64, \
             9223372036854775808 AS above_i64_max, \
             CAST(42 AS BIGINT UNSIGNED) AS small_u64, \
             CAST(9223372036854775807 AS BIGINT UNSIGNED) AS max_i64_as_u64, \
             9223372036854775807 AS max_i64",
        )
        .await?;
    assert_eq!(field_oids(&frames), [1700, 1700, 1700, 1700, 20], "{frames:?}");
    assert_eq!(
        texts(&frames),
        [
            "18446744073709551615",
            "9223372036854775808",
            "42",
            "9223372036854775807",
            "9223372036854775807"
        ]
    );
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extended_describe_executes_only_once() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    seed(&mut client).await?;
    let before = fixture.costs(&tenant).await;
    client
        .write_extended(
            "SELECT amount FROM facts WHERE dept = $1 ORDER BY amount",
            &[Some("1")],
            false,
            false,
        )
        .await?;
    let description = client.until(b'T').await?;
    assert_eq!(kinds(&description), b"12T");
    let field = &description[2].body;
    assert_eq!(&field[..9], b"\0\x01amount\0");
    assert_eq!(&field[15..19], &20u32.to_be_bytes());
    assert_eq!(fixture.costs(&tenant).await, before + 1);
    client.send(b'E', &[0; 5]).await?;
    client.send(b'S', &[]).await?;
    let result = client.until(b'Z').await?;
    assert_eq!(kinds(&result), b"DDCZ");
    assert_eq!(texts(&result), ["10", "30"]);
    assert_eq!(fixture.costs(&tenant).await, before + 1);

    client
        .write_extended(
            "SELECT '$2;''quoted' AS literal, $1 AS parameter, $2 AS missing",
            &[Some("a' OR 'b"), None],
            false,
            true,
        )
        .await?;
    let result = client.until(b'Z').await?;
    assert_eq!(kinds(&result), b"12TDCZ", "{result:?}");
    assert_eq!(
        rows(&result),
        [vec![
            Some("$2;'quoted".into()),
            Some("a' OR 'b".into()),
            None
        ]]
    );
    assert_eq!(fixture.costs(&tenant).await, before + 2);

    client
        .write_extended(
            "SELECT amount FROM facts WHERE dept = $1",
            &[Some("-1")],
            false,
            true,
        )
        .await?;
    let empty = client.until(b'Z').await?;
    assert_eq!(kinds(&empty), b"12TCZ", "{empty:?}");
    assert_eq!(empty[3].body, b"SELECT 0\0");
    assert_eq!(fixture.costs(&tenant).await, before + 3);

    let mut parse = b"probe\0".to_vec();
    push_string(&mut parse, "SELECT pg_catalog.format_type($1, -1)");
    parse.extend(0u16.to_be_bytes());
    client.send(b'P', &parse).await?;
    client.send(b'D', b"Sprobe\0").await?;
    client.send(b'C', b"Sprobe\0").await?;
    client.send(b'S', &[]).await?;
    let description = client.until(b'Z').await?;
    assert_eq!(kinds(&description), b"1tT3Z", "{description:?}");
    assert_eq!(description[1].body, [0, 1, 0, 0, 0, 0]);
    assert_eq!(fixture.costs(&tenant).await, before + 3);
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bind_parameters_preserve_text_and_still_serve_numbers() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    seed(&mut client).await?;
    let created = client
        .query("CREATE TABLE codes (code VARCHAR, dept BIGINT);
        INSERT INTO codes VALUES ('00123', 1), ('123', 2), ('+00123', 3)")
        .await?;
    assert_eq!(kinds(&created), b"CCZ", "{created:?}");

    // A bound text identifier keeps its exact characters: leading zeros and
    // a leading plus sign are part of the value, not a number waiting to be
    // normalized. Before the fix each of these silently became 123.
    for (value, expected) in [
        ("00123", vec!["00123"]),
        ("123", vec!["123"]),
        ("+00123", vec!["+00123"]),
        ("00124", Vec::new()),
    ] {
        client
            .write_extended(
                "SELECT code FROM codes WHERE code = $1",
                &[Some(value)],
                false,
                true,
            )
            .await?;
        let result = client.until(b'Z').await?;
        assert_eq!(texts(&result), expected, "WHERE code = {value}");
    }

    // A bare parameter is text too, and a prepared insert persists the
    // exact characters it was given.
    client
        .write_extended("SELECT $1", &[Some("00123")], false, true)
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["00123"]);
    client
        .write_extended(
            "INSERT INTO codes VALUES ($1, $2)",
            &[Some("00456"), Some("3")],
            false,
            true,
        )
        .await?;
    let inserted = client.until(b'Z').await?;
    assert_eq!(inserted.last().unwrap().kind, b'Z', "{inserted:?}");
    let stored = client
        .query("SELECT code, dept FROM codes WHERE code = '00456'")
        .await?;
    assert_eq!(texts(&stored), ["00456", "3"]);

    // Genuine numeric parameters still work: the string literal the binder
    // now emits is coerced where the column demands a number, an explicit
    // numeric cast applies, and a LIMIT count still binds as a number.
    client
        .write_extended(
            "SELECT amount FROM facts WHERE dept = $1 ORDER BY amount",
            &[Some("1")],
            false,
            true,
        )
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["10", "30"]);
    client
        .write_extended("SELECT $1::BIGINT", &[Some("00123")], false, true)
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["123"]);
    client
        .write_extended("SELECT $1 + 1", &[Some("2")], false, true)
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["3"]);
    client
        .write_extended(
            "SELECT amount FROM facts ORDER BY amount LIMIT $1",
            &[Some("2")],
            false,
            true,
        )
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["10", "30"]);

    // Parentheses around a parameter do not change its context, and both
    // format_type arguments bind as the integers the probe path reads.
    client
        .write_extended("SELECT ($1) + 1", &[Some("2")], false, true)
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["3"]);
    client
        .write_extended(
            "SELECT pg_catalog.format_type($1, $2)",
            &[Some("20"), Some("-1")],
            false,
            true,
        )
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["bigint"]);

    // Catalog comparisons against numeric columns compare as numbers even
    // though the parameter arrives as text: with twelve columns, attnum
    // above 9 is the tenth column onward, not the ones text order would pick.
    let wide = client
        .query(
            "CREATE TABLE wide (c1 BIGINT, c2 BIGINT, c3 BIGINT, c4 BIGINT,
             c5 BIGINT, c6 BIGINT, c7 BIGINT, c8 BIGINT, c9 BIGINT,
             c10 BIGINT, c11 BIGINT, c12 BIGINT)",
        )
        .await?;
    assert_eq!(kinds(&wide), b"CZ", "{wide:?}");
    client
        .write_extended(
            "SELECT attname FROM pg_catalog.pg_attribute WHERE attnum > $1 ORDER BY attname",
            &[Some("9")],
            false,
            true,
        )
        .await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["c10", "c11", "c12"]);
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_statements_and_error_recovery() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let before = fixture.costs(&tenant).await;
    let probes = client.query("SET TIME ZONE 'UTC'; SELECT version(); SELECT current_database();
        SHOW TimeZone; SELECT current_schema(); SELECT pg_catalog.set_config('TimeZone', 'UTC', false);
        SELECT pg_catalog.set_config('statement_timeout', '5000', false);
        SELECT pg_catalog.format_type(20, -1)").await?;
    assert_eq!(
        texts(&probes),
        [
            "PostgreSQL 16.0 (opensnow 0.1.0)",
            "tenant_a",
            "UTC",
            tenant.tenant.namespace.as_str(),
            "UTC",
            "5000",
            "bigint"
        ]
    );
    assert_eq!(fixture.costs(&tenant).await, before);
    assert_eq!(kinds(&client.query(" ; ").await?), b"IZ");
    assert_eq!(client.query("BEGIN").await?.last().unwrap().body, b"T");
    let error = client.query("SHOW default_transaction_isolation").await?;
    assert_error(&error, "0A000", "ERROR");
    assert_eq!(error.last().unwrap().body, b"E");
    assert_error(&client.query("SELECT 1").await?, "25P02", "ERROR");
    assert_eq!(client.query("ROLLBACK").await?.last().unwrap().body, b"I");
    assert_eq!(
        client
            .query("START TRANSACTION")
            .await?
            .last()
            .unwrap()
            .body,
        b"T"
    );
    assert_eq!(client.query("END").await?.last().unwrap().body, b"I");
    client
        .write_extended("SELECT $1", &[Some("1")], true, true)
        .await?;
    let binary = client.until(b'Z').await?;
    assert_eq!(kinds(&binary), b"1EZ");
    assert_error(&binary, "0A000", "ERROR");
    assert_error(
        &client.query("SELECT * FROM pg_catalog.pg_type").await?,
        "0A000",
        "ERROR",
    );
    client.send(b'F', &[]).await?;
    assert_error(&client.until(b'Z').await?, "0A000", "ERROR");
    client.write_extended("SELECT $1", &[], false, true).await?;
    assert_error(&client.until(b'Z').await?, "08P01", "ERROR");
    assert_eq!(texts(&client.query("SELECT 1").await?), ["1"]);
    assert_eq!(fixture.costs(&tenant).await, before + 1);
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_types_match_result_metadata() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let create = client
        .query(
            "CREATE TABLE samples (
            reading REAL, payload BYTEA, amount DECIMAL(12, 3), observed TIMESTAMP(6)
        )",
        )
        .await?;
    assert_eq!(kinds(&create), b"CZ", "{create:?}");
    let columns = client
        .query(
            "SELECT data_type FROM information_schema.columns
             WHERE table_name = 'samples' ORDER BY ordinal_position",
        )
        .await?;
    let names = texts(&columns);
    assert_eq!(
        names,
        ["real", "bytea", "numeric", "timestamp without time zone"]
    );
    let attrs = client
        .query(
            "SELECT a.atttypid, pg_catalog.format_type(a.atttypid, a.atttypmod) AS data_type
             FROM pg_catalog.pg_attribute a ORDER BY a.attnum",
        )
        .await?;
    let result = client.query("SELECT * FROM samples").await?;
    let oids = field_oids(&result);
    assert_eq!(oids, [700, 17, 1700, 1114]);
    let expected: Vec<_> = oids
        .iter()
        .zip(names)
        .flat_map(|(oid, name)| [oid.to_string(), name])
        .collect();
    assert_eq!(texts(&attrs), expected, "{attrs:?}");
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalogs_are_tenant_scoped_and_unmetered() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let a = fixture.tenant("tenant_a").await?;
    let b = fixture.tenant("tenant_b").await?;
    let listener = fixture.listener(None).await?;
    let mut first = listener.connect("tenant_a", &a.token).await?;
    let mut second = listener.connect("tenant_b", &b.token).await?;
    seed(&mut first).await?;
    second.query("CREATE TABLE other (id BIGINT)").await?;
    let before = fixture.costs(&a).await;
    let other_before = fixture.costs(&b).await;
    let names =
        "SELECT table_name FROM information_schema.tables WHERE table_schema = current_schema()
        AND table_name LIKE 'f_ct%' ORDER BY table_name";
    assert_eq!(texts(&first.query(names).await?), ["facts"]);
    let other = second.query(names).await?;
    assert_eq!(kinds(&other), b"TCZ", "{other:?}");
    let classes = "SELECT c.relname, c.oid FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace ORDER BY c.relname";
    assert_eq!(
        texts(&first.query(classes).await?),
        ["departments", "16384", "facts", "16385"]
    );
    assert_eq!(texts(&second.query(classes).await?), ["other", "16384"]);
    let columns = first
        .query(
            "SELECT column_name, is_nullable, data_type FROM information_schema.columns
        WHERE table_name = 'facts' ORDER BY ordinal_position",
        )
        .await?;
    assert_eq!(
        texts(&columns),
        ["dept", "NO", "bigint", "amount", "YES", "bigint"]
    );
    let attrs = first
        .query(
            "SELECT attname, atttypid, attnum FROM pg_catalog.pg_attribute
        WHERE attrelid = 16385 AND attnum > 0 ORDER BY attnum",
        )
        .await?;
    assert_eq!(texts(&attrs), ["dept", "20", "1", "amount", "20", "2"]);
    assert_eq!(fixture.costs(&a).await, before);
    assert_eq!(fixture.costs(&b).await, other_before);
    assert_error(
        &second
            .query(&format!("SELECT * FROM {}.facts", a.tenant.namespace))
            .await?,
        "42501",
        "ERROR",
    );
    assert_error(
        &second
            .query(&format!(
                r#"SELECT * FROM "{}"."facts""#,
                a.tenant.namespace
            ))
            .await?,
        "42501",
        "ERROR",
    );
    assert_error(
        &second.query("SELECT * FROM facts").await?,
        "58000",
        "ERROR",
    );
    assert_eq!(fixture.costs(&b).await, other_before + 1);
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wildcard_listener_requires_tls() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let listener = TcpListener::bind("0.0.0.0:0").await?;
    let address = listener.local_addr()?;
    let error = timeout(
        Duration::from_secs(2),
        serve_pg_with_limits(listener, fixture.plane.clone(), None, PgLimits::default()),
    )
    .await?
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains(&address.to_string()));
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tls_uses_a_verified_certificate() -> TestResult {
    let temp = tempfile::tempdir()?;
    let cert = temp.path().join("cert.pem");
    let key = temp.path().join("key.pem");
    let result = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=DNS:localhost",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
        ])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .output();
    let result = match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("SKIP pgwire TLS: openssl unavailable");
            return Ok(());
        }
        result => result?,
    };
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let bound = TcpListener::bind("0.0.0.0:0").await?;
    let listener = Listener {
        address: ([127, 0, 0, 1], bound.local_addr()?.port()).into(),
        task: tokio::spawn(serve_pg_with_limits(
            bound,
            fixture.plane.clone(),
            Some(Arc::new(load_tls_config(&cert, &key)?)),
            PgLimits::default(),
        )),
    };

    // A direct startup must fail before the server requests a password.
    let mut plain = Client(TcpStream::connect(listener.address).await?);
    let mut startup = 196608u32.to_be_bytes().to_vec();
    for value in ["user", LOGIN, "database", "tenant_a", ""] {
        push_string(&mut startup, value);
    }
    plain.send_startup(&startup).await?;
    assert_error(&[plain.receive().await?], "28P01", "FATAL");
    assert_eq!(plain.0.read(&mut [0]).await?, 0);

    let mut socket = Client(TcpStream::connect(listener.address).await?);
    assert_eq!(socket.request(80877103).await?, b'S');
    let mut roots = RootCertStore::empty();
    for cert in rustls_pemfile::certs(&mut BufReader::new(std::fs::File::open(cert)?)) {
        roots.add(cert?)?;
    }
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect("localhost".try_into()?, socket.0)
        .await?;
    let mut client = Client(stream);
    assert_eq!(
        client
            .auth("tenant_a", LOGIN, &tenant.token)
            .await?
            .last()
            .unwrap()
            .kind,
        b'Z'
    );
    assert_eq!(texts(&client.query("SELECT 42").await?), ["42"]);
    assert_eq!(fixture.costs(&tenant).await, 1);
    fixture.finish().await
}

// Opt-in smoke of the standalone driver proof against the same hosted fixture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "manual stock pg driver proof"]
async fn stock_pg_driver() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let a = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    seed(&mut listener.connect("tenant_a", &a.token).await?).await?;
    let before = fixture.costs(&a).await;
    let uri = format!(
        "postgresql://{LOGIN}:{}@{}/tenant_a?sslmode=disable",
        a.token, listener.address
    );
    let driver = tokio::task::spawn_blocking(move || {
        let script = OsString::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/pgwire-driver-check.mjs"
        ));
        Command::new("node")
            .arg(script)
            .env("OPENSNOW_PG_URL", uri)
            .output()
    })
    .await??;
    assert!(
        driver.status.success(),
        "{}",
        String::from_utf8_lossy(&driver.stderr)
    );
    print!("{}", String::from_utf8_lossy(&driver.stdout));
    assert_eq!(fixture.costs(&a).await, before + 10);
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metrics_resolve_on_simple_and_prepared_execution() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let plane = &fixture.plane;
    let text = "name: answer\nkind: metric\nmeaning: Answer\nsql:\n  SELECT 42 AS n";
    let first = plane.save_definition(&tenant.token, None, text).await?;
    let sql = "SELECT n FROM metrics.answer";
    let result = client.query(sql).await?;
    assert_eq!(texts(&result), ["42"]);
    let mut parse = vec![0];
    push_string(&mut parse, sql);
    parse.extend(0u16.to_be_bytes());
    client.send(b'P', &parse).await?;
    client.send(b'H', &[]).await?;
    client.until(b'1').await?;
    plane.save_definition(&tenant.token, Some(&first.id), &text.replace("42", "43")).await?;
    let second = plane.certify_definition(&tenant.token, "answer", "governed").await?;
    client.send(b'B', &[0; 8]).await?;
    client.send(b'D', b"P\0").await?;
    client.send(b'E', &[0; 5]).await?;
    client.send(b'S', &[]).await?;
    let result = client.until(b'Z').await?;
    assert_eq!(texts(&result), ["43"], "{result:?}");
    let costs = plane.cost_records(&tenant.token).await?;
    assert_eq!(costs.len(), 2);
    assert_eq!(costs[0].metric_refs, vec![first.reference()]);
    assert_eq!(costs[1].metric_refs, vec![second.reference()]);
    assert!(costs[1].sql.as_ref().unwrap().contains("SELECT 43 AS n"));
    fixture.finish().await
}

#[path="support/share.rs"] mod share;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_simple_and_extended() -> TestResult {
    let Some(fixture) = Fixture::start().await? else { return Ok(()); };
    let tenant = fixture.tenant("tenant_a").await?;
    let share = share::Share::start().await;
    fixture.plane.catalogs(&tenant.token, opensnow_control::attaches::Action::create(&share.args())?).await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let probe = "SELECT c.relname, c.oid FROM pg_catalog.pg_class c
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace ORDER BY c.relname";
    assert!(texts(&client.query(probe).await?).is_empty());
    let sql = "SELECT id FROM shared.db.events";
    assert_eq!(texts(&client.query(sql).await?), ["1"]);
    let mut parse = vec![0];
    push_string(&mut parse, sql);
    parse.extend(0u16.to_be_bytes());
    client.send(b'P', &parse).await?;
    client.send(b'B', &[0; 8]).await?;
    client.send(b'E', &[0; 5]).await?;
    client.send(b'S', &[]).await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["1"]);
    let costs = fixture.plane.cost_records(&tenant.token).await?;
    assert_eq!(costs.len(), 2);
    assert!(costs.iter().all(|r|r.sql.as_ref().unwrap().contains("shared.db.events")));
    fixture.finish().await
}

#[path = "support/ai_provider.rs"]
mod ai_provider;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ai_pgwire_checks_parse_then_executes_once() -> TestResult {
    use opensnow_control::ai::Action;
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let tenant = fixture.tenant("tenant_a").await?;
    let listener = fixture.listener(None).await?;
    let mut client = listener.connect("tenant_a", &tenant.token).await?;
    let provider = ai_provider::Provider::start().await;
    let sql = "SELECT ai_complete('hello')";
    let absent = client.query(sql).await?;
    assert!(absent
        .iter()
        .any(|f| String::from_utf8_lossy(&f.body).contains("not set up")));
    fixture
        .plane
        .ai_provider(&tenant.token, Action::Save(&provider.form()))
        .await?;
    let off = client.query(sql).await?;
    assert!(off
        .iter()
        .any(|f| String::from_utf8_lossy(&f.body).contains("turned off")));
    client
        .write_extended("SELECT MAX(ai_complete('hello'))", &[], false, true)
        .await?;
    let denied = client.until(b'Z').await?;
    assert_eq!(kinds(&denied), b"EZ");
    assert!(denied
        .iter()
        .any(|f| String::from_utf8_lossy(&f.body).contains("aggregate")));
    assert_eq!(fixture.costs(&tenant).await, 0);
    let mut parse = vec![0];
    push_string(&mut parse, sql);
    parse.extend(0u16.to_be_bytes());
    client.send(b'P', &parse).await?;
    client.send(b'H', &[]).await?;
    client.until(b'1').await?;
    assert_eq!(provider.count(), 0);
    fixture
        .plane
        .ai_provider(
            &tenant.token,
            Action::Save(&serde_json::json!({"enabled":true})),
        )
        .await?;
    client.send(b'B', &[0; 8]).await?;
    client.send(b'D', b"P\0").await?;
    client.send(b'E', &[0; 5]).await?;
    client.send(b'S', &[]).await?;
    assert_eq!(texts(&client.until(b'Z').await?), ["OK"]);
    assert_eq!(texts(&client.query(sql).await?), ["OK"]);
    assert_eq!(provider.count(), 2);
    let records = fixture.plane.cost_records(&tenant.token).await?;
    assert_eq!(records.len(), 2);
    assert!(records
        .iter()
        .all(|r| r.ai_usage.as_ref().unwrap().calls == 1));
    fixture.finish().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_or_expired_token_fails_on_the_same_connection() -> TestResult {
    let Some(fixture) = Fixture::start().await? else {
        return Ok(());
    };
    let listener = fixture.listener(None).await?;

    // Revocation: the connection works, the token is revoked, and both a
    // warehouse statement and a catalog read then fail on that connection.
    let tenant = fixture.tenant("tenant_revoke").await?;
    let mut client = listener.connect("tenant_revoke", &tenant.token).await?;
    let created = client.query("CREATE TABLE t (id BIGINT NOT NULL)").await?;
    assert_eq!(kinds(&created), b"CZ", "{created:?}");
    fixture
        .plane
        .revoke_token(&tenant.tenant.id, &tenant.token_record.id)
        .await?;
    assert_error(&client.query("SELECT id FROM t").await?, "28000", "ERROR");
    assert_error(
        &client
            .query("SELECT table_name FROM information_schema.tables")
            .await?,
        "28000",
        "ERROR",
    );

    // Expiry: same shape, with the token's expiry moved into the past in the
    // fixture database after the connection is already open.
    let expiring = fixture.tenant("tenant_expire").await?;
    let mut client = listener.connect("tenant_expire", &expiring.token).await?;
    let created = client.query("CREATE TABLE t (id BIGINT NOT NULL)").await?;
    assert_eq!(kinds(&created), b"CZ", "{created:?}");
    let mut db = sqlx::postgres::PgConnectOptions::new()
        .host("localhost")
        .port(5433)
        .username("postgres")
        .database(&fixture.database)
        .connect()
        .await?;
    sqlx::query("UPDATE tokens SET expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(&expiring.token_record.id)
        .execute(&mut db)
        .await?;
    assert_error(&client.query("SELECT id FROM t").await?, "28000", "ERROR");
    assert_error(
        &client
            .query("SELECT table_name FROM information_schema.tables")
            .await?,
        "28000",
        "ERROR",
    );

    // Cached portal: Describe on the extended protocol fetches the rows
    // while the token is valid. After revocation, Execute must not serve
    // those cached rows, and Describe must not serve the cached fields.
    let cached = fixture.tenant("tenant_cached_portal").await?;
    let mut client = listener.connect("tenant_cached_portal", &cached.token).await?;
    let created = client
        .query("CREATE TABLE t (id BIGINT NOT NULL); INSERT INTO t VALUES (7)")
        .await?;
    assert_eq!(kinds(&created), b"CCZ", "{created:?}");
    client
        .write_extended("SELECT id FROM t", &[], false, false)
        .await?;
    let description = client.until(b'T').await?;
    assert_eq!(kinds(&description), b"12T", "{description:?}");
    fixture
        .plane
        .revoke_token(&cached.tenant.id, &cached.token_record.id)
        .await?;
    client.send(b'E', &[0; 5]).await?;
    client.send(b'S', &[]).await?;
    assert_error(&client.until(b'Z').await?, "28000", "ERROR");
    client.send(b'D', b"P\0").await?;
    client.send(b'S', &[]).await?;
    assert_error(&client.until(b'Z').await?, "28000", "ERROR");
    fixture.finish().await
}
