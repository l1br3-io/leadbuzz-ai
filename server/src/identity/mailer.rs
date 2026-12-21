//! The mail a sign-in link travels in, and who sends it: Resend, or the log.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use crate::config::Env;

/// A mail to one address: its text, and the same words as HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Why a mail was not sent. The cause is for the log: whoever asked for the
/// mail gets the same 503, whatever it was. It never says the key.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MailError(pub String);

/// What one `Mailer::send` returns.
type Sending<'a> = Pin<Box<dyn Future<Output = Result<(), MailError>> + Send + 'a>>;

/// Sends a mail. The binary picks its mailer by its configuration, and a test
/// passes a fake. `Debug` names the mailer, and shows no key.
pub trait Mailer: Send + Sync + fmt::Debug {
    fn send<'a>(&'a self, mail: &'a Mail) -> Sending<'a>;
}

/// Writes the mail to the log, so a developer reads the link from the
/// terminal. That is safe in development only: anywhere else it sends
/// nothing, and the request it was part of answers 503.
#[derive(Debug)]
pub struct LogMailer {
    development: bool,
}

impl LogMailer {
    pub fn new(env: Env) -> Self {
        Self {
            development: env == Env::Development,
        }
    }
}

impl Mailer for LogMailer {
    fn send<'a>(&'a self, mail: &'a Mail) -> Sending<'a> {
        let development = self.development;
        let to = mail.to.clone();
        let text = mail.text.clone();

        Box::pin(async move {
            if !development {
                return Err(MailError(
                    "the log mailer sends in development only".to_owned(),
                ));
            }
            tracing::info!(to = %to, "sign-in mail, written here for development:\n{text}");
            Ok(())
        })
    }
}

/// Resend's API, which the binary sends to. A test passes a mock's address.
pub const RESEND_API: &str = "https://api.resend.com";

/// How long one send may take, from connecting to the answer. The request
/// that asked for the mail waits for it.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Sends through Resend's HTTPS API. The key is a `SecretString`: its `Debug`
/// output is redacted, and its bytes are wiped when it is dropped.
#[derive(Debug)]
pub struct ResendMailer {
    http: reqwest::Client,
    endpoint: String,
    from: String,
    key: SecretString,
}

impl ResendMailer {
    /// A mailer that sends from `from`, as `key`, to the API at `endpoint`.
    pub fn new(key: SecretString, from: String, endpoint: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .tls_backend_rustls()
            // Resend answers, and its answer is final: a redirect is one more
            // answer that is not 2xx.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(SEND_TIMEOUT)
            .build()
            .expect("the client is configured here, and a client so configured builds");
        Self {
            http,
            endpoint: endpoint.into(),
            from,
            key,
        }
    }
}

/// A send's body, as Resend's API takes it.
#[derive(Serialize)]
struct Outgoing<'a> {
    from: &'a str,
    to: &'a str,
    subject: &'a str,
    text: &'a str,
    html: &'a str,
}

/// Resend's answer to a mail it took: the mail's id.
#[derive(Deserialize)]
struct Taken {
    id: String,
}

impl Mailer for ResendMailer {
    fn send<'a>(&'a self, mail: &'a Mail) -> Sending<'a> {
        Box::pin(async move {
            let body = Outgoing {
                from: &self.from,
                to: &mail.to,
                subject: &mail.subject,
                text: &mail.text,
                html: &mail.html,
            };
            let sent = self
                .http
                .post(format!("{}/emails", self.endpoint))
                .bearer_auth(self.key.expose_secret())
                .json(&body)
                .send()
                .await;

            let answer = match sent {
                Ok(answer) => answer,
                Err(cause) => {
                    return Err(MailError(format!("the mail did not reach resend: {cause}")));
                }
            };
            let status = answer.status();
            if !status.is_success() {
                // The answer's own body stays out of it: an answer can say anything.
                return Err(MailError(format!("resend answered {status}")));
            }

            // A 2xx is a mail Resend took, whatever else its answer says.
            let id = answer.json::<Taken>().await.ok().map(|taken| taken.id);
            tracing::info!(
                to = %mail.to,
                id = id.as_deref().unwrap_or("none"),
                "a sign-in mail was sent"
            );
            Ok(())
        })
    }
}
