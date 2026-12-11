//! Integration tests for direct messages: the REST directory/history/send
//! endpoints and the `send_direct_message` WebSocket event.
//!
//! Each test builds the real router against a private in-memory SQLite
//! database and drives it with HTTP requests and, where noted, live sockets.

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt;
use uuid::Uuid;

use discord_server::config::Config;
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

async fn send_dm(
    harness: &Harness,
    token: &str,
    peer_id: &str,
    content: &str,
) -> (StatusCode, Value) {
    harness
        .request(
            "POST",
            &format!("/api/dms/{peer_id}"),
            Some(token),
            json!({ "content": content }),
        )
        .await
}

async fn dm_history(
    harness: &Harness,
    token: &str,
    peer_id: &str,
    query: &str,
) -> (StatusCode, Value) {
    harness
        .request(
            "GET",
            &format!("/api/dms/{peer_id}{query}"),
            Some(token),
            Value::Null,
        )
        .await
}

async fn dm_directory(harness: &Harness, token: &str, query: &str) -> (StatusCode, Value) {
    harness
        .request(
            "GET",
            &format!("/api/dms/conversations{query}"),
            Some(token),
            Value::Null,
        )
        .await
}

fn uuid(value: &str) -> Uuid {
    Uuid::parse_str(value).expect("valid uuid")
}

// ---------------------------------------------------------------------- tests --

#[tokio::test]
async fn dm_directory_lists_conversations_with_last_message() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;
    let carol = register(&harness, "carol").await;

    let alice_token = alice["token"].as_str().unwrap();
    let bob_id = bob["user"]["id"].as_str().unwrap();
    let carol_id = carol["user"]["id"].as_str().unwrap();

    let (status, first) = send_dm(&harness, alice_token, bob_id, "first to bob").await;
    assert_eq!(status, StatusCode::CREATED, "body: {first}");

    let (status, _) = send_dm(&harness, alice_token, carol_id, "only with carol").await;
    assert_eq!(status, StatusCode::CREATED);

    // A newer message from the other side moves bob's conversation to the top
    // and becomes the preview.
    let (status, second) = send_dm(
        &harness,
        bob["token"].as_str().unwrap(),
        alice["user"]["id"].as_str().unwrap(),
        "second to alice",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {second}");

    let (status, directory) = dm_directory(&harness, alice_token, "").await;
    assert_eq!(status, StatusCode::OK, "body: {directory}");

    let conversations = directory["conversations"]
        .as_array()
        .expect("conversations should be an array");
    assert_eq!(conversations.len(), 2, "body: {directory}");

    let bob_conversation = conversations
        .iter()
        .find(|conversation| conversation["peer"]["id"] == json!(bob_id))
        .expect("bob should have a conversation");
    assert_eq!(
        bob_conversation["last_message"]["content"],
        "second to alice"
    );
    assert_eq!(bob_conversation["last_message"]["sender_id"], json!(bob_id));
    assert_eq!(
        bob_conversation["last_message"]["recipient_id"],
        json!(alice["user"]["id"])
    );

    let carol_conversation = conversations
        .iter()
        .find(|conversation| conversation["peer"]["id"] == json!(carol_id))
        .expect("carol should have a conversation");
    assert_eq!(
        carol_conversation["last_message"]["content"],
        "only with carol"
    );

    // A user with no history at all has no conversations.
    let dave = register(&harness, "dave").await;
    let (status, directory) = dm_directory(&harness, dave["token"].as_str().unwrap(), "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(directory["conversations"]
        .as_array()
        .expect("conversations should be an array")
        .is_empty());
}

