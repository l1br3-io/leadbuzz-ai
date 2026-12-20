use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRequirement {
    Required,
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
        name: "LEADBUZZ_BIND_ADDR",
        requirement: KeyRequirement::Optional("127.0.0.1:8080"),
        meaning: "Where the API and PWA listen",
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

#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: SocketAddr,
    pub env: Env,
    pub log_format: LogFormat,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &"[REDACTED]")
            .field("bind_addr", &self.bind_addr)
            .field("env", &self.env)
            .field("log_format", &self.log_format)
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
            KeyRequirement::Required => None,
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

        Ok(Self {
            database_url,
            bind_addr,
            env,
            log_format,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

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

    #[test]
    fn optional_keys_use_documented_defaults() {
        let cfg = Config::from_lookup(lookup_from(&[(
            "LEADBUZZ_DATABASE_URL",
            "postgres:///leadbuzz_dev",
        )]))
        .expect("defaults should load");

        assert_eq!(cfg.database_url, "postgres:///leadbuzz_dev");
        assert_eq!(
            cfg.bind_addr,
            "127.0.0.1:8080".parse::<SocketAddr>().expect("valid addr")
        );
        assert_eq!(cfg.env, Env::Development);
        assert_eq!(cfg.log_format, LogFormat::Pretty);
    }

    #[test]
    fn invalid_bind_addr_names_key_and_bad_value() {
        let err = Config::from_lookup(lookup_from(&[
            ("LEADBUZZ_DATABASE_URL", "postgres:///leadbuzz_dev"),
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
            ("LEADBUZZ_LOG_FORMAT", "xml"),
        ]))
        .expect_err("bad log format must fail");
        let msg = err.to_string();
        assert!(msg.contains("LEADBUZZ_LOG_FORMAT"), "missing key in: {msg}");
        assert!(msg.contains("xml"), "missing value in: {msg}");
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
        let cfg = Config::from_lookup(lookup_from(&[(
            "LEADBUZZ_DATABASE_URL",
            "postgres://user:topsecret@localhost/leadbuzz",
        )]))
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
                    minimal.insert(key.name.to_owned(), "postgres:///leadbuzz_dev".to_owned());
                }
                KeyRequirement::Optional(default) => {
                    // Verify optional keys succeed without being set.
                    let cfg = Config::from_lookup(|k| minimal.get(k).cloned())
                        .expect("minimal required config should succeed with defaults");
                    match key.name {
                        "LEADBUZZ_BIND_ADDR" => assert_eq!(cfg.bind_addr.to_string(), default),
                        "LEADBUZZ_ENV" => assert_eq!(cfg.env.as_str(), default),
                        "LEADBUZZ_LOG_FORMAT" => assert_eq!(cfg.log_format.as_str(), default),
                        other => panic!("untested optional key in contract test: {other}"),
                    }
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
