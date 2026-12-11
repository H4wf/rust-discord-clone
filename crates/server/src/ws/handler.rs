//! WebSocket gateway: `GET /ws`, the authentication handshake and the
//! per-connection protocol router.
//!
//! One task owns a socket for its whole lifetime. It reads inbound frames and
//! writes outbound frames, while the [`ConnectionHub`] hands it an unbounded
//! queue that the rest of the server can push events into. That gives every
//! socket a single writer (frames can never interleave) and lets the hub fan
//! out to any number of connections without touching the socket.

use std::time::Duration;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use chrono::Utc;
use discord_shared::models::{Channel, DirectMessage, Guild, Message, User, UserStatus};
use discord_shared::protocol::{ClientEvent, ServerEvent};
use futures_util::{Sink, SinkExt, StreamExt};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::auth;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::permissions::permissions_for_member;
use crate::state::AppState;
use crate::ws::hub::ConnectionHandle;

/// How long the server waits for the `Authenticate` frame before closing the
/// socket, so abandoned connections cannot linger forever.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Build the WebSocket routes.
pub fn router() -> Router<AppState> {
    Router::new().route("/ws", get(ws_handler))
}

/// `GET /ws`: upgrade the connection and run the gateway for its lifetime.
async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| {
        let state = state.clone();
        async move {
            if let Err(err) = handle_socket(socket, &state).await {
                warn!(%err, "websocket connection ended with an error");
            }
        }
    })
    .into_response()
}

/// Run one connection: authenticate, register with the hub, then route frames
/// until the peer goes away. The [`PresenceGuard`] cleans up on every path.
async fn handle_socket(socket: WebSocket, state: &AppState) -> AppResult<()> {
    // -- handshake: the first frame must authenticate the connection --------

    let mut socket = socket;
    let user = match authenticate(&mut socket, state).await {
        Ok(user) => user,
        Err(failure) => {
            // A rejected handshake gets a machine-readable reason before the
            // socket is closed, so clients can distinguish a bad token from a
            // transport error.
            let _ = send_event(&mut socket, &failure.event()).await;
            let _ = socket.close().await;
            return Ok(());
        }
    };

    // -- register with the hub and announce presence ------------------------

    // The connection owns one outbound queue and a handle that detaches it
    // when the socket goes away; the event loop below drains the queue and
    // writes it to the socket.
    let (mut out_rx, connection) = state.hub.connect(user.id);
    // Bound as `_guard` on purpose: it must outlive the handler so its
    // `Drop` detaches the connection on every exit path.
    let _guard = PresenceGuard::new(connection);

    let guilds = match db::list_guilds_for_user(&state.pool, user.id).await {
        Ok(guilds) => guilds,
        Err(err) => {
            warn!(%err, user_id = %user.id, "could not load guilds for a new connection");
            Vec::new()
        }
    };

    for guild in &guilds {
        state.hub.subscribe_guild(guild.id, user.id);
    }

    // The acknowledgement must be the first thing the client sees, so it is
    // written directly rather than through the fan-out queue.
    if send_event(
        &mut socket,
        &ServerEvent::Authenticated {
            user: online_user(&user),
        },
    )
    .await
    .is_err()
    {
        return Ok(());
    }

    for guild in &guilds {
        state
            .hub
            .broadcast_presence(guild.id, user.id, UserStatus::Online);
    }

    // -- event loop ---------------------------------------------------------

    let (mut write, mut read) = socket.split();

    loop {
        tokio::select! {
            incoming = read.next() => {
                match incoming {
                    Some(Ok(WsMessage::Text(text))) => {
                        let event: ClientEvent = match serde_json::from_str(&text) {
                            Ok(event) => event,
                            Err(err) => {
                                let _ = send_event(
                                    &mut write,
                                    &ServerEvent::Error {
                                        code: "invalid_event".to_string(),
                                        message: format!("malformed ClientEvent: {err}"),
                                    },
                                )
                                .await;
                                break;
                            }
                        };

                        // Every inbound frame is authenticated by now; a second
                        // Authenticate or any other event is routed normally.
                        if let Some(response) = dispatch(state, &user, event).await {
                            if send_event(&mut write, &response).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) => break,
                    // Binary frames are not part of the JSON protocol.
                    Some(Ok(WsMessage::Binary(_))) => continue,
                    // Ping/Pong are answered by the WebSocket implementation.
                    Some(Ok(WsMessage::Ping(_))) | Some(Ok(WsMessage::Pong(_))) => continue,
                    Some(Err(err)) => {
                        warn!(%err, user_id = %user.id, "websocket read error");
                        break;
                    }
                    None => break,
                }
            }
            outgoing = out_rx.recv() => {
                match outgoing {
                    Some(event) => {
                        if send_event(&mut write, &event).await.is_err() {
                            break;
                        }
                    }
                    // The sender was dropped, which cannot happen while the
                    // connection is registered; treat it as a closed socket.
                    None => break,
                }
            }
        }
    }

    let _ = write.close().await;
    info!(user_id = %user.id, "websocket connection closed");
    Ok(())
}

// -------------------------------------------------------------- cleanup --

/// Detaches the connection when the handler exits, on every path (normal
/// return, panic or task cancellation), so a socket that dies without a
/// graceful close still announces its departure and stops receiving broadcasts.
///
/// The hub refcounts connections, so closing one of several tabs of the same
/// user does not announce an offline state.
struct PresenceGuard {
    connection: Option<ConnectionHandle>,
}

impl PresenceGuard {
    fn new(connection: ConnectionHandle) -> Self {
        Self {
            connection: Some(connection),
        }
    }
}

impl Drop for PresenceGuard {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.close();
        }
    }
}

