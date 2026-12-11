//! Direct-message REST endpoints.
//!
//! * `GET  /api/dms/conversations`  DM directory: conversations with the caller
//!   and, when `?query=` is supplied, matching users to start a new conversation
//! * `GET  /api/dms/{peer_id}`      history with one user, oldest first
//! * `POST /api/dms/{peer_id}`      send a direct message
//!
//! DMs are pairwise: the caller needs no guild membership, only an existing
//! account. The peer must exist and must not be the caller.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use discord_shared::models::{DirectMessage, DmDirectory};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Routes for direct messages.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/dms/conversations", get(list_conversations))
        .route("/api/dms/{peer_id}", get(get_history).post(send_message))
}

/// Query parameters for `GET /api/dms/conversations`.
#[derive(Debug, Deserialize)]
pub struct DirectoryQuery {
    /// When non-empty, also return users matching username/display name.
    #[serde(default)]
    pub query: Option<String>,
    /// Maximum number of conversations to return (1-100, default 50).
    #[serde(default)]
    pub limit: Option<u64>,
}

/// Query parameters for `GET /api/dms/{peer_id}`.
#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    /// Number of messages to return (1-100, default 50).
    #[serde(default)]
    pub limit: Option<u64>,
    /// Cursor: a message id or an RFC 3339 timestamp; results are older.
    #[serde(default)]
    pub before: Option<String>,
}

/// Body of `POST /api/dms/{peer_id}`.
#[derive(Debug, Deserialize)]
pub struct CreateDirectMessageRequest {
    pub content: String,
}

/// List the caller's DM conversations and, when asked, users to message.
async fn list_conversations(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Query(query): Query<DirectoryQuery>,
) -> AppResult<Json<DmDirectory>> {
    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let conversations = db::list_dm_conversations(&state.pool, user.id, limit).await?;

    let search = query
        .query
        .as_deref()
        .map(str::trim)
        .filter(|term| !term.is_empty());

    let users = match search {
        Some(term) => db::search_users(&state.pool, user.id, term, 20).await?,
        None => Vec::new(),
    };

    Ok(Json(DmDirectory {
        conversations,
        users,
    }))
}

/// Fetch the caller's history with one peer.
async fn get_history(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(peer_id): Path<Uuid>,
    Query(query): Query<HistoryQuery>,
) -> AppResult<Json<Vec<DirectMessage>>> {
    if db::get_user_by_id(&state.pool, peer_id).await?.is_none() {
        return Err(AppError::NotFound);
    }

    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let messages = db::list_direct_messages_between(
        &state.pool,
        user.id,
        peer_id,
        limit,
        query.before.as_deref(),
    )
    .await?;

    Ok(Json(messages))
}

/// Send a direct message to a peer and persist it.
async fn send_message(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(peer_id): Path<Uuid>,
    Json(payload): Json<CreateDirectMessageRequest>,
) -> Result<(StatusCode, Json<DirectMessage>), AppError> {
    if peer_id == user.id {
        return Err(AppError::BadRequest(
            "you cannot send a direct message to yourself".to_string(),
        ));
    }

    if db::get_user_by_id(&state.pool, peer_id).await?.is_none() {
        return Err(AppError::NotFound);
    }

    let content = payload.content;
    if content.trim().is_empty() {
        return Err(AppError::BadRequest(
            "message content must not be empty".to_string(),
        ));
    }
    if content.chars().count() > state.config.max_message_length {
        return Err(AppError::BadRequest(format!(
            "message must be at most {} characters",
            state.config.max_message_length
        )));
    }

    let message = DirectMessage {
        id: Uuid::new_v4(),
        sender_id: user.id,
        recipient_id: peer_id,
        content,
        created_at: Utc::now(),
    };

    db::insert_direct_message(&state.pool, &message).await?;

    Ok((StatusCode::CREATED, Json(message)))
}
