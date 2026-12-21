//! Google sign-in: the credential Google's button POSTs back, verified
//! against Google's public keys, and accepted once.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::rejection::FormRejection;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Form, Json};
use chrono::Utc;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Deserializer, Serialize, de::Visitor};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use tokio::sync::Mutex;
use ts_rs::TS;

use super::client_ip::ClientIp;
use super::magic_link::normalize_email;
use super::rate_limit::RateLimiter;
use super::seller;
use super::session;
use crate::AppError;
use crate::AppState;

/// Where Google publishes the keys its ID tokens are signed with: the
/// `jwks_uri` of `https://accounts.google.com/.well-known/openid-configuration`.
pub const GOOGLE_KEYS: &str = "https://www.googleapis.com/oauth2/v3/certs";

/// The cookie Google's script writes, whose value the credential POST carries.
const CSRF_COOKIE: &str = "g_csrf_token";

/// Sign-ins with Google one client address may make in a minute. A credential
/// cannot be forged, so this bounds what an anonymous caller can make the
/// server verify, and nothing more.
const ADDRESS_LIMIT: u32 = 10;
const MINUTE: Duration = Duration::from_secs(60);

/// Who Google signs ID tokens as, either way round.
const ISSUERS: [&str; 2] = ["accounts.google.com", "https://accounts.google.com"];

/// How far past `exp` a credential still verifies, for a clock that is a
/// little off.
const LEEWAY: Duration = Duration::from_secs(60);

/// The most a row of `used_google_tokens` is kept for. Google's credentials
/// last an hour.
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a key set is kept when Google's answer names no `max-age`.
const DEFAULT_FRESHNESS: Duration = Duration::from_secs(60 * 60);

/// The most a key set is kept, whatever `max-age` says.
const MAX_FRESHNESS: Duration = A_DAY.saturating_mul(30);

/// The least time between two fetches of the key set. A request that names a
/// key Google has not published cannot make every request a fetch.
pub(super) const MIN_REFETCH: Duration = Duration::from_secs(60);

/// How long one fetch of the key set may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The form Google's button POSTs: the ID token, and the CSRF token that says
/// the POST came from our own page.
#[derive(Deserialize)]
pub struct Credential {
    pub credential: Option<String>,
    pub g_csrf_token: Option<String>,
}

/// What the client asks about sign-in: whether Google is on, and the client
/// ID to render its button with when it is.
#[derive(Debug, Serialize, TS)]
#[ts(export_to = "AuthConfig.ts")]
pub struct AuthConfig {
    /// The OAuth client ID, public by design. `None` where none is set, and
    /// there the button is not shown.
    pub google: Option<String>,
}

/// What a Google ID token says that sign-in keeps. The signature, the
/// audience, the issuer, and the expiry are checked by the JWT library
/// before these are read.
#[derive(Debug, Deserialize)]
pub struct GoogleClaims {
    /// Google's id for the account, which outlives a changed address.
    pub sub: String,
    /// When the credential expires, as seconds since the Unix epoch.
    pub exp: u64,
    /// The address, as Google has it.
    pub email: String,
    /// Whether Google has verified the address.
    #[serde(deserialize_with = "email_verified")]
    pub email_verified: bool,
    /// The account's name, when the seller gave Google one.
    pub name: Option<String>,
    /// The Workspace domain the account belongs to, when it belongs to one.
    pub hd: Option<String>,
}

/// `email_verified`, which Google documents as a boolean and writes as the
/// string `"true"` in its sample token: both are read, and nothing else is.
fn email_verified<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    struct Verified;

    impl Visitor<'_> for Verified {
        type Value = bool;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a boolean, or the string \"true\" or \"false\"")
        }

        fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<bool, E> {
            Ok(value)
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<bool, E> {
            match value {
                "true" => Ok(true),
                "false" => Ok(false),
                other => Err(E::unknown_variant(other, &["true", "false"])),
            }
        }
    }

    deserializer.deserialize_any(Verified)
}

/// Where Google's public keys come from.
pub trait KeySource: Send + Sync + fmt::Debug {
    /// Google's public keys, as they must be to verify a credential signed
    /// with `kid`. A source that caches them fetches them again when it holds
    /// no such key.
    fn keys<'a>(&'a self, kid: Option<&'a str>) -> Keys<'a>;
}

/// The future [`KeySource::keys`] returns.
pub type Keys<'a> = Pin<Box<dyn Future<Output = Result<Arc<JwkSet>, KeyError>> + Send + 'a>>;

/// Google's keys could not be read. Every caller gets the same 503, whatever
/// it was; the cause goes to the log.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct KeyError(pub String);

