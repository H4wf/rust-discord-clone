//! Core domain models.
//!
//! Every model is plain data: it serialises to JSON for the WebSocket protocol and
//! can be rebuilt from the same fields when read back out of SQLite.

use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The presence status of a user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserStatus {
    #[default]
    Offline,
    Online,
    Idle,
    Dnd,
    Invisible,
}

impl UserStatus {
    /// The canonical spelling persisted in SQLite and sent over the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Online => "online",
            Self::Idle => "idle",
            Self::Dnd => "dnd",
            Self::Invisible => "invisible",
        }
    }

    /// Parse a status from its canonical spelling.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "offline" => Some(Self::Offline),
            "online" => Some(Self::Online),
            "idle" => Some(Self::Idle),
            "dnd" => Some(Self::Dnd),
            "invisible" => Some(Self::Invisible),
            _ => None,
        }
    }
}

impl FromStr for UserStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or_else(|| format!("unknown user status: {value}"))
    }
}

/// A platform user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub email: String,
    pub avatar_url: Option<String>,
    pub status: UserStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl User {
    /// Build a user that has just been created, with a fresh timestamp.
    pub fn new(
        id: Uuid,
        username: impl Into<String>,
        display_name: impl Into<String>,
        email: impl Into<String>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id,
            username: username.into(),
            display_name: display_name.into(),
            email: email.into(),
            avatar_url: None,
            status: UserStatus::Offline,
            created_at: now,
            updated_at: now,
        }
    }

    /// Whether this user's avatar has been set.
    pub fn has_avatar(&self) -> bool {
        self.avatar_url
            .as_deref()
            .is_some_and(|url| !url.is_empty())
    }
}

/// The kind of a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    Text,
    Voice,
    Category,
    Announcement,
}

impl ChannelType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Voice => "voice",
            Self::Category => "category",
            Self::Announcement => "announcement",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "text" => Some(Self::Text),
            "voice" => Some(Self::Voice),
            "category" => Some(Self::Category),
            "announcement" => Some(Self::Announcement),
            _ => None,
        }
    }
}

/// A text, voice or announcement channel inside a guild, or the backing channel
/// of a direct message (where `guild_id` is `None`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: Uuid,
    pub guild_id: Option<Uuid>,
    pub name: String,
    pub kind: ChannelType,
    pub topic: Option<String>,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

impl Channel {
    /// Whether this channel lives inside a guild rather than being a DM channel.
    pub fn is_guild_channel(&self) -> bool {
        self.guild_id.is_some()
    }
}

/// A guild (server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guild {
    pub id: Uuid,
    pub name: String,
    pub icon_url: Option<String>,
    pub owner_id: Uuid,
    pub member_count: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Guild {
    /// Whether another user can be added to the guild without extra checks.
    pub fn has_capacity(&self, max_members: u32) -> bool {
        self.member_count < max_members
    }
}

/// A message posted in a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub author_id: Uuid,
    pub content: String,
    pub reply_to_id: Option<Uuid>,
    pub attachments: Vec<String>,
    pub edited_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl Message {
    /// Whether the message was edited after creation.
    pub fn is_edited(&self) -> bool {
        self.edited_at.is_some()
    }

    /// Whether the message is a reply to another message.
    pub fn is_reply(&self) -> bool {
        self.reply_to_id.is_some()
    }
}

/// A direct message between exactly two users.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessage {
    pub id: Uuid,
    pub sender_id: Uuid,
    pub recipient_id: Uuid,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

impl DirectMessage {
    /// Whether `user_id` took part in the conversation.
    pub fn involves(&self, user_id: Uuid) -> bool {
        self.sender_id == user_id || self.recipient_id == user_id
    }

    /// The other participant of the conversation, if `user_id` is in it.
    pub fn peer(&self, user_id: Uuid) -> Option<Uuid> {
        if self.sender_id == user_id {
            Some(self.recipient_id)
        } else if self.recipient_id == user_id {
            Some(self.sender_id)
        } else {
            None
        }
    }
}

/// One direct-message conversation: the other party and the newest message in
/// that conversation, if any.
///
/// Returned by `GET /api/dms/conversations`; the client uses the pair to render
/// the DM sidebar without a follow-up request per conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmConversation {
    pub peer: User,
    pub last_message: Option<DirectMessage>,
}

/// The result of `GET /api/dms/conversations`.
///
/// `conversations` always lists the users the caller has DM history with. When
/// a non-empty `query` is supplied, `users` additionally contains up to a
/// handful of matching accounts so the caller can start a new conversation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DmDirectory {
    pub conversations: Vec<DmConversation>,
    pub users: Vec<User>,
}

/// A member's membership of a guild.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub guild_id: Uuid,
    pub user_id: Uuid,
    pub nick: Option<String>,
    pub roles: Vec<Uuid>,
    pub joined_at: DateTime<Utc>,
}

impl Member {
    /// Whether the member holds `role_id`.
    pub fn has_role(&self, role_id: Uuid) -> bool {
        self.roles.contains(&role_id)
    }
}

/// A guild membership together with the public profile of the user it belongs to.
///
/// The member-list endpoint returns these so a client can render names,
/// statuses and nicknames without a second request per user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildMember {
    pub guild_id: Uuid,
    pub user_id: Uuid,
    pub username: String,
    pub display_name: String,
    pub nick: Option<String>,
    pub roles: Vec<Uuid>,
    pub joined_at: DateTime<Utc>,
    pub status: UserStatus,
}

impl GuildMember {
    /// The name a member list should show: nickname when set, otherwise the
    /// account display name.
    pub fn label(&self) -> &str {
        match self.nick.as_deref().filter(|nick| !nick.trim().is_empty()) {
            Some(nick) => nick,
            None => self.display_name.as_str(),
        }
    }

    /// The name used to search or address the member when they have no nickname.
    pub fn handle(&self) -> &str {
        self.username.as_str()
    }
}
