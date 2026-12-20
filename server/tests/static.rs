use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use leadbuzz::AppState;
use leadbuzz::api_router;
use leadbuzz::config::Config;
use leadbuzz::web::{Assets, MemoryAssets, router_with_assets};
use serde_json::Value;
use tower::ServiceExt;

fn test_state() -> AppState {
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some("http://127.0.0.1:5173".to_owned()),
            _ => None,
        })
        .expect("test config loads"),
        db: sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .expect("build lazy pool"),
    }
}

fn sample_assets() -> Arc<dyn Assets> {
    Arc::new(
        MemoryAssets::new()
            .with_file(
                "index.html",
                b"<!doctype html><html><body><div id=\"root\">shell</div></body></html>".to_vec(),
            )
            .with_file(
                "assets/app-AbCd1234.js",
                b"console.log('leadbuzz shell payload for gzip compression verification');\n"
                    .repeat(4),
            )
            .with_file("assets/app-AbCd1234.css", b"body{color:#111}".to_vec()),
    )
}

/// The app as `router` assembles it, over in-memory assets.
fn test_app() -> Router {
    let state = test_state();
    let api = api_router(&state, Router::new());
    router_with_assets(state, sample_assets(), api)
}

async fn get(app: Router, uri: &str) -> axum::response::Response {
    app.oneshot(
        Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .expect("build request"),
    )
    .await
    .expect("router responds")
}

#[tokio::test]
async fn serves_hashed_assets_immutable_and_spa_routes_no_cache() {
    let app = test_app();

    let asset = get(app.clone(), "/assets/app-AbCd1234.js").await;
    assert_eq!(asset.status(), StatusCode::OK);
    assert_eq!(
        asset
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(
        asset
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/javascript; charset=utf-8")
    );

    let root = get(app.clone(), "/").await;
    assert_eq!(root.status(), StatusCode::OK);
    assert_eq!(
        root.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let root_body = String::from_utf8(
        to_bytes(root.into_body(), usize::MAX)
            .await
            .expect("read root")
            .to_vec(),
    )
    .expect("utf8");
    assert!(root_body.contains("id=\"root\""));

    let leads = get(app.clone(), "/leads").await;
    assert_eq!(leads.status(), StatusCode::OK);
    assert_eq!(
        leads
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let leads_body = String::from_utf8(
        to_bytes(leads.into_body(), usize::MAX)
            .await
            .expect("read leads")
            .to_vec(),
    )
    .expect("utf8");
    assert!(leads_body.contains("id=\"root\""));

    let api_missing = get(app, "/api/nope").await;
    assert_eq!(api_missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        api_missing
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let api_json: Value = serde_json::from_slice(
        &to_bytes(api_missing.into_body(), usize::MAX)
            .await
            .expect("read api 404"),
    )
    .expect("json");
    assert_eq!(api_json["error"]["code"], "not_found");
}

/// The value of the CSP directive `name`, as the header's `;`-separated list
/// carries it.
fn directive<'a>(csp: &'a str, name: &str) -> Option<&'a str> {
    csp.split(';')
        .map(str::trim)
        .find_map(|part| part.strip_prefix(name)?.strip_prefix(' '))
}

#[tokio::test]
async fn every_response_carries_security_headers_without_unsafe_inline_script() {
    let app = test_app();

    for path in ["/", "/leads", "/assets/app-AbCd1234.css", "/api/nope"] {
        let response = get(app.clone(), path).await;
        let headers = response.headers();

        assert_eq!(
            headers
                .get("x-content-type-options")
                .and_then(|v| v.to_str().ok()),
            Some("no-sniff"),
            "missing x-content-type-options on {path}"
        );
        assert_eq!(
            headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
            Some("DENY"),
            "missing x-frame-options on {path}"
        );
        assert_eq!(
            headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
            Some("strict-origin-when-cross-origin"),
            "missing referrer-policy on {path}"
        );

        let csp = headers
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            csp.contains("script-src 'self'"),
            "CSP must restrict script-src to 'self' on {path}, got: {csp}"
        );
        assert!(
            !csp.contains("script-src 'unsafe-inline'")
                && !csp.contains("script-src 'self' 'unsafe-inline'"),
            "CSP must not include script-src 'unsafe-inline' on {path}, got: {csp}"
        );
        assert!(
            csp.contains("manifest-src 'self'"),
            "CSP must allow manifest-src 'self' on {path}, got: {csp}"
        );

        // Google's button, and no more of Google: its script, the iframe and
        // the stylesheet it loads, and the endpoints it calls. `script-src`
        // is exactly the app's own origin and Google's script.
        for (name, value) in [
            (
                "script-src",
                "'self' https://accounts.google.com/gsi/client",
            ),
            ("frame-src", "https://accounts.google.com/gsi/"),
            ("connect-src", "'self' https://accounts.google.com/gsi/"),
            (
                "style-src",
                "'self' 'unsafe-inline' https://accounts.google.com/gsi/style",
            ),
        ] {
            assert_eq!(
                directive(csp, name),
                Some(value),
                "CSP directive {name} on {path}, got: {csp}"
            );
        }
        assert!(
            !csp.contains("unsafe-eval"),
            "CSP must not include 'unsafe-eval' on {path}, got: {csp}"
        );

        // The COOP is a document's header: the shell's, wherever it is served.
        let document = path == "/" || path == "/leads";
        assert_eq!(
            headers
                .get("cross-origin-opener-policy")
                .and_then(|v| v.to_str().ok()),
            document.then_some("same-origin; same-origin-allow-popups"),
            "cross-origin-opener-policy on {path}"
        );
    }

    // Verify CompressionLayer compresses responses when client accepts gzip.
    let compressed = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/assets/app-AbCd1234.js")
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("compressed response");
    assert_eq!(compressed.status(), StatusCode::OK);
    assert_eq!(
        compressed
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
}
