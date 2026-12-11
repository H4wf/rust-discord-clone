//! SQLite connection management and repository queries.
//!
//! Rows are decoded into private `Row` structs whose columns are all plain
//! strings/integers. Timestamps and UUIDs are parsed explicitly, which keeps
//! the storage format (RFC 3339 TEXT) independent of sqlx feature flags.

use std::path::Path;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use discord_shared::models::{
    Channel, ChannelType, DirectMessage, DmConversation, Guild, GuildMember, Member, Message, User,
    UserStatus,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions, SqliteRow};
use sqlx::{Executor, FromRow, Row, Sqlite};
use uuid::Uuid;

use crate::error::{AppError, AppResult};

/// Open (or create) the database, apply pending migrations and return a pool.
///
/// In-memory databases are pinned to a single connection so that every query
/// sees the same database.
pub async fn connect(database_url: &str) -> AppResult<SqlitePool> {
    if let Some(path) = sqlite_path(database_url) {
        if let Some(parent) = Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
    }

    let options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true)
        .foreign_keys(true);

    let max_connections = if database_url.contains(":memory:") {
        1
    } else {
        5
    };

    let pool = SqlitePoolOptions::new()
        .max_connections(max_connections)
        .connect_with(options)
        .await?;

    sqlx::migrate!("./migrations").run(&pool).await?;

    Ok(pool)
}

/// The file part of a `sqlite://` URL, without query parameters.
fn sqlite_path(database_url: &str) -> Option<&str> {
    database_url
        .strip_prefix("sqlite://")
        .map(|rest| rest.split('?').next().unwrap_or_default())
}

fn parse_timestamp(value: &str) -> Result<DateTime<Utc>, AppError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|_| AppError::Internal)
}

fn parse_uuid(value: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(value).map_err(|_| AppError::Internal)
}

