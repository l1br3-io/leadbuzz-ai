use std::fmt;
use std::net::{Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRequirement {
    Required,
    /// Required when `LEADBUZZ_ENV` is `production`. Without it in
    /// development, the feature it configures is off or a stand-in is used.
    RequiredInProduction,
    Optional(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigKey {
    pub name: &'static str,
    pub requirement: KeyRequirement,
    pub meaning: &'static str,
}

pub const KEYS: &[ConfigKey] = &[
    ConfigKey {
        name: "LEADBUZZ_DATABASE_URL",
        requirement: KeyRequirement::Required,
        meaning: "Postgres connection string",
    },
    ConfigKey {
        name: "LEADBUZZ_PUBLIC_ORIGIN",
        requirement: KeyRequirement::Required,
        meaning: "The origin the app is served from, as scheme://host[:port]",
    },
    ConfigKey {
        name: "LEADBUZZ_RESEND_API_KEY",
        requirement: KeyRequirement::RequiredInProduction,
        meaning: "Resend API key",
    },
    ConfigKey {
        name: "LEADBUZZ_EMAIL_FROM",
        requirement: KeyRequirement::RequiredInProduction,
        meaning: "The address sign-in mail is sent from",
    },
    ConfigKey {
        name: "LEADBUZZ_GOOGLE_CLIENT_ID",
        requirement: KeyRequirement::RequiredInProduction,
        meaning: "Google OAuth client ID, which turns Google sign-in on",
    },
    ConfigKey {
        name: "LEADBUZZ_BIND_ADDR",
        requirement: KeyRequirement::Optional("127.0.0.1:8080"),
        meaning: "Where the API and PWA listen",
    },
    ConfigKey {
        name: "LEADBUZZ_SESSION_TTL_HOURS",
        requirement: KeyRequirement::Optional("720"),
        meaning: "Session lifetime",
    },
    ConfigKey {
        name: "LEADBUZZ_MAGIC_LINK_TTL_MINUTES",
        requirement: KeyRequirement::Optional("10"),
        meaning: "Sign-in link lifetime, never above 10 minutes",
    },
    ConfigKey {
        name: "LEADBUZZ_ENV",
        requirement: KeyRequirement::Optional("development"),
        meaning: "Runtime environment (`development` or `production`)",
    },
    ConfigKey {
        name: "LEADBUZZ_LOG_FORMAT",
        requirement: KeyRequirement::Optional("pretty"),
        meaning: "Log output format (`pretty` or `json`)",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Env {
    Development,
    Production,
}

impl Env {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Production => "production",
        }
    }
}

impl FromStr for Env {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "development" => Ok(Self::Development),
            "production" => Ok(Self::Production),
            other => Err(format!(
                "expected 'development' or 'production', got '{other}'"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,
    Json,
}

impl LogFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pretty => "pretty",
            Self::Json => "json",
        }
    }
}

impl FromStr for LogFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pretty" => Ok(Self::Pretty),
            "json" => Ok(Self::Json),
            other => Err(format!("expected 'pretty' or 'json', got '{other}'")),
        }
    }
}

/// The origin the app is served from, as a browser writes it: `scheme://host[:port]`.
///
/// Links are built on it, and the `Origin` header of a state-changing API
/// request must equal it as an exact string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicOrigin(String);

