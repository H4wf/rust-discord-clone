//! End-to-end WebSocket gateway tests.
//!
//! Each test starts the real router on an ephemeral loopback port with its own
//! in-memory SQLite database and drives it with a WebSocket client, so the
//! upgrade, the handshake, the protocol router and the connection hub are
//! exercised together. REST calls go through the same router via `oneshot`.

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt;
use uuid::Uuid;

use discord_server::config::Config;
use discord_shared::models::UserStatus;
use discord_shared::protocol::{ClientEvent, ServerEvent};

/// A live WebSocket connection to the test server.
type WsSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Client {
    socket: WsSocket,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        let (socket, response) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .expect("websocket upgrade should succeed");
        assert!(
            response.status() == StatusCode::SWITCHING_PROTOCOLS,
            "unexpected handshake status: {}",
            response.status()
        );
        Self { socket }
    }

    async fn send(&mut self, event: &ClientEvent) {
        let text = serde_json::to_string(event).expect("serialize client event");
        self.socket
            .send(Message::Text(text))
            .await
            .expect("send event");
    }

    /// The next text frame as a [`ServerEvent`], skipping protocol-level frames.
    async fn next(&mut self) -> ServerEvent {
        match tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match self.socket.next().await {
                    Some(Ok(Message::Text(text))) => {
                        return serde_json::from_str::<ServerEvent>(&text).unwrap_or_else(|err| {
                            panic!("invalid ServerEvent frame {text}: {err}")
                        });
                    }
                    Some(Ok(Message::Close(_))) => {
                        panic!("server closed the connection unexpectedly")
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(err)) => panic!("websocket error: {err}"),
                    None => panic!("websocket stream ended"),
                }
            }
        })
        .await
        {
            Ok(event) => event,
            Err(_) => panic!("timed out waiting for a server event"),
        }
    }

    /// Assert that no text frame arrives within `duration`.
    async fn expect_silence(&mut self, duration: Duration) {
        let deadline = tokio::time::Instant::now() + duration;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, self.socket.next()).await {
                Err(_) => return,
                Ok(Some(Ok(Message::Text(text)))) => panic!("unexpected event: {text}"),
                Ok(Some(Ok(Message::Close(_)))) => {
                    panic!("server closed the connection unexpectedly")
                }
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(err))) => panic!("websocket error: {err}"),
                Ok(None) => panic!("websocket stream ended unexpectedly"),
            }
        }
    }

    /// Assert that the server closed the connection.
    async fn expect_close(&mut self) {
        match tokio::time::timeout(Duration::from_secs(5), self.socket.next()).await {
            Ok(Some(Ok(Message::Close(_)))) => {}
            Ok(Some(Ok(_))) => panic!("expected the connection to be closed"),
            Ok(Some(Err(err))) => panic!("websocket error: {err}"),
            Ok(None) => {}
            Err(_) => panic!("server did not close the connection"),
        }
    }
}

/// The authenticated connection: completes the handshake and waits for the
/// acknowledgement.
async fn connect_authenticated(harness: &Harness, token: &str) -> Client {
    let mut client = Client::connect(harness.addr).await;
    client
        .send(&ClientEvent::Authenticate {
            token: token.to_string(),
        })
        .await;

    match client.next().await {
        ServerEvent::Authenticated { .. } => client,
        other => panic!("expected authenticated, got {other:?}"),
    }
}

// ------------------------------------------------------------------ harness --

struct Harness {
    app: Router,
    addr: SocketAddr,
}

impl Harness {
    async fn start() -> Self {
        let pool = discord_server::db::connect("sqlite::memory:")
            .await
            .expect("in-memory database should start");

        let config = Config {
            database_url: "sqlite::memory:".to_string(),
            bind_addr: "127.0.0.1:0".parse().expect("valid socket address"),
            max_message_length: 2_000,
            history_limit: 50,
            jwt_secret: "test-secret".to_string(),
            jwt_ttl_secs: 3_600,
        };

        let app = discord_server::build_app(pool, config);
        let server_app = app.clone();

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("ephemeral listen address");
        let addr = listener.local_addr().expect("local address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, server_app).await;
        });

