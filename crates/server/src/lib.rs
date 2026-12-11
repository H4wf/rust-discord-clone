//! Discord clone server library.
//!
//! Exposes the configuration, error type, database repository, authentication
//! primitives, permission resolution and the HTTP router.

pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod permissions;
pub mod routes;
pub mod state;
pub mod validation;
pub mod ws;

pub use config::Config;
pub use error::{AppError, AppResult};

use axum::Router;
use sqlx::SqlitePool;

/// Build the HTTP router with the given pool and configuration.
pub fn build_app(pool: SqlitePool, config: Config) -> Router {
    routes::router(pool, config)
}