/// Google's keys over HTTPS, fetched from [`GOOGLE_KEYS`] and kept for as long
/// as its `Cache-Control` allows.
#[derive(Debug)]
pub struct GoogleKeys {
    http: reqwest::Client,
    endpoint: String,
    /// Held across a fetch, so requests arriving together share it.
    cache: Mutex<Option<Cached>>,
}

/// A key set as it was last fetched.
#[derive(Debug)]
pub(super) struct Cached {
    pub(super) keys: Arc<JwkSet>,
    /// When Google's `Cache-Control` says the set must be fetched again.
    pub(super) fresh_until: Instant,
    pub(super) fetched_at: Instant,
}

impl GoogleKeys {
    /// Reads the keys from `endpoint`, which is Google's unless a test stands
    /// in.
    pub fn new(endpoint: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .tls_backend_rustls()
            // Google's answer is final: a redirect is one more answer that is
            // not a key set.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(FETCH_TIMEOUT)
            .build()
            .expect("the client is configured here, and a client so configured builds");
        Self {
            http,
            endpoint: endpoint.into(),
            cache: Mutex::new(None),
        }
    }

    /// Reads the key set, and how long its answer may be kept.
    async fn fetch(&self) -> Result<(JwkSet, Duration), KeyError> {
        let response = self
            .http
            .get(&self.endpoint)
            .send()
            .await
            .map_err(|cause| KeyError(cause.to_string()))?;
        let fresh_for = max_age(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
        );
        if !response.status().is_success() {
            return Err(KeyError(format!(
                "google's keys answered {}",
                response.status()
            )));
        }
        let keys: JwkSet = response
            .json()
            .await
            .map_err(|cause| KeyError(cause.to_string()))?;
        if keys.keys.is_empty() {
            return Err(KeyError("google's key set is empty".to_owned()));
        }

        Ok((keys, fresh_for))
    }
}

impl KeySource for GoogleKeys {
    fn keys<'a>(&'a self, kid: Option<&'a str>) -> Keys<'a> {
        Box::pin(async move {
            let mut cache = self.cache.lock().await;
            if let Some(cached) = cache.as_ref()
                && reusable(cached, kid, Instant::now())
            {
                return Ok(Arc::clone(&cached.keys));
            }
            let (fetched, fresh_for) = self.fetch().await?;
            let now = Instant::now();
            let keys = Arc::new(fetched);
            *cache = Some(Cached {
                keys: Arc::clone(&keys),
                fresh_until: now + fresh_for,
                fetched_at: now,
            });

            Ok(keys)
        })
    }
}

/// How long a key set may be kept, as its `Cache-Control` says: its
/// `max-age`, nothing at all for `no-store` or `no-cache`, and an hour when it
/// says neither.
pub(super) fn max_age(cache_control: Option<&str>) -> Duration {
    let Some(cache_control) = cache_control else {
        return DEFAULT_FRESHNESS;
    };
    for directive in cache_control.split(',').map(str::trim) {
        let directive = directive.to_ascii_lowercase();
        if let Some(seconds) = directive.strip_prefix("max-age=") {
            return seconds
                .trim()
                .parse::<u64>()
                .map_or(DEFAULT_FRESHNESS, |seconds| {
                    Duration::from_secs(seconds).min(MAX_FRESHNESS)
                });
        }
        if directive == "no-store" || directive == "no-cache" {
            return Duration::ZERO;
        }
    }

    DEFAULT_FRESHNESS
}

/// Whether a cached set may verify a credential that names `kid`: it is fresh
/// and holds the key, or it was fetched too recently to fetch again whatever
/// it holds.
pub(super) fn reusable(cached: &Cached, kid: Option<&str>, now: Instant) -> bool {
    let held = kid.is_none_or(|kid| {
        cached
            .keys
            .keys
            .iter()
            .any(|key| key.common.key_id.as_deref() == Some(kid))
    });

    (now < cached.fresh_until && held) || now.duration_since(cached.fetched_at) < MIN_REFETCH
}

/// Whether Google vouches for the owner of `email`: for Gmail, which it
/// hosts, and for a Workspace account, which it administers. Any other Google
/// account may have been opened with somebody else's address, which is
/// Google's own warning.
pub(super) fn authoritative(email: &str, hd: Option<&str>) -> bool {
    email.ends_with("@gmail.com") || hd.is_some_and(|hd| !hd.is_empty())
}

/// What a credential must be to be Google's for this app: signed with RS256,
/// for our client ID, by Google, and not expired.
fn validation(client_id: &str) -> Validation {
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[client_id]);
    validation.set_issuer(&ISSUERS);
    // Checked only where present, unless required: a token with no audience
    // at all would otherwise pass.
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);
    validation.leeway = LEEWAY.as_secs();
    validation
}