fn parse_optional_uuid(value: Option<&str>) -> Result<Option<Uuid>, AppError> {
    match value {
        Some(raw) => parse_uuid(raw).map(Some),
        None => Ok(None),
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(value: &str, context: &str) -> Result<T, AppError> {
    serde_json::from_str(value).map_err(|err| AppError::Json(format!("invalid {context}: {err}")))
}

// ---------------------------------------------------------------- users ----

struct UserRow {
    id: String,
    username: String,
    display_name: String,
    email: String,
    avatar_url: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
}

impl<'r> FromRow<'r, SqliteRow> for UserRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            email: row.try_get("email")?,
            avatar_url: row.try_get("avatar_url")?,
            status: row.try_get("status")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

/// Build a [`User`] from its persisted column values.
#[allow(clippy::too_many_arguments)] // One argument per persisted column.
fn user_from_parts(
    id: String,
    username: String,
    display_name: String,
    email: String,
    avatar_url: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
) -> Result<User, AppError> {
    Ok(User {
        id: parse_uuid(&id)?,
        username,
        display_name,
        email,
        avatar_url,
        status: UserStatus::parse(&status).ok_or(AppError::Internal)?,
        created_at: parse_timestamp(&created_at)?,
        updated_at: parse_timestamp(&updated_at)?,
    })
}

impl TryFrom<UserRow> for User {
    type Error = AppError;

    fn try_from(row: UserRow) -> Result<Self, Self::Error> {
        user_from_parts(
            row.id,
            row.username,
            row.display_name,
            row.email,
            row.avatar_url,
            row.status,
            row.created_at,
            row.updated_at,
        )
    }
}

/// Insert a user together with the hash of their password. Fails if the
/// username or email is already taken.
///
/// The executor is generic so callers can run the insert inside a transaction.
pub async fn create_user<'e, E>(executor: E, user: &User, password_hash: &str) -> AppResult<()>
where
    E: Executor<'e, Database = Sqlite>,
{
    sqlx::query(
        r#"
        INSERT INTO users (id, username, display_name, email, avatar_url, status, created_at, updated_at, password_hash)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(user.id.to_string())
    .bind(user.username.as_str())
    .bind(user.display_name.as_str())
    .bind(user.email.as_str())
    .bind(user.avatar_url.as_deref())
    .bind(user.status.as_str())
    .bind(user.created_at.to_rfc3339())
    .bind(user.updated_at.to_rfc3339())
    .bind(password_hash)
    .execute(executor)
    .await?;

    Ok(())
}

/// Fetch a user by primary key.
pub async fn get_user_by_id(pool: &SqlitePool, id: Uuid) -> AppResult<Option<User>> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at \
         FROM users WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(User::try_from).transpose()
}

// ----------------------------------------------------------------- guilds ----

struct GuildRow {
    id: String,
    name: String,
    icon_url: Option<String>,
    owner_id: String,
    member_count: i64,
    created_at: String,
    updated_at: String,
}

impl<'r> FromRow<'r, SqliteRow> for GuildRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            icon_url: row.try_get("icon_url")?,
            owner_id: row.try_get("owner_id")?,
            member_count: row.try_get("member_count")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

impl TryFrom<GuildRow> for Guild {
    type Error = AppError;

    fn try_from(row: GuildRow) -> Result<Self, Self::Error> {
        Ok(Guild {
            id: parse_uuid(&row.id)?,
            name: row.name,
            icon_url: row.icon_url,
            owner_id: parse_uuid(&row.owner_id)?,
            member_count: u32::try_from(row.member_count).map_err(|_| AppError::Internal)?,
            created_at: parse_timestamp(&row.created_at)?,
            updated_at: parse_timestamp(&row.updated_at)?,
        })
    }
}

/// Insert a guild. The executor is generic so callers can run the insert
/// inside a transaction.
pub async fn create_guild<'e, E>(executor: E, guild: &Guild) -> AppResult<()>
where
    E: Executor<'e, Database = Sqlite>,
{
    sqlx::query(
        r#"
        INSERT INTO guilds (id, name, icon_url, owner_id, member_count, created_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(guild.id.to_string())
    .bind(guild.name.as_str())
    .bind(guild.icon_url.as_deref())
    .bind(guild.owner_id.to_string())
    .bind(guild.member_count as i64)
    .bind(guild.created_at.to_rfc3339())
    .bind(guild.updated_at.to_rfc3339())
    .execute(executor)
    .await?;

    Ok(())
}

// -------------------------------------------------------------- channels ----

struct ChannelRow {
    id: String,
    guild_id: Option<String>,
    name: String,
    kind: String,
    topic: Option<String>,
    position: i32,
    created_at: String,
}

impl<'r> FromRow<'r, SqliteRow> for ChannelRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            guild_id: row.try_get("guild_id")?,
            name: row.try_get("name")?,
            kind: row.try_get("kind")?,
            topic: row.try_get("topic")?,
            position: row.try_get("position")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

impl TryFrom<ChannelRow> for Channel {
    type Error = AppError;

    fn try_from(row: ChannelRow) -> Result<Self, Self::Error> {
        Ok(Channel {
            id: parse_uuid(&row.id)?,
            guild_id: parse_optional_uuid(row.guild_id.as_deref())?,
            name: row.name,
            kind: ChannelType::parse(&row.kind).ok_or(AppError::Internal)?,
            topic: row.topic,
            position: row.position,
            created_at: parse_timestamp(&row.created_at)?,
        })
    }
}

/// Insert a channel. `guild_id` may be `None` for a direct-message channel.
///
/// The executor is generic so callers can run the insert inside a transaction.
pub async fn create_channel<'e, E>(executor: E, channel: &Channel) -> AppResult<()>
where
    E: Executor<'e, Database = Sqlite>,
{
    sqlx::query(
        r#"
        INSERT INTO channels (id, guild_id, name, kind, topic, position, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(channel.id.to_string())
    .bind(channel.guild_id.map(|id| id.to_string()))
    .bind(channel.name.as_str())
    .bind(channel.kind.as_str())
    .bind(channel.topic.as_deref())
    .bind(channel.position)
    .bind(channel.created_at.to_rfc3339())
    .execute(executor)
    .await?;

    Ok(())
}

// --------------------------------------------------------------- messages ----

struct MessageRow {
    id: String,
    channel_id: String,
    author_id: String,
    content: String,
    reply_to_id: Option<String>,
    attachments: String,
    edited_at: Option<String>,
    created_at: String,
}

impl<'r> FromRow<'r, SqliteRow> for MessageRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            channel_id: row.try_get("channel_id")?,
            author_id: row.try_get("author_id")?,
            content: row.try_get("content")?,
            reply_to_id: row.try_get("reply_to_id")?,
            attachments: row.try_get("attachments")?,
            edited_at: row.try_get("edited_at")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

impl TryFrom<MessageRow> for Message {
    type Error = AppError;

    fn try_from(row: MessageRow) -> Result<Self, Self::Error> {
        Ok(Message {
            id: parse_uuid(&row.id)?,
            channel_id: parse_uuid(&row.channel_id)?,
            author_id: parse_uuid(&row.author_id)?,
            content: row.content,
            reply_to_id: parse_optional_uuid(row.reply_to_id.as_deref())?,
            attachments: parse_json(&row.attachments, "message attachments")?,
            edited_at: match row.edited_at {
                Some(raw) => Some(parse_timestamp(&raw)?),
                None => None,
            },
            created_at: parse_timestamp(&row.created_at)?,
        })
    }
}

/// Insert a message. `attachments` is stored as a JSON array of URLs.
///
/// The executor is generic so callers can run the insert inside a transaction.
pub async fn insert_message<'e, E>(executor: E, message: &Message) -> AppResult<()>
where
    E: Executor<'e, Database = Sqlite>,
{
    let attachments = serde_json::to_string(&message.attachments)?;

    sqlx::query(
        r#"
        INSERT INTO messages
            (id, channel_id, author_id, content, reply_to_id, attachments, edited_at, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        "#,
    )
    .bind(message.id.to_string())
    .bind(message.channel_id.to_string())
    .bind(message.author_id.to_string())
    .bind(message.content.as_str())
    .bind(message.reply_to_id.map(|id| id.to_string()))
    .bind(attachments)
    .bind(message.edited_at.map(|timestamp| timestamp.to_rfc3339()))
    .bind(message.created_at.to_rfc3339())
    .execute(executor)
    .await?;

    Ok(())
}

/// List the most recent messages in a channel, oldest first, capped at `limit`.
pub async fn list_messages(
    pool: &SqlitePool,
    channel_id: Uuid,
    limit: u64,
) -> AppResult<Vec<Message>> {
    let rows = sqlx::query_as::<_, MessageRow>(
        r#"
        SELECT id, channel_id, author_id, content, reply_to_id, attachments, edited_at, created_at
        FROM messages
        WHERE channel_id = ?1
        ORDER BY created_at DESC
        LIMIT ?2
        "#,
    )
    .bind(channel_id.to_string())
    .bind(limit as i64)
    .fetch_all(pool)
    .await?;

    let mut messages: Vec<Message> = Vec::with_capacity(rows.len());
    for row in rows {
        messages.push(Message::try_from(row)?);
    }
    messages.reverse();

    Ok(messages)
}

// ---------------------------------------------------------- guild members ----

struct MemberRow {
    guild_id: String,
    user_id: String,
    nick: Option<String>,
    roles: String,
    joined_at: String,
}

impl<'r> FromRow<'r, SqliteRow> for MemberRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            guild_id: row.try_get("guild_id")?,
            user_id: row.try_get("user_id")?,
            nick: row.try_get("nick")?,
            roles: row.try_get("roles")?,
            joined_at: row.try_get("joined_at")?,
        })
    }
}

impl TryFrom<MemberRow> for Member {
    type Error = AppError;

    fn try_from(row: MemberRow) -> Result<Self, Self::Error> {
        Ok(Member {
            guild_id: parse_uuid(&row.guild_id)?,
            user_id: parse_uuid(&row.user_id)?,
            nick: row.nick,
            roles: parse_json(&row.roles, "member roles")?,
            joined_at: parse_timestamp(&row.joined_at)?,
        })
    }
}

/// Insert or update a guild membership. The executor is generic so callers
/// can run the write inside a transaction.
pub async fn upsert_guild_member<'e, E>(executor: E, member: &Member) -> AppResult<()>
where
    E: Executor<'e, Database = Sqlite>,
{
    let roles = serde_json::to_string(&member.roles)?;

    sqlx::query(
        r#"
        INSERT INTO guild_members (guild_id, user_id, nick, roles, joined_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        ON CONFLICT (guild_id, user_id) DO UPDATE SET
            nick = excluded.nick,
            roles = excluded.roles
        "#,
    )
    .bind(member.guild_id.to_string())
    .bind(member.user_id.to_string())
    .bind(member.nick.as_deref())
    .bind(roles)
    .bind(member.joined_at.to_rfc3339())
    .execute(executor)
    .await?;

    Ok(())
}

/// Fetch a guild membership by guild and user.
pub async fn get_guild_member<'e, E>(
    executor: E,
    guild_id: Uuid,
    user_id: Uuid,
) -> AppResult<Option<Member>>
where
    E: Executor<'e, Database = Sqlite>,
{
    let row = sqlx::query_as::<_, MemberRow>(
        "SELECT guild_id, user_id, nick, roles, joined_at \
         FROM guild_members WHERE guild_id = ?1 AND user_id = ?2",
    )
    .bind(guild_id.to_string())
    .bind(user_id.to_string())
    .fetch_optional(executor)
    .await?;

    row.map(Member::try_from).transpose()
}

// ---------------------------------------------------------- direct messages --

struct DirectMessageRow {
    id: String,
    sender_id: String,
    recipient_id: String,
    content: String,
    created_at: String,
}

impl<'r> FromRow<'r, SqliteRow> for DirectMessageRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            sender_id: row.try_get("sender_id")?,
            recipient_id: row.try_get("recipient_id")?,
            content: row.try_get("content")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

impl TryFrom<DirectMessageRow> for DirectMessage {
    type Error = AppError;

    fn try_from(row: DirectMessageRow) -> Result<Self, Self::Error> {
        Ok(DirectMessage {
            id: parse_uuid(&row.id)?,
            sender_id: parse_uuid(&row.sender_id)?,
            recipient_id: parse_uuid(&row.recipient_id)?,
            content: row.content,
            created_at: parse_timestamp(&row.created_at)?,
        })
    }
}

/// Insert a direct message.
pub async fn insert_direct_message(pool: &SqlitePool, message: &DirectMessage) -> AppResult<()> {
    sqlx::query(
        r#"
        INSERT INTO direct_messages (id, sender_id, recipient_id, content, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        "#,
    )
    .bind(message.id.to_string())
    .bind(message.sender_id.to_string())
    .bind(message.recipient_id.to_string())
    .bind(message.content.as_str())
    .bind(message.created_at.to_rfc3339())
    .execute(pool)
    .await?;

    Ok(())
}

/// List the most recent direct messages involving `user_id`, oldest first.
pub async fn list_direct_messages(
    pool: &SqlitePool,
    user_id: Uuid,
    limit: u64,
) -> AppResult<Vec<DirectMessage>> {
    let rows = sqlx::query_as::<_, DirectMessageRow>(
        r#"
            SELECT id, sender_id, recipient_id, content, created_at
            FROM direct_messages
            WHERE sender_id = ?1 OR recipient_id = ?1
            ORDER BY created_at DESC
            LIMIT ?3
            "#,
    )
    .bind(user_id.to_string())
    .bind(user_id.to_string())
    .bind(limit as i64)
    .fetch_all(pool)
    .await?;

    let mut messages: Vec<DirectMessage> = Vec::with_capacity(rows.len());
    for row in rows {
        messages.push(DirectMessage::try_from(row)?);
    }
    messages.reverse();

    Ok(messages)
}

/// Fetch a single direct message by primary key.
pub async fn get_direct_message(pool: &SqlitePool, id: Uuid) -> AppResult<Option<DirectMessage>> {
    let row = sqlx::query_as::<_, DirectMessageRow>(
        "SELECT id, sender_id, recipient_id, content, created_at FROM direct_messages WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(DirectMessage::try_from).transpose()
}

/// List the users `user_id` has direct-message history with, newest
/// conversation first.
///
/// A single query collects the distinct peer ids, then every profile and each
/// conversation's newest message is loaded. Conversations are ordered and
/// trimmed in Rust by their last message timestamp.
pub async fn list_dm_conversations(
    pool: &SqlitePool,
    user_id: Uuid,
    limit: u64,
) -> AppResult<Vec<DmConversation>> {
    let peer_rows: Vec<(String,)> = sqlx::query_as(
        r#"
            SELECT DISTINCT CASE WHEN sender_id = ?1 THEN recipient_id ELSE sender_id END AS peer_id
            FROM direct_messages
            WHERE sender_id = ?1 OR recipient_id = ?1
            "#,
    )
    .bind(user_id.to_string())
    .bind(user_id.to_string())
    .fetch_all(pool)
    .await?;

    let peer_ids: Vec<Uuid> = peer_rows
        .into_iter()
        .map(|(raw,)| parse_uuid(&raw))
        .collect::<Result<_, _>>()?;

    if peer_ids.is_empty() {
        return Ok(Vec::new());
    }

    let users = get_users_by_ids(pool, &peer_ids).await?;
    let mut conversations: Vec<(Option<DateTime<Utc>>, DmConversation)> = Vec::new();

    for peer_id in peer_ids {
        let Some(peer) = users.iter().find(|user| user.id == peer_id) else {
            continue;
        };
        let last_message = get_latest_direct_message_between(pool, user_id, peer_id).await?;
        conversations.push((
            last_message.as_ref().map(|message| message.created_at),
            DmConversation {
                peer: peer.clone(),
                last_message,
            },
        ));
    }

    // Newest conversation first; the timestamp is the last message's time.
    conversations.sort_by_key(|left| std::cmp::Reverse(left.0));
    conversations.truncate(limit as usize);

    Ok(conversations
        .into_iter()
        .map(|(_, conversation)| conversation)
        .collect())
}

/// Fetch one profile per id in a single query.
async fn get_users_by_ids(pool: &SqlitePool, ids: &[Uuid]) -> AppResult<Vec<User>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at \
         FROM users WHERE id IN ({placeholders})"
    );

    let mut query = sqlx::query_as::<_, UserRow>(&sql);
    for id in ids {
        query = query.bind(id.to_string());
    }

    let rows = query.fetch_all(pool).await?;
    rows.into_iter().map(User::try_from).collect()
}

/// Search users by username or display name, excluding `exclude_id`.
///
/// SQLite's `LIKE` is case-insensitive for ASCII text, so the search matches
/// regardless of capitalization. Results are ordered by username and capped at
/// `limit`.
pub async fn search_users(
    pool: &SqlitePool,
    exclude_id: Uuid,
    query: &str,
    limit: u64,
) -> AppResult<Vec<User>> {
    let pattern = format!("%{query}%");
    let rows = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at \
         FROM users \
         WHERE id <> ?1 AND (username LIKE ?2 OR display_name LIKE ?2) \
         ORDER BY username ASC \
         LIMIT ?3",
    )
    .bind(exclude_id.to_string())
    .bind(&pattern)
    .bind(limit as i64)
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(User::try_from).collect()
}

/// The newest direct message between `user_id` and `peer_id`, if any.
pub async fn get_latest_direct_message_between(
    pool: &SqlitePool,
    user_id: Uuid,
    peer_id: Uuid,
) -> AppResult<Option<DirectMessage>> {
    let row = sqlx::query_as::<_, DirectMessageRow>(
        r#"
        SELECT id, sender_id, recipient_id, content, created_at
        FROM direct_messages
        WHERE (sender_id = ?1 OR recipient_id = ?1)
          AND (sender_id = ?2 OR recipient_id = ?2)
        ORDER BY created_at DESC, id DESC
        LIMIT 1
        "#,
    )
    .bind(user_id.to_string())
    .bind(peer_id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(DirectMessage::try_from).transpose()
}

/// List direct messages between two users, oldest first, newest page first
/// when `before` is omitted.
///
/// `before` is a direct-message id or an RFC 3339 timestamp; results are older
/// than the cursor. A malformed cursor is a `BadRequest` so callers can report
/// it instead of silently paging from the beginning.
pub async fn list_direct_messages_between(
    pool: &SqlitePool,
    user_id: Uuid,
    peer_id: Uuid,
    limit: u64,
    before: Option<&str>,
) -> AppResult<Vec<DirectMessage>> {
    let rows = match before {
        None => {
            sqlx::query_as::<_, DirectMessageRow>(
                r#"
                SELECT id, sender_id, recipient_id, content, created_at
                FROM direct_messages
                WHERE (sender_id = ?1 OR recipient_id = ?1)
                  AND (sender_id = ?2 OR recipient_id = ?2)
                ORDER BY created_at DESC, id DESC
                LIMIT ?3
                "#,
            )
            .bind(user_id.to_string())
            .bind(peer_id.to_string())
            .bind(limit as i64)
            .fetch_all(pool)
            .await?
        }
        Some(raw) => {
            if let Ok(cursor_id) = Uuid::parse_str(raw) {
                let cursor = get_direct_message(pool, cursor_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                let created_at = cursor.created_at.to_rfc3339();
                let cursor_id = cursor.id.to_string();

                sqlx::query_as::<_, DirectMessageRow>(
                    r#"
                    SELECT id, sender_id, recipient_id, content, created_at
                    FROM direct_messages
                    WHERE (sender_id = ?1 OR recipient_id = ?1)
                      AND (sender_id = ?2 OR recipient_id = ?2)
                      AND (created_at < ?3 OR (created_at = ?3 AND id < ?4))
                    ORDER BY created_at DESC, id DESC
                    LIMIT ?5
                    "#,
                )
                .bind(user_id.to_string())
                .bind(peer_id.to_string())
                .bind(&created_at)
                .bind(&cursor_id)
                .bind(limit as i64)
                .fetch_all(pool)
                .await?
            } else {
                let timestamp = DateTime::parse_from_rfc3339(raw)
                    .map_err(|_| {
                        AppError::BadRequest(
                            "before must be a direct message id or an RFC 3339 timestamp"
                                .to_string(),
                        )
                    })?
                    .with_timezone(&Utc);
                let created_at = timestamp.to_rfc3339();

                sqlx::query_as::<_, DirectMessageRow>(
                    r#"
                    SELECT id, sender_id, recipient_id, content, created_at
                    FROM direct_messages
                    WHERE (sender_id = ?1 OR recipient_id = ?1)
                      AND (sender_id = ?2 OR recipient_id = ?2)
                      AND created_at < ?3
                    ORDER BY created_at DESC, id DESC
                    LIMIT ?4
                    "#,
                )
                .bind(user_id.to_string())
                .bind(peer_id.to_string())
                .bind(&created_at)
                .bind(limit as i64)
                .fetch_all(pool)
                .await?
            }
        }
    };

    let mut messages: Vec<DirectMessage> = Vec::with_capacity(rows.len());
    for row in rows {
        messages.push(DirectMessage::try_from(row)?);
    }
    messages.reverse();

    Ok(messages)
}

// ------------------------------------------------------------ lookups ----

/// Fetch a user by email.
pub async fn get_user_by_email(pool: &SqlitePool, email: &str) -> AppResult<Option<User>> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at \
         FROM users WHERE email = ?1",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;

    row.map(User::try_from).transpose()
}

/// Fetch a user by username.
pub async fn get_user_by_username(pool: &SqlitePool, username: &str) -> AppResult<Option<User>> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at \
         FROM users WHERE username = ?1",
    )
    .bind(username)
    .fetch_optional(pool)
    .await?;

    row.map(User::try_from).transpose()
}

/// A user together with the hash used to verify their password.
///
/// The hash never leaves this module's login path; it is not part of [`User`]
/// so it cannot leak through JSON responses.
pub struct UserCredentials {
    pub user: User,
    pub password_hash: String,
}

struct CredentialRow {
    id: String,
    username: String,
    display_name: String,
    email: String,
    avatar_url: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
    password_hash: String,
}

impl<'r> FromRow<'r, SqliteRow> for CredentialRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            email: row.try_get("email")?,
            avatar_url: row.try_get("avatar_url")?,
            status: row.try_get("status")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            password_hash: row.try_get("password_hash")?,
        })
    }
}