        Self { app, addr }
    }

    /// Send a JSON request through the router and decode the body.
    async fn request(
        &self,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        if !body.is_null() {
            builder = builder.header("content-type", "application/json");
        }

        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };

        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).expect("valid request"))
            .await
            .expect("request should complete");

        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("response body should be readable");

        if bytes.is_empty() {
            (status, Value::Null)
        } else {
            let value = serde_json::from_slice(&bytes).expect("response should be JSON");
            (status, value)
        }
    }
}

// -------------------------------------------------------------------- helpers --

async fn register(harness: &Harness, username: &str) -> Value {
    let (status, body) = harness
        .request(
            "POST",
            "/api/auth/register",
            None,
            json!({
                "username": username,
                "email": format!("{username}@example.com"),
                "password": "password123",
            }),
        )
        .await;

    assert_eq!(
        status,
        StatusCode::CREATED,
        "registering {username}: {body}"
    );
    body
}

async fn create_guild(harness: &Harness, token: &str, name: &str) -> String {
    let (status, body) = harness
        .request("POST", "/api/guilds", Some(token), json!({ "name": name }))
        .await;

    assert_eq!(
        status,
        StatusCode::CREATED,
        "creating guild '{name}': {body}"
    );
    body["id"]
        .as_str()
        .expect("guild response should include an id")
        .to_string()
}

/// The id of the first channel of a guild (the default `#general` channel
/// created alongside the guild).
async fn first_channel(harness: &Harness, token: &str, guild_id: &str) -> String {
    let (status, body) = harness
        .request(
            "GET",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(token),
            Value::Null,
        )
        .await;

    assert_eq!(status, StatusCode::OK, "listing channels: {body}");
    body.as_array()
        .expect("channels should be an array")
        .first()
        .expect("guild should have at least one channel")["id"]
        .as_str()
        .expect("channel should have an id")
        .to_string()
}

async fn join_guild(harness: &Harness, token: &str, guild_id: &str) {
    let (status, body) = harness
        .request(
            "POST",
            &format!("/api/guilds/{guild_id}/join"),
            Some(token),
            Value::Null,
        )
        .await;

    assert_eq!(status, StatusCode::OK, "joining guild: {body}");
}

/// Read until the socket has been quiet for `duration`, discarding presence
/// announcements and panicking on any other event.
async fn drain_presence(client: &mut Client, duration: Duration) {
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, client.next()).await {
            Ok(ServerEvent::PresenceUpdate { .. }) => continue,
            Ok(other) => panic!("unexpected event: {other:?}"),
            Err(_) => return,
        }
    }
}

async fn history(harness: &Harness, token: &str, channel_id: &str) -> Vec<Value> {
    let (status, body) = harness
        .request(
            "GET",
            &format!("/api/channels/{channel_id}/messages"),
            Some(token),
            Value::Null,
        )
        .await;

    assert_eq!(status, StatusCode::OK, "loading history: {body}");
    body.as_array().expect("history should be an array").clone()
}

fn uuid(value: &str) -> Uuid {
    Uuid::parse_str(value).expect("valid uuid")
}

// --------------------------------------------------------------------- tests --

