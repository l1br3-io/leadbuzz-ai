//! What the API test files share: the app's state, and a seller signed in by
//! a session row the test inserts itself. No test depends on a sign-in flow.

use std::time::Duration;

use leadbuzz::AppState;
use leadbuzz::config::Config;
use leadbuzz::identity::{Seller, seller, session};
use sqlx::PgPool;

/// The origin the test config names, which a state-changing request sends.
pub const OWN_ORIGIN: &str = "http://127.0.0.1:5173";

pub fn state(pool: &PgPool, env: &str) -> AppState {
    // Production does not start without the mail keys, nor without the Google
    // client ID. They go in only there: a mail key is a mailer that sends to
    // Resend, and no test reaches Resend. The client ID is a public string.
    let mail_keys = env == "production";
    AppState {
        config: Config::from_lookup(|key| match key {
            "LEADBUZZ_DATABASE_URL" => Some("postgres:///leadbuzz_test".to_owned()),
            "LEADBUZZ_PUBLIC_ORIGIN" => Some(OWN_ORIGIN.to_owned()),
            "LEADBUZZ_ENV" => Some(env.to_owned()),
            "LEADBUZZ_RESEND_API_KEY" => mail_keys.then(|| "re_test_key".to_owned()),
            "LEADBUZZ_EMAIL_FROM" => mail_keys.then(|| "leadbuzz <noreply@example.com>".to_owned()),
            "LEADBUZZ_GOOGLE_CLIENT_ID" => {
                mail_keys.then(|| "123456789012-abc.apps.googleusercontent.com".to_owned())
            }
            _ => None,
        })
        .expect("test config loads"),
        db: pool.clone(),
    }
}

/// The seller at `email`, signed in for a day by a session row the test
/// inserts: the cookie that carries the session, and the seller.
pub async fn signed_in(pool: &PgPool, email: &str) -> (String, Seller) {
    let mut conn = pool.acquire().await.expect("a connection");
    let seller = seller::create(&mut conn, email, "Ada Lovelace", None)
        .await
        .expect("a seller is created");
    let token = session::start(&mut conn, seller.id, Duration::from_secs(24 * 60 * 60))
        .await
        .expect("a session starts");

    (format!("{}={token}", session::COOKIE_NAME), seller)
}
