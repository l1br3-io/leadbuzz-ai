use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use leadbuzz::config::Config;
use leadbuzz::health::Health;
use leadbuzz::{AppState, router};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

fn test_state(db: PgPool) -> AppState {
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some("http://127.0.0.1:5173".to_owned()),
            _ => None,
        })
        .expect("test config loads"),
        db,
    }
}

fn unreachable_pool() -> PgPool {
    PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_millis(500))
        .connect_lazy("postgres://127.0.0.1:1/leadbuzz_unreachable")
        .expect("build lazy pool")
}

fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "leadbuzz-test-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn test_database_url() -> String {
    if let Ok(url) = std::env::var("DATABASE_URL")
        && !url.is_empty()
    {
        return url;
    }
    if let Ok(url) = std::env::var("LEADBUZZ_DATABASE_URL")
        && !url.is_empty()
    {
        return url;
    }
    "postgres:///leadbuzz_dev?host=/var/run/postgresql".to_owned()
}

#[sqlx::test]
async fn get_healthz_returns_200_ok_json(pool: PgPool) {
    let app = router(test_state(pool));

    let response = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/healthz")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router response");

    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .expect("content-type header")
        .to_str()
        .expect("ascii header");
    assert!(
        content_type.starts_with("application/json"),
        "unexpected content-type: {content_type}"
    );

    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("read body");
    let raw = String::from_utf8(bytes.to_vec()).expect("utf8 body");
    assert_eq!(raw, r#"{"status":"ok"}"#);

    let parsed: Health = serde_json::from_str(&raw).expect("deserialize Health");
    assert_eq!(parsed.status, "ok");
}

#[sqlx::test]
async fn post_healthz_returns_405(pool: PgPool) {
    let app = router(test_state(pool));

    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/healthz")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router response");

    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn get_healthz_returns_503_when_database_unreachable_within_timeout() {
    let app = router(test_state(unreachable_pool()));
    let started = Instant::now();

    let response = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/healthz")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("router response");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "health check exceeded 2s timeout budget: {:?}",
        started.elapsed()
    );

    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("read body");
    let raw = String::from_utf8(bytes.to_vec()).expect("utf8 body");
    assert_eq!(raw, r#"{"status":"error"}"#);

    let parsed: Health = serde_json::from_str(&raw).expect("deserialize Health");
    assert_eq!(parsed.status, "error");
}

#[test]
fn binary_exits_nonzero_without_database_url_naming_key() {
    let workdir = unique_temp_dir("missing-db");
    let output = Command::new(env!("CARGO_BIN_EXE_leadbuzz"))
        .current_dir(&workdir)
        .env_remove("LEADBUZZ_DATABASE_URL")
        .output()
        .expect("run leadbuzz binary");
    let _ = std::fs::remove_dir_all(&workdir);

    assert!(
        !output.status.success(),
        "expected non-zero exit without LEADBUZZ_DATABASE_URL"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LEADBUZZ_DATABASE_URL"),
        "expected stderr to name LEADBUZZ_DATABASE_URL, got: {stderr}"
    );
}

#[test]
fn binary_exits_nonzero_without_public_origin_naming_key() {
    let workdir = unique_temp_dir("missing-origin");
    let output = Command::new(env!("CARGO_BIN_EXE_leadbuzz"))
        .current_dir(&workdir)
        .env("LEADBUZZ_DATABASE_URL", test_database_url())
        .env_remove("LEADBUZZ_PUBLIC_ORIGIN")
        .output()
        .expect("run leadbuzz binary");
    let _ = std::fs::remove_dir_all(&workdir);

    assert!(
        !output.status.success(),
        "expected non-zero exit without LEADBUZZ_PUBLIC_ORIGIN"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("LEADBUZZ_PUBLIC_ORIGIN"),
        "expected stderr to name LEADBUZZ_PUBLIC_ORIGIN, got: {stderr}"
    );
}

#[tokio::test]
async fn binary_logs_listen_addr_and_exits_zero_on_sigterm() {
    let workdir = unique_temp_dir("sigterm");
    let port = {
        let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        probe.local_addr().expect("local addr").port()
    };
    let bind_addr = format!("127.0.0.1:{port}");
    let db_url = test_database_url();

    let mut child = Command::new(env!("CARGO_BIN_EXE_leadbuzz"))
        .current_dir(&workdir)
        .env("LEADBUZZ_DATABASE_URL", &db_url)
        .env("LEADBUZZ_BIND_ADDR", &bind_addr)
        .env("LEADBUZZ_PUBLIC_ORIGIN", format!("http://{bind_addr}"))
        .env("LEADBUZZ_ENV", "development")
        .env("LEADBUZZ_LOG_FORMAT", "json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn leadbuzz binary");

    let client = reqwest_lite_client();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut healthy = false;
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(format!("http://{bind_addr}/healthz")).await
            && resp.status() == StatusCode::OK
        {
            healthy = true;
            break;
        }
        if let Some(status) = child.try_wait().expect("check child") {
            let _ = std::fs::remove_dir_all(&workdir);
            panic!("binary exited early with {status}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        healthy,
        "binary never answered 200 on http://{bind_addr}/healthz"
    );

    let pid = child.id().to_string();
    let kill_status = Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("send SIGTERM");
    assert!(kill_status.success(), "kill -TERM failed");

    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || child.wait_with_output().expect("wait child")),
    )
    .await
    .expect("binary did not exit within 5s of SIGTERM")
    .expect("join wait task");

    let _ = std::fs::remove_dir_all(&workdir);

    assert!(
        output.status.success(),
        "expected exit 0 on SIGTERM, got {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let mut logs = String::from_utf8_lossy(&output.stdout).into_owned();
    logs.push_str(&String::from_utf8_lossy(&output.stderr));
    assert!(
        logs.contains(&bind_addr),
        "expected logs to name listen addr {bind_addr}, got: {logs}"
    );
    assert!(
        logs.contains("database migrations applied"),
        "expected logs to report migrations applied, got: {logs}"
    );
}

// Minimal raw TCP HTTP/1.1 GET helper so tests need no extra HTTP client crate.
async fn reqwest_lite_get(addr: &str, path: &str) -> std::io::Result<(u16, String)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| std::io::Error::other("malformed HTTP response"))?;
    Ok((status, text))
}

struct LiteClient;

impl LiteClient {
    async fn get(&self, url: String) -> std::io::Result<LiteResponse> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| std::io::Error::other("expected http:// url"))?;
        let (addr, path) = rest.split_once('/').map_or((rest, "/"), |(a, p)| (a, p));
        let (status, _body) = reqwest_lite_get(addr, &format!("/{path}")).await?;
        Ok(LiteResponse { status })
    }
}

struct LiteResponse {
    status: u16,
}

impl LiteResponse {
    fn status(&self) -> StatusCode {
        StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

fn reqwest_lite_client() -> LiteClient {
    LiteClient
}
