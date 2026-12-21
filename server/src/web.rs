//! Embedded PWA asset serving, security headers, and compression middleware.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Extension;
use axum::Router;
use axum::body::Body;
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use tower::ServiceBuilder;
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::AppState;
use crate::error::{AppError, request_id_middleware};

/// Content Security Policy allowing the app's own scripts, styles, images, manifest, and service worker,
/// and Google's sign-in button: its script, the iframe it opens, its stylesheet, and the endpoints it calls.
/// `script-src` is the app's own origin and Google's script, and never an `unsafe-inline`.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self' https://accounts.google.com/gsi/client; style-src 'self' 'unsafe-inline' https://accounts.google.com/gsi/style; img-src 'self' data:; manifest-src 'self'; worker-src 'self'; connect-src 'self' https://accounts.google.com/gsi/; frame-src https://accounts.google.com/gsi/; frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

/// Keeps the app's documents in a browsing context group of their own, while
/// letting them open popups they keep talking to. Google's button needs that
/// where the browser's FedCM is off: without it its popup comes up blank.
const CROSS_ORIGIN_OPENER_POLICY: &str = "same-origin; same-origin-allow-popups";

const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";

/// One static asset resolved from an [`Assets`] source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedAsset {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// Read-only asset store abstraction so HTTP tests can supply in-memory bundles.
pub trait Assets: Send + Sync {
    fn get(&self, path: &str) -> Option<EmbeddedAsset>;
}

#[derive(rust_embed::RustEmbed)]
#[folder = "../web/dist/"]
struct DistFolder;

/// Production [`Assets`] backed by `web/dist/` embedded into the release binary via `rust-embed`.
#[derive(Debug, Default, Clone, Copy)]
pub struct EmbeddedAssets;

impl EmbeddedAssets {
    pub fn new() -> Self {
        Self
    }
}

impl Assets for EmbeddedAssets {
    fn get(&self, path: &str) -> Option<EmbeddedAsset> {
        if !is_safe_asset_path(path) {
            return None;
        }
        let file = DistFolder::get(path)?;
        let bytes = file.data.into_owned();
        let content_type = content_type_for_path(path).to_owned();
        Some(EmbeddedAsset {
            bytes,
            content_type,
        })
    }
}

/// In-memory [`Assets`] implementation for unit and HTTP integration tests.
#[derive(Debug, Default, Clone)]
pub struct MemoryAssets {
    files: HashMap<String, Vec<u8>>,
}

impl MemoryAssets {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_file(mut self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        self.files.insert(path.into(), bytes.into());
        self
    }
}

impl Assets for MemoryAssets {
    fn get(&self, path: &str) -> Option<EmbeddedAsset> {
        if !is_safe_asset_path(path) {
            return None;
        }
        let bytes = self.files.get(path)?.clone();
        let content_type = content_type_for_path(path).to_owned();
        Some(EmbeddedAsset {
            bytes,
            content_type,
        })
    }
}

fn is_safe_asset_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && !path.starts_with('/')
        && !path.split('/').any(|segment| segment == "..")
}

fn content_type_for_path(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".js") || path.ends_with(".mjs") {
        "text/javascript; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".json") {
        "application/json"
    } else if path.ends_with(".webmanifest") {
        "application/manifest+json"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".ico") {
        "image/x-icon"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else if path.ends_with(".woff2") {
        "font/woff2"
    } else if path.ends_with(".txt") {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

fn is_no_cache_file(path: &str) -> bool {
    path == "index.html" || path == ".gitkeep" || path == "sw.js" || path.ends_with(".webmanifest")
}

/// Whether a response is a document, as its `Content-Type` says. A response
/// with none is not one yet.
fn is_document(response: &Response) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("text/html")
        })
}

/// Builds the full HTTP router serving `api` under `/api`, `/healthz`, and
/// embedded PWA assets.
///
/// `api` is the `/api` router, still waiting for its state; the state given
/// here serves it too. Nesting strips the `/api` prefix, so the API's routes
/// and middleware see only the path that follows.
pub fn router_with_assets(
    state: AppState,
    assets: Arc<dyn Assets>,
    api: Router<AppState>,
) -> Router {
    let security_stack = ServiceBuilder::new()
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("no-sniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("x-frame-options"),
            HeaderValue::from_static("DENY"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("referrer-policy"),
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        ))
        .layer(CompressionLayer::new())
        // A document's header, and only a document's: on anything else the
        // browser ignores it, and a document is the shell or a page the API
        // sends the browser to. Innermost, under compression, where a response
        // still has the body a route made.
        .layer(SetResponseHeaderLayer::overriding(
            HeaderName::from_static("cross-origin-opener-policy"),
            |response: &Response| {
                is_document(response).then(|| HeaderValue::from_static(CROSS_ORIGIN_OPENER_POLICY))
            },
        ));

    Router::new()
        .route("/healthz", axum::routing::get(crate::health::check))
        .nest("/api", api)
        .fallback(serve_spa)
        .layer(Extension(assets))
        .with_state(state)
        .layer(security_stack)
        .layer(axum::middleware::from_fn(request_id_middleware))
}

async fn serve_spa(uri: Uri, Extension(assets): Extension<Arc<dyn Assets>>) -> Response {
    let path = uri.path();
    if path == "/api" || path.starts_with("/api/") {
        return AppError::NotFound.into_response();
    }

    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() {
        return serve_file(&*assets, "index.html", NO_CACHE);
    }

    if trimmed.ends_with('/') {
        return serve_file(&*assets, "index.html", NO_CACHE);
    }

    if let Some(asset) = assets.get(trimmed) {
        let cache = if is_no_cache_file(trimmed) {
            NO_CACHE
        } else {
            IMMUTABLE_CACHE
        };
        return asset_response(asset, cache);
    }

    if trimmed.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }

    serve_file(&*assets, "index.html", NO_CACHE)
}

fn serve_file(assets: &dyn Assets, path: &str, cache_control: &'static str) -> Response {
    match assets.get(path) {
        Some(asset) => asset_response(asset, cache_control),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn asset_response(asset: EmbeddedAsset, cache_control: &'static str) -> Response {
    let mut response = Response::new(Body::from(asset.bytes));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(&asset.content_type) {
        headers.insert(header::CONTENT_TYPE, ct);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    response
}