impl CredentialRow {
    /// Split the row into the public user and its password hash.
    fn into_user_and_hash(self) -> Result<(User, String), AppError> {
        let CredentialRow {
            id,
            username,
            display_name,
            email,
            avatar_url,
            status,
            created_at,
            updated_at,
            password_hash,
        } = self;

        let user = user_from_parts(
            id,
            username,
            display_name,
            email,
            avatar_url,
            status,
            created_at,
            updated_at,
        )?;

        Ok((user, password_hash))
    }
}

async fn find_user_by(
    pool: &SqlitePool,
    sql: &str,
    value: &str,
) -> AppResult<Option<UserCredentials>> {
    let row = sqlx::query_as::<_, CredentialRow>(sql)
        .bind(value)
        .fetch_optional(pool)
        .await?;

    Ok(match row {
        Some(row) => {
            let (user, password_hash) = row.into_user_and_hash()?;
            Some(UserCredentials {
                user,
                password_hash,
            })
        }
        None => None,
    })
}

/// Look up a user by email for login, returning their password hash.
pub async fn get_user_by_email_with_password(
    pool: &SqlitePool,
    email: &str,
) -> AppResult<Option<UserCredentials>> {
    find_user_by(
        pool,
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at, password_hash \
         FROM users WHERE email = ?1",
        email,
    )
    .await
}