/// The id of the key a credential says signed it, which chooses the key. A
/// credential that is not a JWT has none to give, and is refused.
fn key_id(credential: &str) -> Result<Option<String>, AppError> {
    decode_header(credential)
        .map(|header| header.kid)
        .map_err(refused)
}

/// The claims of `credential`, once a key of `keys` has verified the
/// signature, and the library has checked the audience, the issuer, and the
/// expiry. A credential names its key; one that names none is tried against
/// every key.
fn verified(
    credential: &str,
    kid: Option<&str>,
    keys: &JwkSet,
    validation: &Validation,
) -> Result<GoogleClaims, AppError> {
    let mut failure = None;
    for jwk in keys
        .keys
        .iter()
        .filter(|jwk| kid.is_none_or(|kid| jwk.common.key_id.as_deref() == Some(kid)))
    {
        let Ok(key) = DecodingKey::from_jwk(jwk) else {
            continue;
        };
        match decode::<GoogleClaims>(credential, &key, validation) {
            Ok(token) => return Ok(token.claims),
            Err(error) => failure = Some(error),
        }
    }

    Err(refused(failure.map_or_else(
        || "no key of that id".to_owned(),
        |error| error.to_string(),
    )))
}

/// How long the row that spends a credential must outlive it: until the
/// credential stops verifying, leeway included, so no credential is accepted
/// twice. A day is the most, and Google's credentials last an hour.
fn spent_for(exp: u64) -> Duration {
    let now = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
    Duration::from_secs(exp.saturating_sub(now).saturating_add(LEEWAY.as_secs())).min(A_DAY)
}

/// Answers 401 for a credential that did not pass `why`. Every refusal reads
/// the same to the browser, so nothing can be told from the answer; the log
/// keeps the reason, and never the credential.
fn refused(why: impl fmt::Display) -> AppError {
    tracing::warn!(reason = %why, "a Google credential was refused");
    AppError::Unauthorized
}

impl GoogleClaims {
    /// The address as the sellers table keeps it: trimmed and lowercase, and
    /// only for an account Google has verified the address of. An unverified
    /// address says nothing about who signed, and a token whose address is not
    /// one is not a credential.
    fn address(&self) -> Result<String, AppError> {
        if !self.email_verified {
            return Err(refused("an address Google has not verified"));
        }
        normalize_email(&self.email).map_err(|_| refused("an address no mail could reach"))
    }

    /// The name a new seller starts with: the one Google has, or the local
    /// part of the address.
    fn display_name(&self, email: &str) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(
                || {
                    email
                        .split_once('@')
                        .map_or(email, |(local, _)| local)
                        .to_owned()
                },
                str::to_owned,
            )
    }
}

/// The message the CSRF check fails with.
const CSRF_MISMATCH: &str = "the sign-in request could not be matched to this browser";

/// The page a seller gets whose address this Google account cannot vouch
/// for. It is the browser that is sent here, so it is HTML, and it carries
/// no script.
const EMAIL_LINK_PAGE: &str = "<!doctype html>
<html lang=\"en\">
<head>
<meta charset=\"utf-8\">
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
<title>Ask for a sign-in link</title>
</head>
<body>
<h1>Ask for a sign-in link</h1>
<p>This Google account cannot sign you in to leadbuzz. Ask for a sign-in
link for your email address instead: it works once, and it signs you in.</p>
<p><a href=\"/sign-in\">Ask for a sign-in link</a></p>
</body>
</html>
";

/// How a verified credential ends: signed in, or sent to the email link.
enum SignedIn {
    Session(String),
    EmailLink,
}

/// Records `token_hash` as spent until `expires_in` from now, and says
/// whether that was new. One statement, so two requests can never both spend
/// a credential. Expired rows go first, as whenever the table is written.
async fn spend(
    db: &mut PgConnection,
    token_hash: &[u8],
    expires_in: Duration,
) -> Result<bool, AppError> {
    sqlx::query!("DELETE FROM used_google_tokens WHERE expires_at < now()")
        .execute(&mut *db)
        .await?;

    Ok(sqlx::query_scalar!(
        "INSERT INTO used_google_tokens (token_hash, expires_at)
         VALUES ($1, now() + $2)
         ON CONFLICT (token_hash) DO NOTHING
         RETURNING token_hash",
        token_hash,
        // An interval is Postgres's type for a duration.
        expires_in as _,
    )
    .fetch_optional(db)
    .await?
    .is_some())
}

