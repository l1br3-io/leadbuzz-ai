//! Sign-in links: the token row, and the requests that mail one and use it.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use ts_rs::TS;
use uuid::Uuid;

use super::client_ip::ClientIp;
use super::mailer::{Mail, Mailer};
use super::rate_limit::RateLimiter;
use super::seller::{Seller, get_or_create_by_email};
use super::session::{self, random_bytes};
use crate::AppError;
use crate::AppState;

/// Link requests one client address may make in a minute.
const ADDRESS_LIMIT: u32 = 5;
const MINUTE: Duration = Duration::from_secs(60);

/// Link requests one client address may make for one email in ten minutes.
const EMAIL_LIMIT: u32 = 3;
const TEN_MINUTES: Duration = Duration::from_secs(10 * 60);

/// Link uses one client address may make in a minute. A token cannot be
/// guessed, so this bounds what an anonymous caller can make the server look
/// up, and nothing more.
const USE_LIMIT: u32 = 10;

/// The longest an address can be and still be one.
const EMAIL_MAX_LEN: usize = 254;
/// The longest the part before the `@` can be.
const LOCAL_MAX_LEN: usize = 64;
/// The longest the part after the `@` can be.
const DOMAIN_MAX_LEN: usize = 253;

/// The longest a `next` path can be and still be kept.
const NEXT_MAX_CHARS: usize = 200;

const IMPLAUSIBLE_EMAIL: &str = "enter a valid email address";
const NO_EMAIL: &str = "send a JSON body with an email";
const LINK_NOT_USABLE: &str = "this link is not valid; ask for a new one";

/// What asks for a link: the address, and where to go once signed in.
#[derive(Debug, Deserialize, TS)]
#[ts(export_to = "MagicLinkRequest.ts")]
pub struct MagicLinkRequest {
    pub email: String,
    pub next: Option<String>,
}

/// What answers a link request: the address, as it was understood.
#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export_to = "LinkRequested.ts")]
pub struct LinkRequested {
    pub email: String,
}

impl IntoResponse for LinkRequested {
    fn into_response(self) -> Response {
        (StatusCode::ACCEPTED, Json(self)).into_response()
    }
}

/// What uses a link: the token from it.
#[derive(Debug, Deserialize, TS)]
#[ts(export_to = "VerifyLink.ts")]
pub struct VerifyLink {
    pub token: String,
}

/// What answers a used link: the seller signed in, and where to go next.
#[derive(Debug, Serialize, TS)]
#[ts(export_to = "LinkUsed.ts")]
pub struct LinkUsed {
    pub seller: Seller,
    pub next: Option<String>,
}

/// A link token's row, as the seller who used it needs it.
#[derive(Debug, FromRow)]
pub struct SignInToken {
    pub email: String,
    pub next: Option<String>,
}

/// The address trimmed and lowercased, or 422 when it does not look like one
/// a mail could reach.
pub fn normalize_email(raw: &str) -> Result<String, AppError> {
    let email = raw.trim().to_ascii_lowercase();

    if plausible(&email) {
        Ok(email)
    } else {
        Err(AppError::Validation(IMPLAUSIBLE_EMAIL.to_owned()))
    }
}

/// Whether `email` looks like an address: `local@domain`, plain ASCII, with a
/// domain that has a dot in it.
fn plausible(email: &str) -> bool {
    if !email.is_ascii() || email.len() > EMAIL_MAX_LEN {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };

    let local = !local.is_empty()
        && local.len() <= LOCAL_MAX_LEN
        && local.bytes().all(|byte| byte.is_ascii_graphic());
    let labels: Vec<&str> = domain.split('.').collect();
    let domain = domain.len() <= DOMAIN_MAX_LEN
        && labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });

    local && domain
}

/// `next` when it is a path on our own origin: it starts with exactly one
/// `/`, and is at most 200 characters. Anything else is dropped, and the
/// seller lands on `/`.
pub fn safe_next(raw: Option<&str>) -> Option<&str> {
    let next = raw?;
    let rest = next.strip_prefix('/')?;

    // A second slash would leave the origin, and a browser reads a backslash
    // as one.
    if rest.starts_with(['/', '\\']) || next.chars().count() > NEXT_MAX_CHARS {
        return None;
    }
    Some(next)
}

/// The link a mail carries: the sign-in page with the token, and `next` when
/// there is one.
pub fn link(origin: &str, token: &str, next: Option<&str>) -> String {
    let mut url = format!("{origin}/sign-in?token={token}");
    if let Some(next) = next {
        write!(url, "&next={}", query_encoded(next)).expect("writing to a String cannot fail");
    }
    url
}

/// `value` as one query parameter: every byte but the unreserved ones is
/// percent-encoded, so a `?` or `&` inside it stays inside.
fn query_encoded(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(char::from(byte));
            }
            other => {
                write!(encoded, "%{other:02X}").expect("writing to a String cannot fail");
            }
        }
    }
    encoded
}

/// The mail that carries `link`, which lives for `ttl` and works once: the
/// same words as text and as HTML, where the link is the anchor too.
pub fn link_mail(to: &str, link: &str, ttl: Duration) -> Mail {
    let minutes = ttl.as_secs() / 60;
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    let lifetime = format!(
        "The link expires in {minutes} {unit} and works once. If you did not ask for it, you can ignore this mail."
    );
    let shown = html_escaped(link);

    Mail {
        to: to.to_owned(),
        subject: "Your leadbuzz sign-in link".to_owned(),
        text: format!("Sign in to leadbuzz by opening this link:\n\n{link}\n\n{lifetime}"),
        html: format!(
            "<p>Sign in to leadbuzz by opening this link:</p>\n<p><a href=\"{shown}\">{shown}</a></p>\n<p>{lifetime}</p>"
        ),
    }
}