#[tokio::test]
async fn dm_directory_search_finds_users_by_username_and_display_name() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;

    // Give bob a display name that differs from his username.
    let (status, body) = harness
        .request(
            "POST",
            "/api/auth/register",
            None,
            json!({
                "username": "bobby",
                "email": "bobby@example.com",
                "password": "password123",
                "display_name": "Bob Builder",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    let bob = body;

    let alice_token = alice["token"].as_str().unwrap();
    let bob_id = bob["user"]["id"].as_str().unwrap();

    // Username match.
    let (status, directory) = dm_directory(&harness, alice_token, "?query=bob").await;
    assert_eq!(status, StatusCode::OK, "body: {directory}");
    let users = directory["users"]
        .as_array()
        .expect("users should be an array");
    assert!(
        users.iter().any(|user| user["id"] == json!(bob_id)),
        "body: {directory}"
    );
    assert!(
        !users
            .iter()
            .any(|user| user["id"] == json!(alice["user"]["id"])),
        "the caller should not be offered as a DM target: {directory}"
    );

    // Display-name match, and the conversations array is still present.
    let (status, directory) = dm_directory(&harness, alice_token, "?query=builder").await;
    assert_eq!(status, StatusCode::OK, "body: {directory}");
    assert!(directory["users"]
        .as_array()
        .expect("users should be an array")
        .iter()
        .any(|user| user["id"] == json!(bob_id)));

    // No matches yields an empty user list, not an error.
    let (status, directory) = dm_directory(&harness, alice_token, "?query=does-not-exist").await;
    assert_eq!(status, StatusCode::OK);
    assert!(directory["users"]
        .as_array()
        .expect("users should be an array")
        .is_empty());
    assert!(directory["conversations"]
        .as_array()
        .expect("conversations should be an array")
        .is_empty());

    // A query without any history still returns matches.
    let (status, _) = send_dm(&harness, alice_token, bob_id, "hello").await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, directory) = dm_directory(&harness, alice_token, "?query=bob").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(directory["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(directory["conversations"][0]["peer"]["id"], json!(bob_id));
}

#[tokio::test]
async fn dm_history_is_ordered_and_pages_backwards() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let alice_token = alice["token"].as_str().unwrap();
    let bob_id = bob["user"]["id"].as_str().unwrap();
    let alice_id = alice["user"]["id"].as_str().unwrap();

    for index in 0..3 {
        let (status, body) =
            send_dm(&harness, alice_token, bob_id, &format!("message {index}")).await;
        assert_eq!(status, StatusCode::CREATED, "body: {body}");
    }

    let (status, page) = dm_history(&harness, alice_token, bob_id, "?limit=2").await;
    assert_eq!(status, StatusCode::OK, "body: {page}");
    let page = page.as_array().expect("history should be an array");
    assert_eq!(page.len(), 2);
    assert_eq!(page[0]["content"], "message 1");
    assert_eq!(page[1]["content"], "message 2");

    // `before` the oldest message of the page returns the older one.
    let cursor = page[0]["id"].as_str().unwrap();
    let (status, older) = dm_history(
        &harness,
        alice_token,
        bob_id,
        &format!("?limit=2&before={cursor}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {older}");
    let older = older.as_array().expect("history should be an array");
    assert_eq!(older.len(), 1);
    assert_eq!(older[0]["content"], "message 0");

    // The recipient sees the same conversation, in the same order.
    let (status, received) = dm_history(
        &harness,
        bob["token"].as_str().unwrap(),
        alice_id,
        "?limit=10",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {received}");
    let received = received.as_array().expect("history should be an array");
    let contents: Vec<&str> = received
        .iter()
        .map(|message| message["content"].as_str().unwrap())
        .collect();
    assert_eq!(contents, vec!["message 0", "message 1", "message 2"]);

    // A timestamp cursor is accepted as well.
    let (status, by_time) = dm_history(
        &harness,
        alice_token,
        bob_id,
        &format!(
            "?limit=1&before={}",
            page[0]["created_at"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {by_time}");
    let by_time = by_time.as_array().expect("history should be an array");
    assert_eq!(by_time.len(), 1);
    assert_eq!(by_time[0]["content"], "message 0");

    // A malformed cursor is a client error, not a server error.
    let (status, body) = dm_history(&harness, alice_token, bob_id, "?before=not-a-cursor").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");
}

#[tokio::test]
async fn dm_send_validates_the_recipient_and_content() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let alice_token = alice["token"].as_str().unwrap();
    let bob_id = bob["user"]["id"].as_str().unwrap();
    let alice_id = alice["user"]["id"].as_str().unwrap();

    // Unknown peer.
    let (status, body) = send_dm(
        &harness,
        alice_token,
        "00000000-0000-0000-0000-000000000000",
        "nope",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");

    // Self-DM is rejected before any insert.
    let (status, body) = send_dm(&harness, alice_token, alice_id, "nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // Blank content is rejected.
    for content in ["", "   ", "\n\t"] {
        let (status, body) = send_dm(&harness, alice_token, bob_id, content).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "content {content:?}: {body}"
        );
    }

    // Oversized content is rejected.
    let too_long = "x".repeat(2_001);
    let (status, body) = send_dm(&harness, alice_token, bob_id, &too_long).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // A valid message is persisted with the right parties.
    let (status, message) = send_dm(&harness, alice_token, bob_id, "hello direct").await;
    assert_eq!(status, StatusCode::CREATED, "body: {message}");
    assert_eq!(message["sender_id"], json!(alice_id));
    assert_eq!(message["recipient_id"], json!(bob_id));
    assert_eq!(message["content"], "hello direct");
    assert!(message["created_at"].is_string());

    // It is readable by both sides and shows up in the directory.
    let (status, history) =
        dm_history(&harness, bob["token"].as_str().unwrap(), alice_id, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(history[0]["content"], "hello direct");

    let (status, directory) = dm_directory(&harness, bob["token"].as_str().unwrap(), "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(directory["conversations"][0]["peer"]["id"], json!(alice_id));
    assert_eq!(
        directory["conversations"][0]["last_message"]["content"],
        "hello direct"
    );
}

#[tokio::test]
async fn dm_endpoints_require_authentication() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let bob_id = bob["user"]["id"].as_str().unwrap();

    let (status, body) = harness
        .request("GET", "/api/dms/conversations", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    let (status, body) = harness
        .request("GET", &format!("/api/dms/{bob_id}"), None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    let (status, body) = send_dm(&harness, "", bob_id, "nope").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    // A malformed token is rejected too.
    let (status, body) = harness
        .request(
            "GET",
            "/api/dms/conversations",
            Some("not-a-jwt"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    // The registered user's own token works.
    let (status, body) = dm_directory(&harness, alice["token"].as_str().unwrap(), "").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
}

#[tokio::test]
async fn ws_send_direct_message_delivers_to_recipient_and_persists() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let alice_id = alice["user"]["id"].as_str().unwrap().to_string();
    let bob_id = bob["user"]["id"].as_str().unwrap().to_string();

    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;

    alice_client
        .send(&ClientEvent::SendDirectMessage {
            recipient_id: uuid(&bob_id),
            content: "hi bob over ws".to_string(),
        })
        .await;

    // The sender gets an echo so their thread updates immediately.
    match alice_client.next().await {
        ServerEvent::DirectMessageCreated { message } => {
            assert_eq!(message.content, "hi bob over ws");
            assert_eq!(message.sender_id, uuid(&alice_id));
            assert_eq!(message.recipient_id, uuid(&bob_id));
        }
        other => panic!("expected the sender echo, got {other:?}"),
    }

    // ...and the recipient receives it too.
    match bob_client.next().await {
        ServerEvent::DirectMessageCreated { message } => {
            assert_eq!(message.content, "hi bob over ws");
            assert_eq!(message.sender_id, uuid(&alice_id));
            assert_eq!(message.recipient_id, uuid(&bob_id));
        }
        other => panic!("expected the recipient delivery, got {other:?}"),
    }

    // The message is persisted and readable over REST by both parties.
    let (status, history) = harness
        .request(
            "GET",
            &format!("/api/dms/{alice_id}"),
            Some(bob["token"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {history}");
    let history = history.as_array().expect("history should be an array");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["content"], "hi bob over ws");

    // The directory shows the conversation for both users.
    let (status, directory) = harness
        .request(
            "GET",
            "/api/dms/conversations",
            Some(alice["token"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {directory}");
    let conversations = directory["conversations"].as_array().expect("array");
    assert_eq!(conversations.len(), 1);
    assert_eq!(conversations[0]["peer"]["id"], json!(bob_id));
    assert_eq!(
        conversations[0]["last_message"]["content"],
        "hi bob over ws"
    );
}

#[tokio::test]
async fn ws_send_direct_message_rejects_self_unknown_and_blank() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let alice_id = uuid(alice["user"]["id"].as_str().unwrap());
    let bob_id = uuid(bob["user"]["id"].as_str().unwrap());
    let mut client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;

    // Self-DM.
    client
        .send(&ClientEvent::SendDirectMessage {
            recipient_id: alice_id,
            content: "self".to_string(),
        })
        .await;
    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "invalid_recipient"),
        other => panic!("expected invalid_recipient, got {other:?}"),
    }

    // Unknown recipient.
    client
        .send(&ClientEvent::SendDirectMessage {
            recipient_id: Uuid::new_v4(),
            content: "ghost".to_string(),
        })
        .await;
    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "not_found"),
        other => panic!("expected not_found, got {other:?}"),
    }

    // Blank content.
    client
        .send(&ClientEvent::SendDirectMessage {
            recipient_id: bob_id,
            content: "   ".to_string(),
        })
        .await;
    match client.next().await {
        ServerEvent::Error { code, .. } => assert_eq!(code, "invalid_message"),
        other => panic!("expected invalid_message, got {other:?}"),
    }

    // The recipient never saw anything and nothing was stored.
    let (status, history) = harness
        .request(
            "GET",
            &format!("/api/dms/{alice_id}"),
            Some(bob["token"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(history.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn ws_dm_to_an_offline_recipient_still_persists() {
    let harness = Harness::start().await;
    let alice = register(&harness, "alice").await;
    let bob = register(&harness, "bob").await;

    let alice_id = alice["user"]["id"].as_str().unwrap().to_string();
    let bob_id = bob["user"]["id"].as_str().unwrap().to_string();

    // Bob never opens a socket, so he cannot receive the live event; the
    // message must still be persisted for his later history/directory read.
    let mut alice_client = connect_authenticated(&harness, alice["token"].as_str().unwrap()).await;
    alice_client
        .send(&ClientEvent::SendDirectMessage {
            recipient_id: uuid(&bob_id),
            content: "delivered later".to_string(),
        })
        .await;

    match alice_client.next().await {
        ServerEvent::DirectMessageCreated { message } => {
            assert_eq!(message.content, "delivered later");
        }
        other => panic!("expected the sender echo, got {other:?}"),
    }

    let (status, history) = harness
        .request(
            "GET",
            &format!("/api/dms/{alice_id}"),
            Some(bob["token"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {history}");
    assert_eq!(history.as_array().unwrap().len(), 1);

    // Bob's directory includes alice once he reconnects and refreshes it.
    let (status, directory) = harness
        .request(
            "GET",
            "/api/dms/conversations",
            Some(bob["token"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {directory}");
    assert_eq!(directory["conversations"][0]["peer"]["id"], json!(alice_id));

    // And a live connection from bob receives future messages normally.
    let mut bob_client = connect_authenticated(&harness, bob["token"].as_str().unwrap()).await;
    alice_client
        .send(&ClientEvent::SendDirectMessage {
            recipient_id: uuid(&bob_id),
            content: "now live".to_string(),
        })
        .await;

    // Drain alice's echo.
    match alice_client.next().await {
        ServerEvent::DirectMessageCreated { .. } => {}
        other => panic!("expected alice echo, got {other:?}"),
    }

    match bob_client.next().await {
        ServerEvent::DirectMessageCreated { message } => {
            assert_eq!(message.content, "now live");
        }
        other => panic!("expected bob delivery, got {other:?}"),
    }
}