impl PublicOrigin {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PublicOrigin {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        validate_public_origin(s).map(Self)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub database_url: String,
    pub public_origin: PublicOrigin,
    /// Resend's API key, in production and wherever else it is set.
    pub resend_api_key: Option<String>,
    /// The address sign-in mail is sent from, as `name <address>`.
    pub email_from: Option<String>,
    /// The OAuth client ID Google issued this app, which turns Google sign-in
    /// on. It is public by design: the browser sends it with every sign-in.
    pub google_client_id: Option<String>,
    pub bind_addr: SocketAddr,
    pub env: Env,
    pub log_format: LogFormat,
    /// How long a session lasts, and how long its cookie is kept.
    pub session_ttl: Duration,
    /// How long a sign-in link lasts.
    pub magic_link_ttl: Duration,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"[REDACTED]")
            .field("public_origin", &self.public_origin)
            .field(
                "resend_api_key",
                &self.resend_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("email_from", &self.email_from)
            .field("google_client_id", &self.google_client_id)
            .field("bind_addr", &self.bind_addr)
            .field("env", &self.env)
            .field("log_format", &self.log_format)
            .field("session_ttl", &self.session_ttl)
            .field("magic_link_ttl", &self.magic_link_ttl)
            .finish()
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    #[error("missing required environment variable {key}")]
    MissingVar { key: &'static str },

    #[error("invalid value for {key} ({value}): {reason}")]
    InvalidVar {
        key: &'static str,
        value: String,
        reason: String,
    },

    #[error("invalid value for {key}: {reason}")]
    InvalidSecretVar { key: &'static str, reason: String },
}

fn default_for(key: &'static str) -> &'static str {
    KEYS.iter()
        .find(|k| k.name == key)
        .and_then(|k| match k.requirement {
            KeyRequirement::Optional(default) => Some(default),
            KeyRequirement::Required | KeyRequirement::RequiredInProduction => None,
        })
        .expect("optional key must declare a default in KEYS")
}

fn validate_database_url(raw: &str) -> Result<String, ConfigError> {
    const KEY: &str = "LEADBUZZ_DATABASE_URL";
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::MissingVar { key: KEY });
    }
    let rest = trimmed
        .strip_prefix("postgres://")
        .or_else(|| trimmed.strip_prefix("postgresql://"));
    let Some(rest) = rest else {
        return Err(ConfigError::InvalidSecretVar {
            key: KEY,
            reason: "must start with postgres:// or postgresql://".to_owned(),
        });
    };
    let path = rest.split_once('/').map(|(_, p)| p).unwrap_or("");
    let db_part = path.split_once('?').map_or(path, |(p, _)| p);
    if db_part.is_empty() {
        return Err(ConfigError::InvalidSecretVar {
            key: KEY,
            reason: "must include a database name in the URL path".to_owned(),
        });
    }
    Ok(trimmed.to_owned())
}

/// Accepts `scheme://host[:port]` and nothing else, and returns it the way a
/// browser sends it: lowercase, and without the scheme's default port.
fn validate_public_origin(raw: &str) -> Result<String, String> {
    const SHAPE: &str = "must be scheme://host[:port], such as https://leadbuzz.example";
    const BARE: &str = "must carry a scheme, a host, and at most a port, with no path, trailing slash, query, fragment, or credentials";

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("must not be empty".to_owned());
    }
    let Some((scheme, authority)) = trimmed.split_once("://") else {
        return Err(SHAPE.to_owned());
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("the scheme must be http or https, not '{scheme}'"));
    }
    if authority.is_empty()
        || authority.contains(['/', '?', '#', '@', '\\', '%'])
        || authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BARE.to_owned());
    }
    let (host, port) = split_authority(authority)?;
    let port = match port {
        Some(port) if port != default_port(&scheme) => Some(port),
        _ => None,
    };
    Ok(match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

/// Splits `host[:port]` into its lowercased host and its port.
fn split_authority(authority: &str) -> Result<(String, Option<u16>), String> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (addr, rest) = bracketed
            .split_once(']')
            .ok_or("an IPv6 address must be closed with ']'")?;
        let addr = addr
            .parse::<Ipv6Addr>()
            .map_err(|_| format!("'{addr}' is not an IPv6 address"))?;
        let port = match rest.strip_prefix(':') {
            Some(port) => Some(parse_port(port)?),
            None if rest.is_empty() => None,
            None => return Err(format!("unexpected text after ']': '{rest}'")),
        };
        return Ok((format!("[{addr}]"), port));
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(parse_port(port)?)),
        None => (authority, None),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
    {
        return Err(format!(
            "'{host}' is not a host name (write an international name in punycode)"
        ));
    }
    Ok((host.to_ascii_lowercase(), port))
}