// ---------------------------------------------------------------- handshake --

/// Reason a handshake was refused, with the protocol error to send back.
struct HandshakeFailure {
    code: String,
    message: String,
}

impl HandshakeFailure {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    fn event(&self) -> ServerEvent {
        ServerEvent::Error {
            code: self.code.clone(),
            message: self.message.clone(),
        }
    }
}

/// Read the first frame and require it to be a valid `Authenticate` for an
/// existing user.
async fn authenticate(socket: &mut WebSocket, state: &AppState) -> Result<User, HandshakeFailure> {
    let frame = match tokio::time::timeout(HANDSHAKE_TIMEOUT, socket.next()).await {
        Ok(Some(frame)) => frame.map_err(|err| {
            HandshakeFailure::new(
                "websocket_error",
                format!("websocket error during handshake: {err}"),
            )
        })?,
        Ok(None) => {
            return Err(HandshakeFailure::new(
                "closed",
                "connection closed before authentication",
            ))
        }
        Err(_) => {
            return Err(HandshakeFailure::new(
                "handshake_timeout",
                format!(
                    "did not receive Authenticate within {} seconds",
                    HANDSHAKE_TIMEOUT.as_secs()
                ),
            ))
        }
    };

    let WsMessage::Text(text) = frame else {
        return Err(HandshakeFailure::new(
            "invalid_handshake",
            "the first frame must be a text ClientEvent::Authenticate",
        ));
    };

    let event: ClientEvent = match serde_json::from_str(&text) {
        Ok(event) => event,
        Err(err) => {
            return Err(HandshakeFailure::new(
                "invalid_handshake",
                format!("malformed ClientEvent: {err}"),
            ))
        }
    };

    let ClientEvent::Authenticate { token } = event else {
        return Err(HandshakeFailure::new(
            "handshake_required",
            "send ClientEvent::Authenticate before any other event",
        ));
    };

    load_authenticated_user(state, &token)
        .await
        .map_err(|err| HandshakeFailure::new("unauthorized", err))
}

/// Verify a JWT and reload the user it names, rejecting stale identities.
async fn load_authenticated_user(state: &AppState, token: &str) -> Result<User, String> {
    let claims = auth::validate_token(token, &state.config.jwt_secret)
        .map_err(|_| "the supplied token is invalid or expired".to_string())?;

    let user_id = Uuid::parse_str(&claims.sub)
        .map_err(|_| "the token does not reference a valid user".to_string())?;

    db::get_user_by_id(&state.pool, user_id)
        .await
        .map_err(|err| format!("could not load the authenticated user: {err}"))?
        .ok_or_else(|| "the authenticated user no longer exists".to_string())
}

// --------------------------------------------------------------- event routing

/// Route one authenticated client event to at most one server event.
///
/// Returns `None` when the effect is fan-out only (the sender is part of the
/// guild broadcast) or when the connection simply stays open without a reply.
async fn dispatch(state: &AppState, user: &User, event: ClientEvent) -> Option<ServerEvent> {
    match event {
        ClientEvent::Ping { timestamp } => Some(ServerEvent::Pong { timestamp }),
        ClientEvent::Authenticate { .. } => Some(ServerEvent::Error {
            code: "already_authenticated".to_string(),
            message: "this connection is already authenticated".to_string(),
        }),
        ClientEvent::SendMessage {
            channel_id,
            content,
        } => send_message(state, user, channel_id, content).await.err(),
        ClientEvent::SendDirectMessage {
            recipient_id,
            content,
        } => send_direct_message(state, user, recipient_id, content)
            .await
            .err(),
        ClientEvent::TypingStart { channel_id } => {
            start_typing(state, user, channel_id).await.err()
        }
        ClientEvent::JoinGuild { guild_id } => {
            subscribe_gateway_guild(state, user, guild_id).await.err()
        }
        ClientEvent::LeaveGuild { guild_id } => {
            state.hub.unsubscribe_guild(guild_id, user.id);
            None
        }
        ClientEvent::GetChannelHistory { channel_id, limit } => {
            match channel_history(state, user, channel_id, limit).await {
                Ok(messages) => Some(ServerEvent::History { messages }),
                Err(failure) => Some(failure),
            }
        }
        other => Some(ServerEvent::Error {
            code: "unsupported_event".to_string(),
            message: format!(
                "{} is not handled by the WebSocket gateway yet",
                event_name(&other)
            ),
        }),
    }
}