#[tokio::test]
async fn ws_handshake_requires_authentication_first() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let token = alice["token"].as_str().expect("token").to_string();

    // A real event before the handshake is refused with a clear error, then
    // the socket is closed.
    let mut client = Client::connect(harness.addr).await;
    client
        .send(&ClientEvent::Ping {
            timestamp: Utc::now(),
        })
        .await;

    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "handshake_required"),
        other => panic!("expected a handshake error, got {other:?}"),
    }
    client.expect_close().await;

    // A malformed first frame is rejected too.
    let mut client = Client::connect(harness.addr).await;
    client
        .socket
        .send(Message::Text("not json".to_string()))
        .await
        .unwrap();
    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "invalid_handshake"),
        other => panic!("expected a handshake error, got {other:?}"),
    }
    client.expect_close().await;

    // An invalid token is refused instead of being silently accepted.
    let mut client = Client::connect(harness.addr).await;
    client
        .send(&ClientEvent::Authenticate {
            token: "not-a-jwt".to_string(),
        })
        .await;

    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "unauthorized"),
        other => panic!("expected an authentication error, got {other:?}"),
    }
    client.expect_close().await;

    // A valid token works, so the rejections above are not over-eager.
    let mut client = connect_authenticated(&harness, &token).await;
    client
        .send(&ClientEvent::Authenticate {
            token: token.clone(),
        })
        .await;
    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "already_authenticated"),
        other => panic!("expected an already_authenticated error, got {other:?}"),
    }
}

#[tokio::test]
async fn ws_authenticates_and_acknowledges_ping() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let token = alice["token"].as_str().expect("token").to_string();
    let user_id = alice["user"]["id"].as_str().expect("user id").to_string();

    let mut client = Client::connect(harness.addr).await;
    client
        .send(&ClientEvent::Authenticate {
            token: token.clone(),
        })
        .await;

    match client.next().await {
        ServerEvent::Authenticated { user } => {
            assert_eq!(user.id.to_string(), user_id);
            assert_eq!(user.username, "alice");
            assert_eq!(user.status, UserStatus::Online, "a live socket is online");
        }
        other => panic!("expected authenticated, got {other:?}"),
    }

    let timestamp = Utc::now();
    client.send(&ClientEvent::Ping { timestamp }).await;

    match client.next().await {
        ServerEvent::Pong { timestamp: echoed } => {
            assert_eq!(echoed, timestamp, "pong should echo the client timestamp")
        }
        other => panic!("expected pong, got {other:?}"),
    }
}

#[tokio::test]
async fn ws_delivers_messages_between_guild_members() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let guild_id = create_guild(&harness, alice["token"].as_str().unwrap(), "Live").await;
    let channel_id = first_channel(&harness, alice["token"].as_str().unwrap(), &guild_id).await;
    join_guild(&harness, bob["token"].as_str().unwrap(), &guild_id).await;

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;

    // bob's connection announces his presence to alice (his only guild member).
    match alice_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Online,
        } => assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap())),
        other => panic!("expected bob's presence, got {other:?}"),
    }

    alice_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_id),
            content: "hello from alice".to_string(),
        })
        .await;

    // The sender receives the broadcast copy.
    match alice_client.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "hello from alice");
            assert_eq!(message.channel_id, uuid(&channel_id));
            assert_eq!(
                message.author_id,
                uuid(alice["user"]["id"].as_str().unwrap())
            );
        }
        other => panic!("expected alice's own message, got {other:?}"),
    }

    // ...and so does every other online guild member.
    match bob_client.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "hello from alice");
            assert_eq!(message.channel_id, uuid(&channel_id));
            assert_eq!(
                message.author_id,
                uuid(alice["user"]["id"].as_str().unwrap())
            );
        }
        other => panic!("expected bob to receive the message, got {other:?}"),
    }

    // The message was persisted and is readable over REST.
    let stored = history(&harness, bob["token"].as_str().unwrap(), &channel_id).await;
    assert_eq!(stored.len(), 1, "body: {stored:?}");
    assert_eq!(stored[0]["content"], "hello from alice");
    assert_eq!(stored[0]["author_id"], alice["user"]["id"]);
}

