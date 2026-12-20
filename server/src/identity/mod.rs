//! Sign-in and sessions, and the machinery every later module stands on.

pub mod auth;
pub mod client_ip;
pub mod google;
pub mod magic_link;
pub mod mailer;
pub mod origin;
pub mod rate_limit;
pub mod seller;
pub mod session;

pub use seller::{Seller, get_seller};

use std::sync::Arc;

use axum::Extension;
use axum::Router;
use axum::routing::{get, post};

use google::{GOOGLE_KEYS, GoogleKeys, KeySource};
use mailer::{LogMailer, Mailer, RESEND_API, ResendMailer};
use rate_limit::RateLimiter;

use crate::AppState;
use crate::config::Config;

/// The module's own collaborators. They ride as `Extension`s on the module's
/// router, so `AppState` stays what `foundation` defined and a test builds
/// the router with its own.
pub struct Services {
    pub limiter: Arc<RateLimiter>,
    pub mailer: Arc<dyn Mailer>,
    /// Google's public keys, which every sign-in with Google is read against.
    pub keys: Arc<dyn KeySource>,
}

impl Services {
    /// The services the binary runs with for `config`. With a Resend key and
    /// an address to send from, mail goes through Resend; with either one
    /// missing, the log mailer stands in, and sends nowhere outside
    /// development.
    pub fn new(config: &Config) -> Self {
        let mailer: Arc<dyn Mailer> = match (&config.resend_api_key, &config.email_from) {
            (Some(key), Some(from)) => Arc::new(ResendMailer::new(
                key.clone().into(),
                from.clone(),
                RESEND_API,
            )),
            _ => Arc::new(LogMailer::new(config.env)),
        };

        Self {
            limiter: Arc::new(RateLimiter::new()),
            mailer,
            keys: Arc::new(GoogleKeys::new(GOOGLE_KEYS)),
        }
    }
}

/// The module's routes, as the `/api` router mounts them: `/me`, the
/// signed-in seller, read, renamed, and deleted; `/auth/logout`;
/// `/auth/magic-link` with its `/verify`, which ask for a sign-in link and
/// use it; and `/auth/config` with `/auth/google`, which tell whether Google
/// is on and sign in with it.
pub fn routes(services: Services) -> Router<AppState> {
    Router::new()
        .route(
            "/me",
            get(seller::me)
                .patch(seller::rename)
                .delete(seller::delete_account),
        )
        .route("/auth/config", get(google::config))
        .route("/auth/logout", post(session::logout))
        .route("/auth/magic-link", post(magic_link::request))
        .route("/auth/magic-link/verify", post(magic_link::verify))
        .route("/auth/google", post(google::sign_in))
        .layer(Extension(services.limiter))
        .layer(Extension(services.mailer))
        .layer(Extension(services.keys))
}

#[cfg(test)]
mod tests;
