//! The strict WebSocket protocol.
//!
//! Both directions are internally tagged on a `type` field using snake_case
//! names. `deny_unknown_fields` keeps clients honest: a malformed envelope is
//! rejected instead of silently dropping fields.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{DirectMessage, Guild, Member, Message, User, UserStatus};

/// An envelope sent from the client to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientEvent {
    /// Complete the handshake and identify the connection.
    Authenticate { token: String },
    /// Post a message into a guild channel.
    SendMessage { channel_id: Uuid, content: String },
    /// Post a message into a direct message conversation.
    SendDirectMessage { recipient_id: Uuid, content: String },
    /// Create a new guild.
    CreateGuild { name: String },
    /// Join an existing guild.
    JoinGuild { guild_id: Uuid },
    /// Leave a guild.
    LeaveGuild { guild_id: Uuid },
    /// Request recent messages from a channel.
    GetChannelHistory { channel_id: Uuid, limit: u64 },
    /// Keep the connection alive; the server answers with [`ServerEvent::Pong`].
    Ping { timestamp: DateTime<Utc> },
    /// The user is typing in a channel.
    TypingStart { channel_id: Uuid },
}

/// An envelope sent from the server to the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerEvent {
    /// The handshake succeeded and the user is now known to the server.
    Authenticated { user: User },
    /// A message was created in a guild channel.
    MessageCreated { message: Message },
    /// A direct message was created.
    DirectMessageCreated { message: DirectMessage },
    /// A guild was created.
    GuildCreated { guild: Guild },
    /// A member joined a guild.
    MemberJoined { member: Member },
    /// A reply confirming a client ping.
    Pong { timestamp: DateTime<Utc> },
    /// A user's presence changed: they connected or disconnected.
    ///
    /// Broadcast to the online members of every guild the user belongs to.
    PresenceUpdate { user_id: Uuid, status: UserStatus },
    /// A user is typing in a channel.
    ///
    /// Broadcast to the members of the channel's guild, excluding the typist.
    UserTyping { user_id: Uuid, channel_id: Uuid },
    /// The requested channel history.
    History { messages: Vec<Message> },
    /// A protocol or application error.
    Error { code: String, message: String },
}

impl ClientEvent {
    /// Whether this event needs an authenticated connection.
    pub fn requires_auth(&self) -> bool {
        !matches!(self, Self::Authenticate { .. })
    }
}

impl ServerEvent {
    /// Whether this event is an error payload.
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_event_round_trips_through_json() {
        let event = ClientEvent::SendMessage {
            channel_id: Uuid::new_v4(),
            content: "hello".to_string(),
        };
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(json.contains(r#""type":"send_message""#));

        let back: ClientEvent = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(event, back);
    }

    #[test]
    fn client_event_rejects_unknown_fields() {
        let raw = r#"{"type":"ping","timestamp":"2026-01-01T00:00:00Z","bogus":1}"#;
        assert!(
            serde_json::from_str::<ClientEvent>(raw).is_err(),
            "unknown fields must be rejected"
        );
    }

    #[test]
    fn server_event_round_trips_through_json() {
        let event = ServerEvent::Pong {
            timestamp: Utc::now(),
        };
        let json = serde_json::to_string(&event).expect("serialize");
        assert!(json.contains(r#""type":"pong""#));

        let back: ServerEvent = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(event, back);
        assert!(!back.is_error());
    }

    #[test]
    fn authentication_is_the_only_unauthenticated_event() {
        assert!(!ClientEvent::Authenticate {
            token: String::new()
        }
        .requires_auth());
        assert!(ClientEvent::Ping {
            timestamp: Utc::now()
        }
        .requires_auth());
        assert!(ClientEvent::TypingStart {
            channel_id: Uuid::new_v4()
        }
        .requires_auth());
    }

    #[test]
    fn presence_and_typing_events_round_trip_through_json() {
        let presence = ServerEvent::PresenceUpdate {
            user_id: Uuid::new_v4(),
            status: UserStatus::Online,
        };
        let json = serde_json::to_string(&presence).expect("serialize presence");
        assert!(json.contains(r#""type":"presence_update""#));
        assert!(json.contains(r#""status":"online""#));
        assert_eq!(
            serde_json::from_str::<ServerEvent>(&json).expect("deserialize presence"),
            presence
        );

        let typing = ServerEvent::UserTyping {
            user_id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
        };
        let json = serde_json::to_string(&typing).expect("serialize typing");
        assert!(json.contains(r#""type":"user_typing""#));
        assert_eq!(
            serde_json::from_str::<ServerEvent>(&json).expect("deserialize typing"),
            typing
        );
    }
}
