//! The mail a sign-in link travels in, and who sends it.

use std::future::Future;
use std::pin::Pin;

use crate::config::Env;

/// A mail to one address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub text: String,
}

/// Why a mail was not sent. The cause is for the log: whoever asked for the
/// mail gets the same 503, whatever it was.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MailError(pub String);

/// What one `Mailer::send` returns.
type Sending<'a> = Pin<Box<dyn Future<Output = Result<(), MailError>> + Send + 'a>>;

/// Sends a mail. The binary picks its mailer by environment, and a test passes
/// a fake.
pub trait Mailer: Send + Sync {
    fn send<'a>(&'a self, mail: &'a Mail) -> Sending<'a>;
}

/// Writes the mail to the log, so a developer reads the link from the
/// terminal. That is safe in development only: anywhere else it sends
/// nothing, and the request it was part of answers 503.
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