/// Accepts a whole number of hours, at least one.
fn parse_session_ttl(raw: &str) -> Result<Duration, String> {
    let hours = raw
        .trim()
        .parse::<u32>()
        .map_err(|_| "must be a whole number of hours".to_owned())?;
    if hours == 0 {
        return Err("a session must last at least an hour".to_owned());
    }
    Ok(Duration::from_hours(u64::from(hours)))
}

/// The longest a sign-in link may last, in minutes.
const MAX_MAGIC_LINK_MINUTES: u32 = 10;

/// Accepts a whole number of minutes, from one to ten.
fn parse_magic_link_ttl(raw: &str) -> Result<Duration, String> {
    let minutes = raw
        .trim()
        .parse::<u32>()
        .map_err(|_| "must be a whole number of minutes".to_owned())?;
    if minutes == 0 {
        return Err("a link must last at least a minute".to_owned());
    }
    if minutes > MAX_MAGIC_LINK_MINUTES {
        return Err(format!(
            "a link may not last more than {MAX_MAGIC_LINK_MINUTES} minutes"
        ));
    }
    Ok(Duration::from_mins(u64::from(minutes)))
}

/// Reads a key production cannot start without, and development can. A blank
/// value counts as none.
fn production_required(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &'static str,
    env: Env,
) -> Result<Option<String>, ConfigError> {
    let value = lookup(key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    match (value, env) {
        (None, Env::Production) => Err(ConfigError::MissingVar { key }),
        (value, _) => Ok(value),
    }
}

fn parse_port(port: &str) -> Result<u16, String> {
    let port = port
        .parse::<u16>()
        .map_err(|_| format!("'{port}' is not a port"))?;
    if port == 0 {
        return Err("the port must not be 0".to_owned());
    }
    Ok(port)
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let _ = dotenvy::dotenv();
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup<F>(lookup: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let database_url = match lookup("LEADBUZZ_DATABASE_URL") {
            Some(val) => validate_database_url(&val)?,
            None => {
                return Err(ConfigError::MissingVar {
                    key: "LEADBUZZ_DATABASE_URL",
                });
            }
        };

        let origin_raw = lookup("LEADBUZZ_PUBLIC_ORIGIN").ok_or(ConfigError::MissingVar {
            key: "LEADBUZZ_PUBLIC_ORIGIN",
        })?;
        let public_origin =
            origin_raw
                .parse::<PublicOrigin>()
                .map_err(|reason| ConfigError::InvalidVar {
                    key: "LEADBUZZ_PUBLIC_ORIGIN",
                    value: origin_raw,
                    reason,
                })?;

        let bind_raw = lookup("LEADBUZZ_BIND_ADDR")
            .unwrap_or_else(|| default_for("LEADBUZZ_BIND_ADDR").to_owned());
        let bind_addr = bind_raw
            .parse::<SocketAddr>()
            .map_err(|err| ConfigError::InvalidVar {
                key: "LEADBUZZ_BIND_ADDR",
                value: bind_raw,
                reason: err.to_string(),
            })?;

        let env_raw =
            lookup("LEADBUZZ_ENV").unwrap_or_else(|| default_for("LEADBUZZ_ENV").to_owned());
        let env = env_raw
            .parse::<Env>()
            .map_err(|reason| ConfigError::InvalidVar {
                key: "LEADBUZZ_ENV",
                value: env_raw,
                reason,
            })?;

        let log_raw = lookup("LEADBUZZ_LOG_FORMAT")
            .unwrap_or_else(|| default_for("LEADBUZZ_LOG_FORMAT").to_owned());
        let log_format =
            log_raw
                .parse::<LogFormat>()
                .map_err(|reason| ConfigError::InvalidVar {
                    key: "LEADBUZZ_LOG_FORMAT",
                    value: log_raw,
                    reason,
                })?;

        let ttl_raw = lookup("LEADBUZZ_SESSION_TTL_HOURS")
            .unwrap_or_else(|| default_for("LEADBUZZ_SESSION_TTL_HOURS").to_owned());
        let session_ttl =
            parse_session_ttl(&ttl_raw).map_err(|reason| ConfigError::InvalidVar {
                key: "LEADBUZZ_SESSION_TTL_HOURS",
                value: ttl_raw,
                reason,
            })?;

        let magic_ttl_raw = lookup("LEADBUZZ_MAGIC_LINK_TTL_MINUTES")
            .unwrap_or_else(|| default_for("LEADBUZZ_MAGIC_LINK_TTL_MINUTES").to_owned());
        let magic_link_ttl =
            parse_magic_link_ttl(&magic_ttl_raw).map_err(|reason| ConfigError::InvalidVar {
                key: "LEADBUZZ_MAGIC_LINK_TTL_MINUTES",
                value: magic_ttl_raw,
                reason,
            })?;

        // The mail keys and the Google client ID are production's to insist on.
        let resend_api_key = production_required(&lookup, "LEADBUZZ_RESEND_API_KEY", env)?;
        let email_from = production_required(&lookup, "LEADBUZZ_EMAIL_FROM", env)?;
        let google_client_id = production_required(&lookup, "LEADBUZZ_GOOGLE_CLIENT_ID", env)?;

        Ok(Self {
            database_url,
            public_origin,
            resend_api_key,
            email_from,
            google_client_id,
            bind_addr,
            env,
            log_format,
            session_ttl,
            magic_link_ttl,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    fn lookup_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key| map.get(key).cloned()
    }

    fn documented_keys(markdown: &str) -> Vec<&str> {
        let mut found = Vec::new();
        for line in markdown.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with('|') {
                continue;
            }
            let cells: Vec<&str> = trimmed.split('|').collect();
            if cells.len() < 3 {
                continue;
            }
            let first = cells[1].trim().trim_matches('`');
            if first.starts_with("LEADBUZZ_") {
                found.push(first);
            }
        }
        found
    }

    #[test]
    fn missing_database_url_names_the_key() {
        let err = Config::from_lookup(|_| None).expect_err("missing db url must fail");
        assert_eq!(
            err,
            ConfigError::MissingVar {
                key: "LEADBUZZ_DATABASE_URL"
            }
        );
        let msg = err.to_string();
        assert!(
            msg.contains("LEADBUZZ_DATABASE_URL"),
            "unexpected error: {msg}"
        );
    }

    /// Every required key with a value good enough to load.
    const REQUIRED: &[(&str, &str)] = &[
        ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
        ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
    ];

    /// Loads the required keys, with `LEADBUZZ_PUBLIC_ORIGIN` set to `origin`.
    fn load_with(origin: &str) -> Result<Config, ConfigError> {
        Config::from_lookup(|key| match key {
            "LEADBUZZ_PUBLIC_ORIGIN" => Some(origin.to_owned()),
            _ => REQUIRED
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned()),
        })
    }

    #[test]
    fn missing_public_origin_names_the_key() {
        let err = Config::from_lookup(lookup_from(&[(
            "LEADBUZZ_DATABASE_URL",
            "postgres:///leadbuzz_dev",
        )]))
        .expect_err("a missing public origin must fail");

        assert_eq!(
            err,
            ConfigError::MissingVar {
                key: "LEADBUZZ_PUBLIC_ORIGIN"
            }
        );
        assert!(
            err.to_string().contains("LEADBUZZ_PUBLIC_ORIGIN"),
            "the key is not named: {err}"
        );
    }

    #[test]
    fn public_origin_with_a_path_or_a_trailing_slash_is_refused() {
        for value in ["https://leadbuzz.example/app", "https://leadbuzz.example/"] {
            let err = load_with(value).expect_err("an origin with a path must fail");

            let msg = err.to_string();
            assert!(msg.contains("LEADBUZZ_PUBLIC_ORIGIN"), "{msg}");
            assert!(msg.contains(value), "the bad value is not named: {msg}");
        }
    }

    #[test]
    fn public_origin_is_refused_unless_it_is_a_bare_http_origin() {
        let refused = [
            "",
            "leadbuzz.example",
            "ftp://leadbuzz.example",
            "https://",
            "https://user:pass@leadbuzz.example",
            "https://leadbuzz.example?next=/leads",
            "https://leadbuzz.example#top",
            "https://leadbuzz.example:not-a-port",
            "https://leadbuzz.example:0",
            "https://leadbuzz.example:99999",
            "https://bücher.example",
            "http://::1",
        ];

        for value in refused {
            let err = load_with(value).expect_err("must be refused");
            let msg = err.to_string();
            assert!(msg.contains("LEADBUZZ_PUBLIC_ORIGIN"), "{value}: {msg}");
        }
    }

    #[test]
    fn public_origin_is_kept_the_way_a_browser_sends_it() {
        let origin = |value: &str| {
            load_with(value)
                .expect("valid origin")
                .public_origin
                .as_str()
                .to_owned()
        };

        assert_eq!(
            origin("https://leadbuzz.example"),
            "https://leadbuzz.example"
        );
        assert_eq!(
            origin("https://leadbuzz.example:443"),
            "https://leadbuzz.example"
        );
        assert_eq!(origin("http://127.0.0.1:5173"), "http://127.0.0.1:5173");
        assert_eq!(origin("http://localhost"), "http://localhost");
        assert_eq!(origin("http://[::1]:5173"), "http://[::1]:5173");
        assert_eq!(
            origin("HTTPS://Leadbuzz.Example"),
            "https://leadbuzz.example"
        );
        assert_eq!(
            origin("  https://leadbuzz.example  "),
            "https://leadbuzz.example"
        );
    }

    #[test]
    fn optional_keys_use_documented_defaults() {
        let cfg = Config::from_lookup(lookup_from(REQUIRED)).expect("defaults should load");

        assert_eq!(cfg.database_url, "postgres:///leadbuzz_dev");
        assert_eq!(
            cfg.bind_addr,
            "127.0.0.1:8080".parse::<SocketAddr>().expect("valid addr")
        );
        assert_eq!(cfg.env, Env::Development);
        assert_eq!(cfg.log_format, LogFormat::Pretty);
        assert_eq!(cfg.session_ttl, Duration::from_hours(720));
        assert_eq!(cfg.magic_link_ttl, Duration::from_mins(10));
        assert_eq!(cfg.resend_api_key, None);
        assert_eq!(cfg.email_from, None);
        assert_eq!(cfg.google_client_id, None);
    }

    #[test]
    fn invalid_bind_addr_names_key_and_bad_value() {
        let err = Config::from_lookup(lookup_from(&[
            ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
            ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
            ("LEADBUZZ_BIND_ADDR", "not-a-socket"),
        ]))
        .expect_err("bad bind addr must fail");
        let msg = err.to_string();
        assert!(msg.contains("LEADBUZZ_BIND_ADDR"), "missing key in: {msg}");
        assert!(msg.contains("not-a-socket"), "missing value in: {msg}");
    }

    #[test]
    fn invalid_env_names_key_and_bad_value() {
        let err = Config::from_lookup(lookup_from(&[
            ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
            ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
            ("LEADBUZZ_ENV", "staging"),
        ]))
        .expect_err("bad env must fail");
        let msg = err.to_string();
        assert!(msg.contains("LEADBUZZ_ENV"), "missing key in: {msg}");
        assert!(msg.contains("staging"), "missing value in: {msg}");
    }

    #[test]
    fn invalid_log_format_names_key_and_bad_value() {
        let err = Config::from_lookup(lookup_from(&[
            ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
            ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
            ("LEADBUZZ_LOG_FORMAT", "xml"),
        ]))
        .expect_err("bad log format must fail");
        let msg = err.to_string();
        assert!(msg.contains("LEADBUZZ_LOG_FORMAT"), "missing key in: {msg}");
        assert!(msg.contains("xml"), "missing value in: {msg}");
    }

    #[test]
    fn session_ttl_is_read_in_whole_hours() {
        let cfg = Config::from_lookup(lookup_from(&[
            ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
            ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
            ("LEADBUZZ_SESSION_TTL_HOURS", " 48 "),
        ]))
        .expect("a whole number of hours loads");

        assert_eq!(cfg.session_ttl, Duration::from_hours(48));
    }

    #[test]
    fn an_invalid_session_ttl_names_key_and_bad_value() {
        for value in ["day", "0", "-1", "1.5", ""] {
            let err = load_session_ttl(value).expect_err("must be refused");
            let msg = err.to_string();
            assert!(
                msg.contains("LEADBUZZ_SESSION_TTL_HOURS"),
                "{value:?}: {msg}"
            );
            assert!(
                msg.contains(&format!("({value})")),
                "the bad value is not named: {msg}"
            );
        }
    }

    fn load_session_ttl(value: &str) -> Result<Config, ConfigError> {
        Config::from_lookup(|key| match key {
            "LEADBUZZ_SESSION_TTL_HOURS" => Some(value.to_owned()),
            _ => REQUIRED
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned()),
        })
    }

    #[test]
    fn magic_link_ttl_is_read_in_whole_minutes() {
        let cfg = Config::from_lookup(lookup_from(&[
            ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
            ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
            ("LEADBUZZ_MAGIC_LINK_TTL_MINUTES", " 7 "),
        ]))
        .expect("a whole number of minutes loads");

        assert_eq!(cfg.magic_link_ttl, Duration::from_mins(7));
    }

    #[test]
    fn a_magic_link_ttl_outside_one_to_ten_minutes_is_refused() {
        for value in ["11", "60", "0", "-1", "1.5", "day", ""] {
            let err = load_magic_link_ttl(value).expect_err("must be refused");
            let msg = err.to_string();
            assert!(
                msg.contains("LEADBUZZ_MAGIC_LINK_TTL_MINUTES"),
                "{value:?}: {msg}"
            );
            assert!(
                msg.contains(&format!("({value})")),
                "the bad value is not named: {msg}"
            );
        }
    }

    fn load_magic_link_ttl(value: &str) -> Result<Config, ConfigError> {
        Config::from_lookup(|key| match key {
            "LEADBUZZ_MAGIC_LINK_TTL_MINUTES" => Some(value.to_owned()),
            _ => REQUIRED
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned()),
        })
    }

    /// A client ID as Google issues one.
    const GOOGLE_CLIENT_ID: &str = "123456789012-abc.apps.googleusercontent.com";

    /// Loads in `env` with every key but `missing`, which reads as `None`.
    fn load_in(env: &str, missing: &'static str) -> Result<Config, ConfigError> {
        Config::from_lookup(|key| match key {
            "LEADBUZZ_ENV" => Some(env.to_owned()),
            key if key == missing => None,
            "LEADBUZZ_RESEND_API_KEY" => Some("re_test_key".to_owned()),
            "LEADBUZZ_EMAIL_FROM" => Some("leadbuzz <noreply@example.com>".to_owned()),
            "LEADBUZZ_GOOGLE_CLIENT_ID" => Some(GOOGLE_CLIENT_ID.to_owned()),
            _ => REQUIRED
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned()),
        })
    }

    #[test]
    fn the_google_client_id_is_production_s_to_insist_on() {
        let err = load_in("production", "LEADBUZZ_GOOGLE_CLIENT_ID")
            .expect_err("production must not start without it");

        assert_eq!(
            err,
            ConfigError::MissingVar {
                key: "LEADBUZZ_GOOGLE_CLIENT_ID",
            }
        );

        // Development starts without it, and Google sign-in is off.
        let off = load_in("development", "LEADBUZZ_GOOGLE_CLIENT_ID")
            .expect("development starts without it");
        assert_eq!(off.google_client_id, None);

        let on = load_in("development", "").expect("development starts with it");
        assert_eq!(on.google_client_id.as_deref(), Some(GOOGLE_CLIENT_ID));
    }

    #[test]
    fn in_production_a_missing_resend_key_or_from_address_fails_and_names_it() {
        for key in ["LEADBUZZ_RESEND_API_KEY", "LEADBUZZ_EMAIL_FROM"] {
            let err = load_in("production", key).expect_err("production must not start without it");

            assert_eq!(err, ConfigError::MissingVar { key });
        }
        load_in("production", "").expect("production starts once both are set");
    }

    #[test]
    fn in_production_a_blank_resend_key_or_from_address_counts_as_missing() {
        for (key, blank) in [
            ("LEADBUZZ_RESEND_API_KEY", "   "),
            ("LEADBUZZ_EMAIL_FROM", ""),
        ] {
            let err = Config::from_lookup(|k| match k {
                "LEADBUZZ_ENV" => Some("production".to_owned()),
                other if other == key => Some(blank.to_owned()),
                "LEADBUZZ_RESEND_API_KEY" => Some("re_test_key".to_owned()),
                "LEADBUZZ_EMAIL_FROM" => Some("leadbuzz <noreply@example.com>".to_owned()),
                _ => REQUIRED
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, value)| (*value).to_owned()),
            })
            .expect_err("a blank value is no value");

            assert_eq!(err, ConfigError::MissingVar { key }, "{blank:?}");
        }
    }

    #[test]
    fn the_mail_keys_are_read_as_given_and_the_key_stays_out_of_debug() {
        let cfg = load_in("development", "").expect("development starts without them");

        assert_eq!(cfg.resend_api_key.as_deref(), Some("re_test_key"));
        assert_eq!(
            cfg.email_from.as_deref(),
            Some("leadbuzz <noreply@example.com>")
        );
        assert!(
            !format!("{cfg:?}").contains("re_test_key"),
            "the key leaked"
        );
    }

    #[test]
    fn invalid_database_url_names_key_without_leaking_credentials() {
        let err = Config::from_lookup(lookup_from(&[(
            "LEADBUZZ_DATABASE_URL",
            "mysql://user:topsecret@localhost/db",
        )]))
        .expect_err("non-postgres url must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("LEADBUZZ_DATABASE_URL"),
            "missing key in: {msg}"
        );
        assert!(!msg.contains("topsecret"), "must not leak secret in: {msg}");
    }

    #[test]
    fn debug_redacts_database_url() {
        let cfg = Config::from_lookup(lookup_from(&[
            (
                "LEADBUZZ_DATABASE_URL",
                "postgres://user:topsecret@localhost/leadbuzz",
            ),
            ("LEADBUZZ_PUBLIC_ORIGIN", "http://127.0.0.1:5173"),
        ]))
        .expect("valid config");
        let debug = format!("{cfg:?}");
        assert!(
            !debug.contains("topsecret"),
            "secret leaked in Debug: {debug}"
        );
    }

    #[test]
    fn loader_matches_every_declared_key_contract() {
        let mut minimal: HashMap<String, String> = HashMap::new();
        for key in KEYS {
            match key.requirement {
                KeyRequirement::Required => {
                    // Verify omitting this required key fails naming it.
                    let omitted = Config::from_lookup(|k| {
                        if k == key.name {
                            None
                        } else {
                            minimal.get(k).cloned()
                        }
                    });
                    assert!(
                        matches!(omitted, Err(ConfigError::MissingVar { key: missing }) if missing == key.name),
                        "omitting required key {} should fail naming it",
                        key.name
                    );
                    let sample = match key.name {
                        "LEADBUZZ_DATABASE_URL" => "postgres:///leadbuzz_dev",
                        "LEADBUZZ_PUBLIC_ORIGIN" => "http://127.0.0.1:5173",
                        other => panic!("untested required key in contract test: {other}"),
                    };
                    minimal.insert(key.name.to_owned(), sample.to_owned());
                }
                KeyRequirement::Optional(default) => {
                    // Verify optional keys succeed without being set.
                    let cfg = Config::from_lookup(|k| minimal.get(k).cloned())
                        .expect("minimal required config should succeed with defaults");
                    match key.name {
                        "LEADBUZZ_BIND_ADDR" => assert_eq!(cfg.bind_addr.to_string(), default),
                        "LEADBUZZ_ENV" => assert_eq!(cfg.env.as_str(), default),
                        "LEADBUZZ_LOG_FORMAT" => assert_eq!(cfg.log_format.as_str(), default),
                        "LEADBUZZ_SESSION_TTL_HOURS" => {
                            assert_eq!(cfg.session_ttl, Duration::from_hours(720));
                            assert_eq!(default, "720");
                        }
                        "LEADBUZZ_MAGIC_LINK_TTL_MINUTES" => {
                            assert_eq!(cfg.magic_link_ttl, Duration::from_mins(10));
                            assert_eq!(default, "10");
                        }
                        other => panic!("untested optional key in contract test: {other}"),
                    }
                }
                KeyRequirement::RequiredInProduction => {
                    // Development starts without it; production does not, and names it.
                    Config::from_lookup(|k| minimal.get(k).cloned())
                        .expect("development starts without a production-only key");
                    let in_production = Config::from_lookup(|k| match k {
                        "LEADBUZZ_ENV" => Some("production".to_owned()),
                        k if k == key.name => None,
                        _ => minimal.get(k).cloned(),
                    });
                    assert!(
                        matches!(in_production, Err(ConfigError::MissingVar { key: missing }) if missing == key.name),
                        "production without {} should fail naming it",
                        key.name
                    );
                    let sample = match key.name {
                        "LEADBUZZ_RESEND_API_KEY" => "re_test_key",
                        "LEADBUZZ_EMAIL_FROM" => "leadbuzz <noreply@example.com>",
                        "LEADBUZZ_GOOGLE_CLIENT_ID" => GOOGLE_CLIENT_ID,
                        other => {
                            panic!("untested production-required key in contract test: {other}")
                        }
                    };
                    minimal.insert(key.name.to_owned(), sample.to_owned());
                }
            }
        }
    }

    #[test]
    fn every_config_key_is_documented() {
        let docs_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/configuration.md");
        let content = std::fs::read_to_string(&docs_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", docs_path.display()));
        let documented = documented_keys(&content);

        let missing: Vec<&str> = KEYS
            .iter()
            .map(|k| k.name)
            .filter(|name| !documented.contains(name))
            .collect();

        assert!(
            missing.is_empty(),
            "undocumented config keys in docs/configuration.md: {missing:?}"
        );

        // Also prove the detector catches a missing row when removed.
        let without_first: String = content
            .lines()
            .filter(|l| !l.contains("LEADBUZZ_DATABASE_URL"))
            .collect::<Vec<_>>()
            .join("\n");
        let missing_after_removal: Vec<&str> = KEYS
            .iter()
            .map(|k| k.name)
            .filter(|name| !documented_keys(&without_first).contains(name))
            .collect();
        assert_eq!(missing_after_removal, vec!["LEADBUZZ_DATABASE_URL"]);
    }
}
