//! HTTP route composition.

use axum::extract::State;
use axum::routing::get;
use axum::Router;
use sqlx::SqlitePool;

use crate::config::Config;
use crate::error::AppError;
use crate::state::AppState;
use crate::ws;

pub mod auth;
pub mod dms;
pub mod guilds;
pub mod messages;

/// Build the full application router, including the health endpoints.
pub fn router(pool: SqlitePool, config: Config) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .merge(auth::router())
        .merge(guilds::router())
        .merge(messages::router())
        .merge(dms::router())
        .merge(ws::handler::router())
        .with_state(AppState::new(pool, config))
}

async fn health() -> &'static str {
    "ok"
}

async fn ready(State(state): State<AppState>) -> Result<&'static str, AppError> {
    sqlx::query("SELECT 1").execute(&state.pool).await?;
    Ok("ready")
}