/// Stable name of a client event, used in error messages.
fn event_name(event: &ClientEvent) -> &'static str {
    match event {
        ClientEvent::Authenticate { .. } => "authenticate",
        ClientEvent::SendMessage { .. } => "send_message",
        ClientEvent::SendDirectMessage { .. } => "send_direct_message",
        ClientEvent::CreateGuild { .. } => "create_guild",
        ClientEvent::JoinGuild { .. } => "join_guild",
        ClientEvent::LeaveGuild { .. } => "leave_guild",
        ClientEvent::GetChannelHistory { .. } => "get_channel_history",
        ClientEvent::Ping { .. } => "ping",
        ClientEvent::TypingStart { .. } => "typing_start",
    }
}

#[allow(clippy::result_large_err)]
/// Persist a message and broadcast it to the online members of its guild.
async fn send_message(
    state: &AppState,
    user: &User,
    channel_id: Uuid,
    content: String,
) -> Result<(), ServerEvent> {
    if content.trim().is_empty() {
        return Err(error(
            "invalid_message",
            "message content must not be empty",
        ));
    }

    if content.chars().count() > state.config.max_message_length {
        return Err(error(
            "invalid_message",
            format!(
                "message must be at most {} characters",
                state.config.max_message_length
            ),
        ));
    }

    let (_, guild) = load_guild_channel(state, user, channel_id).await?;

    let message = Message {
        id: Uuid::new_v4(),
        channel_id,
        author_id: user.id,
        content: content.clone(),
        reply_to_id: None,
        attachments: Vec::new(),
        edited_at: None,
        created_at: Utc::now(),
    };

    if let Err(err) = db::insert_message(&state.pool, &message).await {
        return Err(database_error("failed to store the websocket message", err));
    }

    // Fan out to every online guild member, including the sender, so each
    // connection receives exactly one copy and the database stays the source
    // of truth for history.
    let delivered =
        state
            .hub
            .broadcast_to_guild(guild.id, ServerEvent::MessageCreated { message }, None);
    debug!(
        delivered,
        channel_id = %channel_id,
        user_id = %user.id,
        "broadcast websocket message"
    );

    Ok(())
}

#[allow(clippy::result_large_err)]
/// Persist a direct message and deliver it to the recipient and the sender.
///
/// The sender receives an echo so their own thread updates immediately, which
/// mirrors the guild broadcast path. If the recipient has no live connection
/// the message is still stored; it appears in their conversation list when
/// they next connect or load the directory.
async fn send_direct_message(
    state: &AppState,
    user: &User,
    recipient_id: Uuid,
    content: String,
) -> Result<(), ServerEvent> {
    let content = content.trim();

    if content.is_empty() {
        return Err(error(
            "invalid_message",
            "message content must not be empty",
        ));
    }

    if content.chars().count() > state.config.max_message_length {
        return Err(error(
            "invalid_message",
            format!(
                "message must be at most {} characters",
                state.config.max_message_length
            ),
        ));
    }

    if recipient_id == user.id {
        return Err(error(
            "invalid_recipient",
            "you cannot send a direct message to yourself",
        ));
    }

    let recipient = db::get_user_by_id(&state.pool, recipient_id)
        .await
        .map_err(|err| database_error("failed to load the DM recipient", err))?
        .ok_or_else(|| error("not_found", "recipient not found"))?;

    let message = DirectMessage {
        id: Uuid::new_v4(),
        sender_id: user.id,
        recipient_id,
        content: content.to_string(),
        created_at: Utc::now(),
    };

    if let Err(err) = db::insert_direct_message(&state.pool, &message).await {
        return Err(database_error(
            "failed to store the websocket direct message",
            err,
        ));
    }

    // Deliver to the recipient first, then echo to the sender. Both are
    // no-ops when that user has no live connection.
    let delivered = state.hub.send_to(
        recipient.id,
        ServerEvent::DirectMessageCreated {
            message: message.clone(),
        },
    );
    let echoed = state
        .hub
        .send_to(user.id, ServerEvent::DirectMessageCreated { message });

    debug!(
        delivered,
        echoed,
        recipient_id = %recipient_id,
        user_id = %user.id,
        "broadcast websocket direct message"
    );

    Ok(())
}

