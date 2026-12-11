//! Message history and message creation.
//!
//! * `GET /api/channels/{channel_id}/messages?limit=&before=`  paginated history
//! * `POST /api/channels/{channel_id}/messages`                 post a message
//!
//! Both require the caller to be a member of the guild that owns the channel.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use discord_shared::models::Message;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::db;
use crate::error::AppError;
use crate::permissions::permissions_for_member;
use crate::state::AppState;

/// Routes for channel messages.
pub fn router() -> Router<AppState> {
    Router::new().route(
        "/api/channels/{channel_id}/messages",
        get(list_messages).post(create_message),
    )
}

/// Body of `POST /api/channels/{channel_id}/messages`.
#[derive(Debug, Deserialize)]
pub struct CreateMessageRequest {
    pub content: String,
    /// Optional reply target; must exist in the same channel.
    #[serde(default)]
    pub reply_to_id: Option<Uuid>,
    /// Optional attachment URLs.
    #[serde(default)]
    pub attachments: Option<Vec<String>>,
}

/// Query parameters for `GET /api/channels/{channel_id}/messages`.
#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    /// Number of messages to return (clamped to 1-100).
    #[serde(default)]
    pub limit: Option<u64>,
    /// Cursor: a message id or an RFC 3339 timestamp; results are older than it.
    #[serde(default)]
    pub before: Option<String>,
}

/// Load a channel and verify that `user_id` may access it.
///
/// Returns [`AppError::NotFound`] when the channel (or its guild) does not
/// exist and [`AppError::Forbidden`] when the caller is not a member.
async fn load_accessible_channel(
    state: &AppState,
    channel_id: Uuid,
    user_id: Uuid,
) -> Result<(), AppError> {
    let channel = db::get_channel(&state.pool, channel_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let guild_id = channel.guild_id.ok_or(AppError::NotFound)?;
    let guild = db::get_guild(&state.pool, guild_id)
        .await?
        .ok_or(AppError::NotFound)?;

    permissions_for_member(&state.pool, &guild, user_id).await?;

    Ok(())
}

async fn list_messages(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(channel_id): Path<Uuid>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<Vec<Message>>, AppError> {
    load_accessible_channel(&state, channel_id, user.id).await?;

    let limit = query
        .limit
        .unwrap_or(state.config.history_limit)
        .clamp(1, 100);

    let messages = match query.before.as_deref() {
        None => db::list_messages(&state.pool, channel_id, limit).await?,
        Some(raw) => match Uuid::parse_str(raw) {
            Ok(id) => {
                let cursor_message = db::get_message(&state.pool, id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                let cursor = db::MessageCursor {
                    created_at: cursor_message.created_at.to_rfc3339(),
                    id: cursor_message.id.to_string(),
                };
                db::list_messages_before_id(&state.pool, channel_id, &cursor, limit).await?
            }
            Err(_) => {
                let timestamp = DateTime::parse_from_rfc3339(raw)
                    .map_err(|_| {
                        AppError::BadRequest(
                            "before must be a message id or an RFC 3339 timestamp".to_string(),
                        )
                    })?
                    .with_timezone(&Utc);

                db::list_messages_before_time(
                    &state.pool,
                    channel_id,
                    &timestamp.to_rfc3339(),
                    limit,
                )
                .await?
            }
        },
    };

    Ok(Json(messages))
}

async fn create_message(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(channel_id): Path<Uuid>,
    Json(payload): Json<CreateMessageRequest>,
) -> Result<(StatusCode, Json<Message>), AppError> {
    load_accessible_channel(&state, channel_id, user.id).await?;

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

    if let Some(reply_to_id) = payload.reply_to_id {
        let reply = db::get_message(&state.pool, reply_to_id)
            .await?
            .ok_or_else(|| AppError::BadRequest("reply_to_id does not exist".to_string()))?;

        if reply.channel_id != channel_id {
            return Err(AppError::BadRequest(
                "reply_to_id is not in this channel".to_string(),
            ));
        }
    }

    let message = Message {
        id: Uuid::new_v4(),
        channel_id,
        author_id: user.id,
        content,
        reply_to_id: payload.reply_to_id,
        attachments: payload.attachments.unwrap_or_default(),
        edited_at: None,
        created_at: Utc::now(),
    };

    db::insert_message(&state.pool, &message).await?;

    Ok((StatusCode::CREATED, Json(message)))
}