#[tokio::test]
async fn ws_rejects_non_members_and_unknown_channels() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let carol = register(&harness, "carol").await;

    let guild_id = create_guild(&harness, alice["token"].as_str().unwrap(), "Guarded").await;
    let channel_id = first_channel(&harness, alice["token"].as_str().unwrap(), &guild_id).await;

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let mut carol_client = connect_authenticated(&harness, carol["token"].as_str().unwrap()).await;

    // carol is not a member of the guild, so neither of them receives the
    // other's presence.
    carol_client
        .expect_silence(Duration::from_millis(200))
        .await;

    carol_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_id),
            content: "not allowed".to_string(),
        })
        .await;
    match carol_client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "forbidden"),
        other => panic!("expected a forbidden error, got {other:?}"),
    }

    carol_client
        .send(&ClientEvent::SendMessage {
            channel_id: Uuid::new_v4(),
            content: "nope".to_string(),
        })
        .await;
    match carol_client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "not_found"),
        other => panic!("expected a not_found error, got {other:?}"),
    }

    // Rejected messages must not be persisted.
    let stored = history(&harness, alice["token"].as_str().unwrap(), &channel_id).await;
    assert!(
        stored.is_empty(),
        "rejected messages must not be stored: {stored:?}"
    );

    // The guild member is unaffected and can post.
    alice_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_id),
            content: "allowed".to_string(),
        })
        .await;
    assert!(matches!(
        alice_client.next().await,
        ServerEvent::MessageCreated { .. }
    ));

    // carol must not see the member's message either.
    carol_client
        .expect_silence(Duration::from_millis(300))
        .await;

    let stored = history(&harness, alice["token"].as_str().unwrap(), &channel_id).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0]["content"], "allowed");
}

#[tokio::test]
async fn ws_presence_announces_connect_and_disconnect() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;
    let carol = register(&harness, "carol").await;

    let guild_id = create_guild(&harness, alice["token"].as_str().unwrap(), "Presence").await;
    join_guild(&harness, bob["token"].as_str().unwrap(), &guild_id).await;

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;
    let mut carol_client = connect_authenticated(&harness, carol["token"].as_str().unwrap()).await;

    // bob joins the guild, so his online status reaches alice.
    match alice_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Online,
        } => assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap())),
        other => panic!("expected bob to come online, got {other:?}"),
    }

    // carol is not a member and must not see presence at all.
    carol_client
        .expect_silence(Duration::from_millis(300))
        .await;

    // Dropping the socket closes the connection and announces the offline
    // status to the remaining guild members.
    drop(bob_client);

    match alice_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Offline,
        } => assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap())),
        other => panic!("expected bob to go offline, got {other:?}"),
    }

    carol_client
        .expect_silence(Duration::from_millis(300))
        .await;

    // The offline event is one-shot: nothing further is pending for alice.
    alice_client
        .expect_silence(Duration::from_millis(200))
        .await;

    // bob's connection is really gone, so a late event cannot be delivered.
    drop(alice_client);
    drop(carol_client);
}

#[tokio::test]
async fn ws_presence_survives_second_tab() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let guild_id = create_guild(&harness, alice["token"].as_str().unwrap(), "Tabs").await;
    join_guild(&harness, bob["token"].as_str().unwrap(), &guild_id).await;

    let token = alice["token"].as_str().unwrap();
    let alice_id = uuid(alice["user"]["id"].as_str().unwrap());
    let channel_id = first_channel(&harness, token, &guild_id).await;

    // Two sockets for the same user: two tabs, one online presence.
    let tab_a = connect_authenticated(&harness, token).await;
    let mut tab_b = connect_authenticated(&harness, token).await;
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;

    // Drain presence announcements queued for both connections so the
    // assertions below only have to wait for the message.
    drain_presence(&mut tab_b, Duration::from_millis(150)).await;
    drain_presence(&mut bob_client, Duration::from_millis(150)).await;

    // Closing one tab must not announce the user as offline while the other
    // tab is still connected.
    drop(tab_a);
    bob_client.expect_silence(Duration::from_millis(300)).await;

    // The remaining tab still works, and its messages reach the guild.
    tab_b
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_id),
            content: "from tab b".to_string(),
        })
        .await;

    match tab_b.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "from tab b");
        }
        other => panic!("expected tab b to receive its own message, got {other:?}"),
    }
    match bob_client.next().await {
        ServerEvent::MessageCreated { .. } => {}
        other => panic!("expected bob to receive the message, got {other:?}"),
    }

    // Closing the last tab announces the offline status to the guild.
    drop(tab_b);
    match bob_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Offline,
        } => assert_eq!(user_id, alice_id),
        other => panic!("expected alice to go offline, got {other:?}"),
    }

    // And the offline announcement is one-shot.
    bob_client.expect_silence(Duration::from_millis(200)).await;
}