#[allow(clippy::result_large_err)]
/// Subscribe a connected user to a guild they already belong to.
///
/// The gateway does not re-read the guild list on every connection, so a guild
/// created or joined after the socket opened must be subscribed explicitly.
async fn subscribe_gateway_guild(
    state: &AppState,
    user: &User,
    guild_id: Uuid,
) -> Result<(), ServerEvent> {
    match db::get_guild_member(&state.pool, guild_id, user.id).await {
        Ok(Some(_)) => {
            state.hub.subscribe_guild(guild_id, user.id);
            Ok(())
        }
        Ok(None) => Err(error("not_a_member", "you are not a member of this guild")),
        Err(err) => Err(database_error("failed to load guild membership", err)),
    }
}

#[allow(clippy::result_large_err)]
/// Announce that `user` is typing in `channel`, to the guild's other members.
async fn start_typing(state: &AppState, user: &User, channel_id: Uuid) -> Result<(), ServerEvent> {
    let (_, guild) = load_guild_channel(state, user, channel_id).await?;

    // The typist is excluded: a user does not need to be told that they are
    // typing. Everyone else in the guild sees the indicator.
    state.hub.broadcast_to_guild(
        guild.id,
        ServerEvent::UserTyping {
            user_id: user.id,
            channel_id,
        },
        Some(user.id),
    );

    Ok(())
}

#[allow(clippy::result_large_err)]
/// Return the most recent messages of a channel the user may access.
async fn channel_history(
    state: &AppState,
    user: &User,
    channel_id: Uuid,
    limit: u64,
) -> Result<Vec<Message>, ServerEvent> {
    let (_, _) = load_guild_channel(state, user, channel_id).await?;

    db::list_messages(&state.pool, channel_id, limit.clamp(1, 100))
        .await
        .map_err(|err| database_error("failed to load channel history", err))
}

// ------------------------------------------------------------------ helpers --

#[allow(clippy::result_large_err)]
/// Load a channel and its guild and verify that `user` may access it.
///
/// Missing channels/guilds map to `not_found`, non-members to `forbidden` and
/// DM channels (no guild) to `not_a_guild_channel`.
async fn load_guild_channel(
    state: &AppState,
    user: &User,
    channel_id: Uuid,
) -> Result<(Channel, Guild), ServerEvent> {
    let channel = db::get_channel(&state.pool, channel_id)
        .await
        .map_err(|err| database_error("failed to load the channel", err))?
        .ok_or_else(|| error("not_found", "channel not found"))?;

    let Some(guild_id) = channel.guild_id else {
        return Err(error(
            "not_a_guild_channel",
            "this channel is not a guild channel",
        ));
    };

    let guild = db::get_guild(&state.pool, guild_id)
        .await
        .map_err(|err| database_error("failed to load the guild", err))?
        .ok_or_else(|| error("not_found", "guild not found"))?;

    if let Err(err) = permissions_for_member(&state.pool, &guild, user.id).await {
        return Err(error(err.code(), err.to_string()));
    }

    Ok((channel, guild))
}

/// Build a protocol error event.
fn error(code: impl Into<String>, message: impl Into<String>) -> ServerEvent {
    ServerEvent::Error {
        code: code.into(),
        message: message.into(),
    }
}

/// Log a database failure and return a generic protocol error.
///
/// The underlying detail goes to the server log, not to the client.
fn database_error(context: &str, err: impl std::fmt::Display) -> ServerEvent {
    warn!(error = %err, "{context}");
    error("internal_error", "the server failed to reach the database")
}

/// Write one server event as a text frame.
async fn send_event<S>(sink: &mut S, event: &ServerEvent) -> Result<(), AppError>
where
    S: Sink<WsMessage> + Unpin,
    S::Error: std::fmt::Display,
{
    let text = serde_json::to_string(event).map_err(|err| AppError::WebSocket(err.to_string()))?;
    sink.send(WsMessage::Text(text.into()))
        .await
        .map_err(|err| AppError::WebSocket(err.to_string()))
}

/// The authenticated user with presence set to online in the handshake
/// acknowledgement. Presence itself is tracked by the hub; the stored user row
/// keeps its own offline/online flag for REST consumers.
fn online_user(user: &User) -> User {
    let mut online = user.clone();
    online.status = UserStatus::Online;
    online
}
