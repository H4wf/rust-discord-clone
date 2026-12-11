/// Request state shared by every handler.
use sqlx::SqlitePool;

use crate::config::Config;
use crate::ws::hub::ConnectionHub;

/// State cloned into every request.
#[derive(Clone)]
pub struct AppState {
    /// Connection pool used by the repository layer.
    pub pool: SqlitePool,
    /// Runtime configuration (JWT secret, limits, ...).
    pub config: Config,
    /// Live WebSocket connections, guild subscriptions and presence.
    pub hub: ConnectionHub,
}

impl AppState {
    /// Build the state with a fresh, empty connection hub.
    pub fn new(pool: SqlitePool, config: Config) -> Self {
        Self::with_hub(pool, config, ConnectionHub::new())
    }

    /// Build the state around an existing hub.
    ///
    /// Use this when several routers must share one gateway, or when a test
    /// injects a pre-populated hub.
    pub fn with_hub(pool: SqlitePool, config: Config, hub: ConnectionHub) -> Self {
        Self { pool, config, hub }
    }
}

/// The subset of [`AppState`] that extractors need. Keeping it behind a trait
/// lets the auth extractor be written once and used with any state type that
/// provides the same pieces.
pub trait ServerState: Send + Sync {
    /// Connection pool used for lookups.
    fn pool(&self) -> &SqlitePool;
    /// Secret used to sign and verify JWTs.
    fn jwt_secret(&self) -> &str;
    /// Maximum accepted message length in characters.
    fn max_message_length(&self) -> usize;
    /// Default page size for history requests.
    fn history_limit(&self) -> u64;
}

impl ServerState for AppState {
    fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    fn jwt_secret(&self) -> &str {
        &self.config.jwt_secret
    }

    fn max_message_length(&self) -> usize {
        self.config.max_message_length
    }

    fn history_limit(&self) -> u64 {
        self.config.history_limit
    }
}