#[tokio::test]
async fn ws_typing_is_broadcast_only_to_guild_members() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;
    let carol = register(&harness, "carol").await;

    let guild_id = create_guild(&harness, alice["token"].as_str().unwrap(), "Typing").await;
    let channel_id = first_channel(&harness, alice["token"].as_str().unwrap(), &guild_id).await;
    join_guild(&harness, bob["token"].as_str().unwrap(), &guild_id).await;

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;
    let mut carol_client = connect_authenticated(&harness, carol["token"].as_str().unwrap()).await;

    // bob's connection is the only presence alice should receive.
    match alice_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Online,
        } => assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap())),
        other => panic!("expected bob's presence, got {other:?}"),
    }

    bob_client
        .send(&ClientEvent::TypingStart {
            channel_id: uuid(&channel_id),
        })
        .await;

    match alice_client.next().await {
        ServerEvent::UserTyping {
            user_id,
            channel_id: seen,
        } => {
            assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap()));
            assert_eq!(seen, uuid(&channel_id));
        }
        other => panic!("expected user_typing, got {other:?}"),
    }

    // A non-member must not see the typing indicator.
    carol_client
        .expect_silence(Duration::from_millis(300))
        .await;

    // And the guild member can still talk normally afterwards.
    alice_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_id),
            content: "still here".to_string(),
        })
        .await;
    assert!(matches!(
        bob_client.next().await,
        ServerEvent::MessageCreated { .. }
    ));
}

#[tokio::test]
async fn ws_messages_stay_within_their_guild() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;
    let carol = register(&harness, "carol").await;

    // alice and bob share guild A; bob and carol share guild B.
    let guild_a = create_guild(&harness, alice["token"].as_str().unwrap(), "A").await;
    let channel_a = first_channel(&harness, alice["token"].as_str().unwrap(), &guild_a).await;
    join_guild(&harness, bob["token"].as_str().unwrap(), &guild_a).await;

    let guild_b = create_guild(&harness, bob["token"].as_str().unwrap(), "B").await;
    let channel_b = first_channel(&harness, bob["token"].as_str().unwrap(), &guild_b).await;
    join_guild(&harness, carol["token"].as_str().unwrap(), &guild_b).await;

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;
    let mut carol_client = connect_authenticated(&harness, carol["token"].as_str().unwrap()).await;

    // bob joining guild A announces him to alice; joining guild B later
    // announces carol to bob.
    match alice_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Online,
        } => assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap())),
        other => panic!("expected bob's presence in guild A, got {other:?}"),
    }
    match bob_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Online,
        } => assert_eq!(user_id, uuid(carol["user"]["id"].as_str().unwrap())),
        other => panic!("expected carol's presence in guild B, got {other:?}"),
    }
    carol_client
        .expect_silence(Duration::from_millis(200))
        .await;

    // bob posts in guild A: alice (member) receives it, carol (guild B only)
    // must not.
    bob_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_a),
            content: "only for A".to_string(),
        })
        .await;

    match alice_client.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "only for A");
            assert_eq!(message.channel_id, uuid(&channel_a));
        }
        other => panic!("expected alice to receive the guild A message, got {other:?}"),
    }

    carol_client
        .expect_silence(Duration::from_millis(300))
        .await;

    // bob is a member of both guilds, so he sees the guild A message too.
    match bob_client.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "only for A");
            assert_eq!(message.channel_id, uuid(&channel_a));
        }
        other => panic!("expected bob to receive the guild A message, got {other:?}"),
    }

    // The same holds in reverse for guild B.
    alice_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_b),
            content: "not allowed here".to_string(),
        })
        .await;
    // alice is not a member of guild B, so she gets a rejection rather than a
    // broadcast.
    match alice_client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "forbidden"),
        other => panic!("expected alice to be forbidden from guild B, got {other:?}"),
    }

    // bob, a member of both guilds, receives guild B messages.
    bob_client
        .send(&ClientEvent::SendMessage {
            channel_id: uuid(&channel_b),
            content: "only for B".to_string(),
        })
        .await;
    match bob_client.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "only for B");
            assert_eq!(message.channel_id, uuid(&channel_b));
        }
        other => panic!("expected bob to receive the guild B message, got {other:?}"),
    }

    match carol_client.next().await {
        ServerEvent::MessageCreated { message } => {
            assert_eq!(message.content, "only for B");
            assert_eq!(message.channel_id, uuid(&channel_b));
        }
        other => panic!("expected carol to receive the guild B message, got {other:?}"),
    }
}

