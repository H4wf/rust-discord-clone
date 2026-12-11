//! Runtime configuration loaded from environment variables and an optional `.env`.

use std::net::SocketAddr;

use crate::error::{AppError, AppResult};

/// Configuration for the server process.
#[derive(Debug, Clone)]
pub struct Config {
    /// SQLite URL, e.g. `sqlite://data/discord.db`.
    pub database_url: String,
    /// Address the HTTP server binds to.
    pub bind_addr: SocketAddr,
    /// Maximum accepted message length in characters.
    pub max_message_length: usize,
    /// Maximum number of messages returned by a history request.
    pub history_limit: u64,
    /// Secret used to sign and verify JWTs. Set `JWT_SECRET` in any shared
    /// or production environment; the development fallback is not secret.
    pub jwt_secret: String,
    /// Lifetime of a JWT in seconds.
    pub jwt_ttl_secs: u64,
}

impl Config {
    /// Load configuration, reading `.env` when present and falling back to
    /// sensible defaults so the server still starts in a bare checkout.
    pub fn from_env() -> AppResult<Self> {
        let _ = dotenvy::dotenv();

        let database_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "sqlite://data/discord.db".to_string());

        let bind_addr = match std::env::var("BIND_ADDR") {
            Ok(raw) => raw.parse::<SocketAddr>().map_err(|_| {
                AppError::Config(format!("BIND_ADDR must be an IP:port, got {raw:?}"))
            })?,
            Err(_) => "127.0.0.1:8080"
                .parse::<SocketAddr>()
                .map_err(|_| AppError::Config("default BIND_ADDR is invalid".to_string()))?,
        };

        let max_message_length = env_usize("MAX_MESSAGE_LENGTH", 2_000)?;
        let history_limit = env_u64("HISTORY_LIMIT", 50)?;
        let jwt_ttl_secs = env_u64("JWT_TTL_SECONDS", 24 * 60 * 60)?;

        if max_message_length == 0 {
            return Err(AppError::Config(
                "MAX_MESSAGE_LENGTH must be greater than zero".to_string(),
            ));
        }
        if history_limit == 0 {
            return Err(AppError::Config(
                "HISTORY_LIMIT must be greater than zero".to_string(),
            ));
        }
        if jwt_ttl_secs == 0 {
            return Err(AppError::Config(
                "JWT_TTL_SECONDS must be greater than zero".to_string(),
            ));
        }

        let jwt_secret = std::env::var("JWT_SECRET").unwrap_or_else(|_| {
            eprintln!("warning: JWT_SECRET is not set, using an insecure development secret");
            DEV_JWT_SECRET.to_string()
        });

        Ok(Self {
            database_url,
            bind_addr,
            max_message_length,
            history_limit,
            jwt_secret,
            jwt_ttl_secs,
        })
    }
}

/// Secret used when `JWT_SECRET` is absent. Override it in any shared
/// environment; tokens signed with this value are trivial to forge.
const DEV_JWT_SECRET: &str = "dev-only-do-not-use-in-production";

fn env_usize(key: &str, default: usize) -> AppResult<usize> {
    match std::env::var(key) {
        Ok(raw) => raw.parse::<usize>().map_err(|_| {
            AppError::Config(format!("{key} must be a non-negative integer, got {raw:?}"))
        }),
        Err(_) => Ok(default),
    }
}

fn env_u64(key: &str, default: u64) -> AppResult<u64> {
    match std::env::var(key) {
        Ok(raw) => raw.parse::<u64>().map_err(|_| {
            AppError::Config(format!("{key} must be a non-negative integer, got {raw:?}"))
        }),
        Err(_) => Ok(default),
    }
}