/// `value` as text in an HTML document, and as an attribute's value. The `&`
/// goes first, so the entities written for it are left as they are.
fn html_escaped(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Writes a token for `email` and returns it: 32 random bytes in base64url.
/// The row holds their SHA-256, `next`, and an expiry `ttl` away.
pub async fn issue(
    db: &mut PgConnection,
    email: &str,
    next: Option<&str>,
    ttl: Duration,
) -> Result<String, AppError> {
    delete_expired(db).await?;

    let bytes = random_bytes()?;
    let hash = Sha256::digest(bytes);
    sqlx::query!(
        "INSERT INTO sign_in_tokens (id, email, next, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, now() + $5)",
        Uuid::now_v7(),
        email,
        next,
        hash.as_slice(),
        // An interval is Postgres's type for a duration.
        ttl as _,
    )
    .execute(db)
    .await?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Consumes a link and returns who asked for it. The consume is one
/// statement, so two requests can never both succeed with the same token. A
/// token that is unknown, expired, or already used returns [`None`].
pub async fn consume(
    tx: &mut PgConnection,
    token_hash: &[u8],
) -> Result<Option<SignInToken>, AppError> {
    delete_expired(tx).await?;

    Ok(sqlx::query_as!(
        SignInToken,
        "UPDATE sign_in_tokens SET used_at = now()
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now()
         RETURNING email, next",
        token_hash,
    )
    .fetch_optional(tx)
    .await?)
}

/// Deletes the link tokens that have expired. The table is written through
/// [`issue`] and [`consume`], which run this first: as everywhere, expired
/// rows go whenever the table is written, and there is no timer.
pub async fn delete_expired(db: &mut PgConnection) -> Result<(), AppError> {
    sqlx::query!("DELETE FROM sign_in_tokens WHERE expires_at < now()")
        .execute(db)
        .await?;
    Ok(())
}

/// Handles `POST /api/auth/magic-link`. Every plausible address gets the same
/// 202, whether or not it has an account: the account is made when the link
/// is used. A request over a limit is refused before it costs a row or a
/// mail.
pub(super) async fn request(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Extension(limiter): Extension<Arc<RateLimiter>>,
    Extension(mailer): Extension<Arc<dyn Mailer>>,
    payload: Result<Json<MagicLinkRequest>, JsonRejection>,
) -> Result<LinkRequested, AppError> {
    let Json(body) = payload.map_err(|_| AppError::Validation(NO_EMAIL.to_owned()))?;
    let email = normalize_email(&body.email)?;
    let next = safe_next(body.next.as_deref());

    for (key, limit, window) in [
        (format!("magic-link/{ip}"), ADDRESS_LIMIT, MINUTE),
        (format!("magic-link/{ip}/{email}"), EMAIL_LIMIT, TEN_MINUTES),
    ] {
        if let Some(retry_after) = limiter.check(&key, limit, window) {
            return Err(AppError::TooManyRequests { retry_after });
        }
    }

    let ttl = state.config.magic_link_ttl;
    let mut conn = state.db.acquire().await?;
    let token = issue(&mut conn, &email, next, ttl).await?;
    let mail = link_mail(
        &email,
        &link(state.config.public_origin.as_str(), &token, next),
        ttl,
    );

    // The cause goes to the log; the answer is the same for every address.
    if let Err(cause) = mailer.send(&mail).await {
        tracing::error!(error = %cause, "a sign-in mail was not sent");
        return Err(AppError::Unavailable);
    }
    Ok(LinkRequested { email })
}

/// Handles `POST /api/auth/magic-link/verify`: the link is consumed, its
/// seller is signed in, and the answer says where to go. Anything that is not
/// a usable token gets one 422, so a used, an expired, and an unknown link
/// cannot be told apart. A use over the limit is refused before it costs a
/// lookup.
pub(super) async fn verify(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Extension(limiter): Extension<Arc<RateLimiter>>,
    payload: Result<Json<VerifyLink>, JsonRejection>,
) -> Result<Response, AppError> {
    let not_usable = || AppError::Validation(LINK_NOT_USABLE.to_owned());
    let Json(body) = payload.map_err(|_| not_usable())?;
    let Ok(token) = URL_SAFE_NO_PAD.decode(&body.token) else {
        return Err(not_usable());
    };

    if let Some(retry_after) = limiter.check(&format!("magic-link/verify/{ip}"), USE_LIMIT, MINUTE)
    {
        return Err(AppError::TooManyRequests { retry_after });
    }

    // One transaction: a link is consumed only if the session it starts is written.
    let mut tx = state.db.begin().await?;
    let hash = Sha256::digest(token);
    let Some(link) = consume(&mut tx, hash.as_slice()).await? else {
        return Err(not_usable());
    };
    let seller = get_or_create_by_email(&mut tx, &link.email).await?;
    let session = session::start(&mut tx, seller.id, state.config.session_ttl).await?;
    tx.commit().await?;

    let cookie = session::cookie(
        &session,
        state.config.session_ttl,
        session::secure(&state.config),
    );
    // A path that is not safe is never handed back, wherever the row came from.
    let next = safe_next(link.next.as_deref()).map(str::to_owned);
    let body = Json(LinkUsed { seller, next });

    Ok(([(header::SET_COOKIE, cookie)], body).into_response())
}