/// Look up a user by username for login, returning their password hash.
pub async fn get_user_by_username_with_password(
    pool: &SqlitePool,
    username: &str,
) -> AppResult<Option<UserCredentials>> {
    find_user_by(
        pool,
        "SELECT id, username, display_name, email, avatar_url, status, created_at, updated_at, password_hash \
         FROM users WHERE username = ?1",
        username,
    )
    .await
}

// ---------------------------------------------------------------- guilds ---

/// Fetch a guild by primary key.
pub async fn get_guild(pool: &SqlitePool, guild_id: Uuid) -> AppResult<Option<Guild>> {
    let row = sqlx::query_as::<_, GuildRow>(
        "SELECT id, name, icon_url, owner_id, member_count, created_at, updated_at \
         FROM guilds WHERE id = ?1",
    )
    .bind(guild_id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(Guild::try_from).transpose()
}

/// List every guild `user_id` is a member of, oldest first.
pub async fn list_guilds_for_user(pool: &SqlitePool, user_id: Uuid) -> AppResult<Vec<Guild>> {
    let rows = sqlx::query_as::<_, GuildRow>(
        "SELECT g.id, g.name, g.icon_url, g.owner_id, g.member_count, g.created_at, g.updated_at \
         FROM guilds g \
         INNER JOIN guild_members m ON m.guild_id = g.id \
         WHERE m.user_id = ?1 \
         ORDER BY g.created_at ASC, g.id ASC",
    )
    .bind(user_id.to_string())
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(Guild::try_from).collect()
}

/// Create a guild, its owner's membership and the default `#general` channel
/// atomically.
pub async fn create_guild_with_default_channel(
    pool: &SqlitePool,
    guild: &Guild,
    owner: &Member,
    channel: &Channel,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    create_guild(&mut *tx, guild).await?;
    upsert_guild_member(&mut *tx, owner).await?;
    create_channel(&mut *tx, channel).await?;
    tx.commit().await?;
    Ok(())
}

/// Add `user_id` to `guild_id`, bumping the member count once, and return the
/// guild. Joining an existing membership is idempotent.
pub async fn join_guild(
    pool: &SqlitePool,
    guild_id: Uuid,
    user_id: Uuid,
    roles: &[Uuid],
) -> AppResult<Guild> {
    let mut tx = pool.begin().await?;

    let guild_exists = sqlx::query_as::<_, GuildRow>(
        "SELECT id, name, icon_url, owner_id, member_count, created_at, updated_at \
         FROM guilds WHERE id = ?1",
    )
    .bind(guild_id.to_string())
    .fetch_optional(&mut *tx)
    .await?
    .is_some();

    if !guild_exists {
        return Err(AppError::NotFound);
    }

    let existing = sqlx::query_as::<_, MemberRow>(
        "SELECT guild_id, user_id, nick, roles, joined_at \
         FROM guild_members WHERE guild_id = ?1 AND user_id = ?2",
    )
    .bind(guild_id.to_string())
    .bind(user_id.to_string())
    .fetch_optional(&mut *tx)
    .await?;

    if existing.is_none() {
        let member = Member {
            guild_id,
            user_id,
            nick: None,
            roles: roles.to_vec(),
            joined_at: Utc::now(),
        };
        upsert_guild_member(&mut *tx, &member).await?;
        sqlx::query(
            "UPDATE guilds SET member_count = member_count + 1, updated_at = ?1 WHERE id = ?2",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(guild_id.to_string())
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    let guild = crate::db::get_guild(pool, guild_id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(guild)
}

// -------------------------------------------------------------- channels ---

/// Fetch a channel by primary key.
pub async fn get_channel(pool: &SqlitePool, channel_id: Uuid) -> AppResult<Option<Channel>> {
    let row = sqlx::query_as::<_, ChannelRow>(
        "SELECT id, guild_id, name, kind, topic, position, created_at FROM channels WHERE id = ?1",
    )
    .bind(channel_id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(Channel::try_from).transpose()
}

/// List the channels of a guild, ordered the way the client displays them.
pub async fn list_channels_for_guild(pool: &SqlitePool, guild_id: Uuid) -> AppResult<Vec<Channel>> {
    let rows = sqlx::query_as::<_, ChannelRow>(
        "SELECT id, guild_id, name, kind, topic, position, created_at \
         FROM channels WHERE guild_id = ?1 ORDER BY position ASC, id ASC",
    )
    .bind(guild_id.to_string())
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(Channel::try_from).collect()
}

/// Fetch a channel by name inside a guild.
pub async fn get_channel_by_name(
    pool: &SqlitePool,
    guild_id: Uuid,
    name: &str,
) -> AppResult<Option<Channel>> {
    let row = sqlx::query_as::<_, ChannelRow>(
        "SELECT id, guild_id, name, kind, topic, position, created_at \
         FROM channels WHERE guild_id = ?1 AND name = ?2",
    )
    .bind(guild_id.to_string())
    .bind(name)
    .fetch_optional(pool)
    .await?;

    row.map(Channel::try_from).transpose()
}

/// The next free `position` for a new channel in `guild_id`.
pub async fn next_channel_position(pool: &SqlitePool, guild_id: Uuid) -> AppResult<i32> {
    let (position,): (i64,) =
        sqlx::query_as("SELECT COALESCE(MAX(position), -1) + 1 FROM channels WHERE guild_id = ?1")
            .bind(guild_id.to_string())
            .fetch_one(pool)
            .await?;

    i32::try_from(position).map_err(|_| AppError::Internal)
}

// --------------------------------------------------------------- messages ---

/// Fetch a single message by primary key.
pub async fn get_message(pool: &SqlitePool, id: Uuid) -> AppResult<Option<Message>> {
    let row = sqlx::query_as::<_, MessageRow>(
        "SELECT id, channel_id, author_id, content, reply_to_id, attachments, edited_at, created_at \
         FROM messages WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(Message::try_from).transpose()
}

/// A cursor for paging backwards through a channel's history.
pub struct MessageCursor {
    pub created_at: String,
    pub id: String,
}

/// List messages older than a message cursor, oldest first.
pub async fn list_messages_before_id(
    pool: &SqlitePool,
    channel_id: Uuid,
    cursor: &MessageCursor,
    limit: u64,
) -> AppResult<Vec<Message>> {
    list_messages_older_than(
        pool,
        channel_id,
        Some((cursor.created_at.as_str(), Some(cursor.id.as_str()))),
        limit,
    )
    .await
}

/// List messages older than an RFC 3339 timestamp, oldest first.
pub async fn list_messages_before_time(
    pool: &SqlitePool,
    channel_id: Uuid,
    created_at: &str,
    limit: u64,
) -> AppResult<Vec<Message>> {
    list_messages_older_than(pool, channel_id, Some((created_at, None)), limit).await
}

async fn list_messages_older_than(
    pool: &SqlitePool,
    channel_id: Uuid,
    before: Option<(&str, Option<&str>)>,
    limit: u64,
) -> AppResult<Vec<Message>> {
    let rows = match before {
        Some((created_at, Some(id))) => {
            sqlx::query_as::<_, MessageRow>(
                "SELECT id, channel_id, author_id, content, reply_to_id, attachments, edited_at, created_at \
                 FROM messages \
                 WHERE channel_id = ?1 \
                   AND (created_at < ?2 OR (created_at = ?2 AND id < ?3)) \
                 ORDER BY created_at DESC, id DESC \
                 LIMIT ?4",
            )
            .bind(channel_id.to_string())
            .bind(created_at)
            .bind(id)
            .bind(limit as i64)
            .fetch_all(pool)
            .await?
        }
        Some((created_at, None)) => {
            sqlx::query_as::<_, MessageRow>(
                "SELECT id, channel_id, author_id, content, reply_to_id, attachments, edited_at, created_at \
                 FROM messages \
                 WHERE channel_id = ?1 AND created_at < ?2 \
                 ORDER BY created_at DESC, id DESC \
                 LIMIT ?3",
            )
            .bind(channel_id.to_string())
            .bind(created_at)
            .bind(limit as i64)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, MessageRow>(
                "SELECT id, channel_id, author_id, content, reply_to_id, attachments, edited_at, created_at \
                 FROM messages \
                 WHERE channel_id = ?1 \
                 ORDER BY created_at DESC, id DESC \
                 LIMIT ?2",
            )
            .bind(channel_id.to_string())
            .bind(limit as i64)
            .fetch_all(pool)
            .await?
        }
    };

    let mut messages: Vec<Message> = Vec::with_capacity(rows.len());
    for row in rows {
        messages.push(Message::try_from(row)?);
    }
    messages.reverse();

    Ok(messages)
}

// ---------------------------------------------------------- member rosters ---

struct GuildMemberRow {
    guild_id: String,
    user_id: String,
    username: String,
    display_name: String,
    nick: Option<String>,
    roles: String,
    joined_at: String,
    status: String,
}

impl<'r> FromRow<'r, SqliteRow> for GuildMemberRow {
    fn from_row(row: &'r SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            guild_id: row.try_get("guild_id")?,
            user_id: row.try_get("user_id")?,
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
            nick: row.try_get("nick")?,
            roles: row.try_get("roles")?,
            joined_at: row.try_get("joined_at")?,
            status: row.try_get("status")?,
        })
    }
}

impl TryFrom<GuildMemberRow> for GuildMember {
    type Error = AppError;

    fn try_from(row: GuildMemberRow) -> Result<Self, AppError> {
        Ok(GuildMember {
            guild_id: parse_uuid(&row.guild_id)?,
            user_id: parse_uuid(&row.user_id)?,
            username: row.username,
            display_name: row.display_name,
            nick: row.nick,
            roles: parse_json(&row.roles, "member roles")?,
            joined_at: parse_timestamp(&row.joined_at)?,
            status: UserStatus::parse(&row.status).ok_or(AppError::Internal)?,
        })
    }
}

/// List every member of `guild_id`, ordered by display name.
///
/// Membership is checked by the caller; this only reads the roster.
pub async fn list_guild_members(pool: &SqlitePool, guild_id: Uuid) -> AppResult<Vec<GuildMember>> {
    let rows = sqlx::query_as::<_, GuildMemberRow>(
        "SELECT m.guild_id, m.user_id, u.username, u.display_name, m.nick, \
                m.roles, m.joined_at, u.status \
         FROM guild_members m \
         INNER JOIN users u ON u.id = m.user_id \
         WHERE m.guild_id = ?1 \
         ORDER BY u.display_name ASC, u.username ASC",
    )
    .bind(guild_id.to_string())
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(GuildMember::try_from).collect()
}