/// Signs a verified account in: spends the credential, finds, links, or
/// creates its seller, and starts a session, in one transaction, so none of
/// the three is left behind when another fails.
async fn signed_in(
    state: &AppState,
    claims: &GoogleClaims,
    token_hash: &[u8],
) -> Result<SignedIn, AppError> {
    let mut tx = state.db.begin().await?;
    if !spend(&mut tx, token_hash, spent_for(claims.exp)).await? {
        return Err(refused("already used"));
    }

    // Google's id comes first, and is the only thing a known account is
    // found by: an address can change, and a claim to one proves nothing
    // where Google is not authoritative.
    let email = claims.address()?;
    let seller = match seller::get_by_google_sub(&mut tx, &claims.sub).await? {
        Some(seller) => seller,
        // Where Google does not vouch for the address, nothing is made and
        // nothing is linked, whether or not an account has it. An account so
        // made would be the signer's, and whoever owns the address would land
        // in it with the email link.
        None if !authoritative(&email, claims.hd.as_deref()) => {
            return Ok(SignedIn::EmailLink);
        }
        None => match seller::find_by_email(&mut tx, &email).await? {
            None => match seller::create_with_google(
                &mut tx,
                &email,
                &claims.display_name(&email),
                &claims.sub,
            )
            .await?
            {
                Some(seller) => seller,
                // The address was taken a moment ago, by a request racing this
                // one. When it was this same account's, that request made the
                // seller, and it is signed in here all the same.
                None => match seller::get_by_google_sub(&mut tx, &claims.sub).await? {
                    Some(seller) => seller,
                    None => return Ok(SignedIn::EmailLink),
                },
            },
            // A link returns nothing when another Google account already
            // holds this account: it is left as it is.
            Some(found) => match seller::link_google(&mut tx, found.id, &claims.sub).await? {
                Some(seller) => seller,
                None => return Ok(SignedIn::EmailLink),
            },
        },
    };

    let session = session::start(&mut tx, seller.id, state.config.session_ttl).await?;
    tx.commit().await?;

    Ok(SignedIn::Session(session))
}

/// Handles `GET /api/auth/config`: whether Google is on, and with which
/// client ID.
pub(super) async fn config(State(state): State<AppState>) -> Json<AuthConfig> {
    Json(AuthConfig {
        google: state.config.google_client_id.clone(),
    })
}

/// Handles `POST /api/auth/google`, where Google's button sends the seller.
/// A verified credential signs its account in, and the browser lands on `/`.
/// A sign-in over the limit is refused before a key is read.
pub(super) async fn sign_in(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Extension(limiter): Extension<Arc<RateLimiter>>,
    Extension(keys): Extension<Arc<dyn KeySource>>,
    headers: HeaderMap,
    payload: Result<Form<Credential>, FormRejection>,
) -> Result<Response, AppError> {
    let Form(body) = payload.map_err(|_| AppError::Validation(CSRF_MISMATCH.to_owned()))?;
    // Google's own check, and the first one: it comes before a key is read or
    // a row is written.
    let in_cookie = session::cookie_value(&headers, CSRF_COOKIE);
    let mismatched = body
        .g_csrf_token
        .as_deref()
        .is_none_or(|token| token.is_empty() || Some(token) != in_cookie);
    if mismatched {
        return Err(AppError::Validation(CSRF_MISMATCH.to_owned()));
    }

    let Some(client_id) = state.config.google_client_id.as_deref() else {
        return Err(AppError::NotFound);
    };

    if let Some(retry_after) = limiter.check(&format!("google/{ip}"), ADDRESS_LIMIT, MINUTE) {
        return Err(AppError::TooManyRequests { retry_after });
    }
    let Some(credential) = body
        .credential
        .as_deref()
        .filter(|credential| !credential.is_empty())
    else {
        return Err(refused("no credential"));
    };
    let kid = key_id(credential)?;
    let key_set = keys.keys(kid.as_deref()).await.map_err(|cause| {
        tracing::error!(error = %cause, "google's public keys were not read");
        AppError::Unavailable
    })?;
    let claims = verified(credential, kid.as_deref(), &key_set, &validation(client_id))?;
    let token_hash = Sha256::digest(credential);

    Ok(
        match signed_in(&state, &claims, token_hash.as_slice()).await? {
            SignedIn::Session(token) => {
                let cookie = session::cookie(
                    &token,
                    state.config.session_ttl,
                    session::secure(&state.config),
                );
                (
                    StatusCode::SEE_OTHER,
                    [
                        (header::LOCATION, "/".to_owned()),
                        (header::SET_COOKIE, cookie),
                    ],
                )
                    .into_response()
            }
            // Nothing was committed, so the email link is the way on.
            SignedIn::EmailLink => (
                StatusCode::FORBIDDEN,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                EMAIL_LINK_PAGE,
            )
                .into_response(),
        },
    )
}
