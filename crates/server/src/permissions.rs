//! Permission resolution for guild members.
//!
//! The guild owner always has `ADMINISTRATOR`. Other members get the default
//! member set below. The schema has no separate role table, so role-based
//! grants are not modelled; ownership is carried by `guilds.owner_id` and the
//! membership row by `guild_members`.

use discord_shared::models::Guild;
use discord_shared::permissions::Permissions;
use uuid::Uuid;

use crate::db;
use crate::error::{AppError, AppResult};
use sqlx::SqlitePool;

/// Permissions granted to every member by default: read history, react, use
/// commands, voice, embed and attach files.
pub fn member_permissions() -> Permissions {
    Permissions::READ_MESSAGE_HISTORY
        | Permissions::ADD_REACTIONS
        | Permissions::USE_APPLICATION_COMMANDS
        | Permissions::CONNECT
        | Permissions::SPEAK
        | Permissions::EMBED_LINKS
        | Permissions::ATTACH_FILES
}

/// Resolve the permissions `user_id` has inside `guild`.
///
/// Returns [`AppError::Forbidden`] when the user is not a member of the guild.
pub async fn permissions_for_member(
    pool: &SqlitePool,
    guild: &Guild,
    user_id: Uuid,
) -> AppResult<Permissions> {
    if guild.owner_id == user_id {
        // The owner is an administrator. `Permissions::ADMINISTRATOR` is a
        // single bit, so return the full set rather than relying on implicit
        // implication when callers check individual permissions.
        return Ok(Permissions::all());
    }

    let is_member = db::get_guild_member(pool, guild.id, user_id).await?;

    if is_member.is_none() {
        return Err(AppError::Forbidden(
            "you are not a member of this guild".to_string(),
        ));
    }

    Ok(member_permissions())
}
