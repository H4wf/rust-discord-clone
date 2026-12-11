//! Guild and channel routes.
//!
//! * `POST   /api/guilds`                     create a guild (owner + #general)
//! * `GET    /api/guilds`                     list my guilds
//! * `POST   /api/guilds/{guild_id}/join`      join a guild
//! * `GET    /api/guilds/{guild_id}/channels`  list channels
//! * `POST   /api/guilds/{guild_id}/channels`  create a channel (MANAGE_CHANNELS)
//! * `GET    /api/guilds/{guild_id}/members`   list the roster with user profiles

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use discord_shared::models::{Channel, ChannelType, Guild, GuildMember, Member};
use discord_shared::permissions::Permissions;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::db;
use crate::error::{is_unique_violation, AppError};
use crate::permissions::permissions_for_member;
use crate::state::AppState;
use crate::validation::{validate_channel_name, validate_guild_name};

/// Routes for guilds and their channels.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/guilds", get(list_guilds).post(create_guild))
        .route("/api/guilds/{guild_id}/join", post(join_guild))
        .route(
            "/api/guilds/{guild_id}/channels",
            get(list_channels).post(create_channel),
        )
        .route("/api/guilds/{guild_id}/members", get(list_members))
}

/// Body of `POST /api/guilds`.
#[derive(Debug, Deserialize)]
pub struct CreateGuildRequest {
    pub name: String,
    #[serde(default)]
    pub icon_url: Option<String>,
}

/// Body of `POST /api/guilds/{guild_id}/channels`.
#[derive(Debug, Deserialize)]
pub struct CreateChannelRequest {
    pub name: String,
    #[serde(default)]
    pub kind: Option<ChannelType>,
    #[serde(default)]
    pub topic: Option<String>,
}

async fn create_guild(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Json(payload): Json<CreateGuildRequest>,
) -> Result<(StatusCode, Json<Guild>), AppError> {
    let name = validate_guild_name(&payload.name)?;
    let now = Utc::now();

    let guild = Guild {
        id: Uuid::new_v4(),
        name,
        icon_url: payload.icon_url,
        owner_id: user.id,
        member_count: 1,
        created_at: now,
        updated_at: now,
    };

    let owner = Member {
        guild_id: guild.id,
        user_id: user.id,
        nick: None,
        roles: Vec::new(),
        joined_at: now,
    };

    let general = Channel {
        id: Uuid::new_v4(),
        guild_id: Some(guild.id),
        name: "general".to_string(),
        kind: ChannelType::Text,
        topic: None,
        position: 0,
        created_at: now,
    };

    db::create_guild_with_default_channel(&state.pool, &guild, &owner, &general).await?;

    Ok((StatusCode::CREATED, Json(guild)))
}

async fn list_guilds(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
) -> Result<Json<Vec<Guild>>, AppError> {
    Ok(Json(db::list_guilds_for_user(&state.pool, user.id).await?))
}

async fn join_guild(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(guild_id): Path<Uuid>,
) -> Result<Json<Guild>, AppError> {
    Ok(Json(
        db::join_guild(&state.pool, guild_id, user.id, &[]).await?,
    ))
}

async fn list_channels(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(guild_id): Path<Uuid>,
) -> Result<Json<Vec<Channel>>, AppError> {
    let guild = db::get_guild(&state.pool, guild_id)
        .await?
        .ok_or(AppError::NotFound)?;

    // Membership is enforced here too, so non-members cannot enumerate channels.
    permissions_for_member(&state.pool, &guild, user.id).await?;

    Ok(Json(
        db::list_channels_for_guild(&state.pool, guild_id).await?,
    ))
}

async fn create_channel(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(guild_id): Path<Uuid>,
    Json(payload): Json<CreateChannelRequest>,
) -> Result<(StatusCode, Json<Channel>), AppError> {
    let guild = db::get_guild(&state.pool, guild_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let permissions = permissions_for_member(&state.pool, &guild, user.id).await?;
    if !permissions.can(Permissions::MANAGE_CHANNELS) {
        return Err(AppError::Forbidden(
            "you need the MANAGE_CHANNELS permission to create channels".to_string(),
        ));
    }

    let name = validate_channel_name(&payload.name)?;

    if db::get_channel_by_name(&state.pool, guild_id, &name)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "a channel named '{name}' already exists"
        )));
    }

    let channel = Channel {
        id: Uuid::new_v4(),
        guild_id: Some(guild_id),
        name,
        kind: payload.kind.unwrap_or(ChannelType::Text),
        topic: payload.topic,
        position: db::next_channel_position(&state.pool, guild_id).await?,
        created_at: Utc::now(),
    };

    db::create_channel(&state.pool, &channel)
        .await
        .map_err(|err| {
            if is_unique_violation(&err) {
                AppError::Conflict(format!("a channel named '{}' already exists", channel.name))
            } else {
                err
            }
        })?;

    Ok((StatusCode::CREATED, Json(channel)))
}
/// List the members of a guild with their public profiles.
///
/// * `GET /api/guilds/{guild_id}/members`  roster of the guild
async fn list_members(
    State(state): State<AppState>,
    AuthUser { user, .. }: AuthUser,
    Path(guild_id): Path<Uuid>,
) -> Result<Json<Vec<GuildMember>>, AppError> {
    let guild = db::get_guild(&state.pool, guild_id)
        .await?
        .ok_or(AppError::NotFound)?;

    // Membership is enforced here too, so non-members cannot enumerate the roster.
    permissions_for_member(&state.pool, &guild, user.id).await?;

    Ok(Json(db::list_guild_members(&state.pool, guild_id).await?))
}