#[tokio::test]
async fn ws_history_returns_channel_messages() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let guild_id = create_guild(&harness, alice["token"].as_str().unwrap(), "History").await;
    let channel_id = first_channel(&harness, alice["token"].as_str().unwrap(), &guild_id).await;
    join_guild(&harness, bob["token"].as_str().unwrap(), &guild_id).await;

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;

    // Drain bob's presence announcement before asking for history.
    match alice_client.next().await {
        ServerEvent::PresenceUpdate {
            user_id,
            status: UserStatus::Online,
        } => assert_eq!(user_id, uuid(bob["user"]["id"].as_str().unwrap())),
        other => panic!("expected bob's presence, got {other:?}"),
    }

    for content in ["first", "second"] {
        alice_client
            .send(&ClientEvent::SendMessage {
                channel_id: uuid(&channel_id),
                content: content.to_string(),
            })
            .await;
        assert!(matches!(
            alice_client.next().await,
            ServerEvent::MessageCreated { .. }
        ));
    }

    // bob is a guild member, so he received both messages before asking for
    // history; drain them so the next event is the history response.
    for expected in ["first", "second"] {
        match bob_client.next().await {
            ServerEvent::MessageCreated { message } => assert_eq!(message.content, expected),
            other => panic!("expected bob to receive {expected}, got {other:?}"),
        }
    }

    bob_client
        .send(&ClientEvent::GetChannelHistory {
            channel_id: uuid(&channel_id),
            limit: 1,
        })
        .await;

    match bob_client.next().await {
        ServerEvent::History { messages } => {
            assert_eq!(messages.len(), 1, "limit=1 should return one message");
            assert_eq!(messages[0].content, "second");
        }
        other => panic!("expected history, got {other:?}"),
    }

    bob_client
        .send(&ClientEvent::GetChannelHistory {
            channel_id: uuid(&channel_id),
            limit: 10,
        })
        .await;

    match bob_client.next().await {
        ServerEvent::History { messages } => assert_eq!(messages.len(), 2),
        other => panic!("expected history, got {other:?}"),
    }

    // Non-members get an error instead of history.
    let dave = register(&harness, "dave").await;
    let mut dave_client = connect_authenticated(&harness, dave["token"].as_str().unwrap()).await;
    dave_client
        .send(&ClientEvent::GetChannelHistory {
            channel_id: uuid(&channel_id),
            limit: 10,
        })
        .await;
    match dave_client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "forbidden"),
        other => panic!("expected a forbidden error, got {other:?}"),
    }
}
