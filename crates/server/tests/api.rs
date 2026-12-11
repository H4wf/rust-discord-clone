//! Integration tests for the authentication and REST API.
//!
//! Each test builds the real router against a private in-memory SQLite
//! database, so the suite exercises migrations, auth, permissions and the
//! repository together without any network listener.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use discord_server::auth::{encode_token, validate_token, Claims};
use discord_server::config::Config;

/// A running router with an isolated in-memory database.
struct TestServer {
    app: Router,
    pool: sqlx::SqlitePool,
}

impl TestServer {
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

        Self {
            app: discord_server::build_app(pool.clone(), config),
            pool,
        }
    }

    /// Send a JSON request with an optional bearer token and decode the body.
    async fn send(
        &self,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");

        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }

        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };

        self.send_raw(builder.body(body).expect("valid request"))
            .await
    }

    /// Send a request with a raw `Authorization` header value.
    async fn send_with_auth(
        &self,
        method: &str,
        uri: &str,
        authorization: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");

        if let Some(authorization) = authorization {
            builder = builder.header("authorization", authorization);
        }

        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };

        self.send_raw(builder.body(body).expect("valid request"))
            .await
    }

    /// Send a request and return the raw text body (for plain-text endpoints).
    async fn send_text(&self, method: &str, uri: &str) -> (StatusCode, String) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .expect("valid request");

        let response = self
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("request should complete");

        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("response body should be readable");

        (
            status,
            String::from_utf8(bytes.to_vec()).expect("body should be UTF-8"),
        )
    }

    async fn send_raw(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("request should complete");

        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("response body should be readable");

        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("response should be JSON")
        };

        (status, value)
    }
}

/// Register a user and return the decoded response.
async fn register(
    server: &TestServer,
    username: &str,
    email: &str,
    password: &str,
) -> (StatusCode, Value) {
    server
        .send(
            "POST",
            "/api/auth/register",
            None,
            json!({
                "username": username,
                "email": email,
                "password": password,
            }),
        )
        .await
}

/// Register a user with a valid password and fail loudly otherwise.
async fn register_user(server: &TestServer, username: &str) -> Value {
    let (status, body) = register(
        server,
        username,
        &format!("{username}@example.com"),
        "password123",
    )
    .await;

    assert_eq!(
        status,
        StatusCode::CREATED,
        "registration of {username} should succeed: {body}"
    );

    body
}

/// Log in with an email or username and return the decoded response.
async fn login(server: &TestServer, identifier: &str, password: &str) -> (StatusCode, Value) {
    server
        .send(
            "POST",
            "/api/auth/login",
            None,
            json!({
                "identifier": identifier,
                "password": password,
            }),
        )
        .await
}

/// Create a guild and return its id.
async fn create_guild(server: &TestServer, token: &str, name: &str) -> String {
    let (status, body) = server
        .send("POST", "/api/guilds", Some(token), json!({ "name": name }))
        .await;

    assert_eq!(
        status,
        StatusCode::CREATED,
        "creating guild '{name}' should succeed: {body}"
    );

    body["id"]
        .as_str()
        .expect("guild response should include an id")
        .to_string()
}

/// Create a channel and return its id.
async fn create_channel(server: &TestServer, token: &str, guild_id: &str, name: &str) -> String {
    let (status, body) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(token),
            json!({ "name": name }),
        )
        .await;

    assert_eq!(
        status,
        StatusCode::CREATED,
        "creating channel '{name}' should succeed: {body}"
    );

    body["id"]
        .as_str()
        .expect("channel response should include an id")
        .to_string()
}

/// Post a message and return the status/body.
async fn post_message(
    server: &TestServer,
    token: &str,
    channel_id: &str,
    body: Value,
) -> (StatusCode, Value) {
    server
        .send(
            "POST",
            &format!("/api/channels/{channel_id}/messages"),
            Some(token),
            body,
        )
        .await
}

/// Fetch message history with an optional query string.
async fn history(
    server: &TestServer,
    token: &str,
    channel_id: &str,
    query: &str,
) -> (StatusCode, Value) {
    server
        .send(
            "GET",
            &format!("/api/channels/{channel_id}/messages{query}"),
            Some(token),
            Value::Null,
        )
        .await
}

/// Fetch the guild channels list.
async fn list_channels(server: &TestServer, token: &str, guild_id: &str) -> (StatusCode, Value) {
    server
        .send(
            "GET",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(token),
            Value::Null,
        )
        .await
}

#[tokio::test]
async fn register_returns_working_token_and_user() {
    let server = TestServer::start().await;

    let (status, body) = register(&server, "alice", "alice@example.com", "password123").await;

    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["user"]["email"], "alice@example.com");
    assert_eq!(body["user"]["display_name"], "alice");
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 3_600);

    let token = body["token"]
        .as_str()
        .expect("registration should return a token");
    assert!(!token.is_empty());

    // No credential material may leak in the response.
    assert!(body.get("password").is_none());
    assert!(body.get("password_hash").is_none());

    let claims = validate_token(token, "test-secret").expect("token should be valid");
    assert_eq!(claims.username, "alice");
    assert_eq!(claims.sub, body["user"]["id"].as_str().unwrap());

    let (status, me) = server
        .send("GET", "/api/auth/me", Some(token), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["id"], body["user"]["id"]);
    assert_eq!(me["username"], "alice");
}

#[tokio::test]
async fn register_honours_display_name() {
    let server = TestServer::start().await;

    let (status, body) = server
        .send(
            "POST",
            "/api/auth/register",
            None,
            json!({
                "username": "frank",
                "email": "frank@example.com",
                "password": "password123",
                "display_name": "Frank Castle",
            }),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED, "body: {body}");
    assert_eq!(body["user"]["display_name"], "Frank Castle");
}

#[tokio::test]
async fn login_works_with_email_and_username() {
    let server = TestServer::start().await;
    register_user(&server, "bob").await;

    let (status, by_email) = login(&server, "bob@example.com", "password123").await;
    assert_eq!(status, StatusCode::OK, "body: {by_email}");
    assert_eq!(by_email["user"]["username"], "bob");

    let (status, by_username) = login(&server, "bob", "password123").await;
    assert_eq!(status, StatusCode::OK, "body: {by_username}");
    assert_eq!(by_username["user"]["id"], by_email["user"]["id"]);

    let (status, via_alias) = server
        .send(
            "POST",
            "/api/auth/login",
            None,
            json!({"email": "bob@example.com", "password": "password123"}),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "email alias should work: {via_alias}"
    );
    assert_eq!(via_alias["user"]["id"], by_email["user"]["id"]);

    let token = by_username["token"].as_str().unwrap();
    let (status, me) = server
        .send("GET", "/api/auth/me", Some(token), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["username"], "bob");
}

#[tokio::test]
async fn invalid_credentials_are_rejected() {
    let server = TestServer::start().await;
    register_user(&server, "carol").await;

    let (status, body) = login(&server, "carol@example.com", "wrong-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    let (status, body) = login(&server, "nobody@example.com", "password123").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    let (status, body) = login(&server, "nobody", "password123").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");

    let (status, body) = login(&server, "carol@example.com", "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body: {body}");
}

#[tokio::test]
async fn protected_routes_require_a_valid_bearer_token() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "dave").await;
    let guild_id = create_guild(&server, alice["token"].as_str().unwrap(), "Guild").await;
    let guild_token = alice["token"].as_str().unwrap();

    let join_uri = format!("/api/guilds/{guild_id}/join");
    let guild_channels_uri = format!("/api/guilds/{guild_id}/channels");
    let cases: Vec<(&str, String, Value)> = vec![
        ("GET", "/api/auth/me".to_string(), Value::Null),
        ("GET", "/api/guilds".to_string(), Value::Null),
        ("POST", "/api/guilds".to_string(), json!({"name": "nope"})),
        ("POST", join_uri, Value::Null),
        ("GET", guild_channels_uri.clone(), Value::Null),
        ("POST", guild_channels_uri, json!({"name": "nope"})),
        (
            "GET",
            "/api/channels/00000000-0000-0000-0000-000000000000/messages".to_string(),
            Value::Null,
        ),
        (
            "POST",
            "/api/channels/00000000-0000-0000-0000-000000000000/messages".to_string(),
            json!({"content": "nope"}),
        ),
    ];

    for (method, uri, body) in cases {
        let (status, body) = server.send(method, &uri, None, body).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} without a token should be 401: {body}"
        );
    }

    // Malformed Authorization headers are rejected too.
    for header in ["", "Bearer", "Bearer ", "Token abc", "Basic abc"] {
        let (status, body) = server
            .send_with_auth("GET", "/api/auth/me", Some(header), Value::Null)
            .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "header {header:?} should be 401: {body}"
        );
    }

    // A valid token still works.
    let (status, body) = server
        .send("GET", "/api/guilds", Some(guild_token), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn registration_validation_and_duplicates() {
    let server = TestServer::start().await;

    let (status, body) = register(&server, "erin", "erin@example.com", "short").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    let (status, body) = register(&server, "erin", "not-an-email", "password123").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    let (status, body) = register(&server, "", "empty@example.com", "password123").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    let (status, body) = register(&server, "has space", "space@example.com", "password123").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    let (status, body) = register(&server, "erin", "erin@example.com", "password123").await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "first registration should succeed: {body}"
    );

    let (status, body) = register(&server, "erin2", "erin@example.com", "password123").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "duplicate email should be 409: {body}"
    );

    let (status, body) = register(&server, "erin", "other@example.com", "password123").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "duplicate username should be 409: {body}"
    );
}

#[tokio::test]
async fn guild_creation_adds_owner_and_default_general_channel() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let token = alice["token"].as_str().unwrap();

    let (status, guild) = server
        .send(
            "POST",
            "/api/guilds",
            Some(token),
            json!({"name": "  Rust Guild  ", "icon_url": "https://example.com/icon.png"}),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED, "body: {guild}");
    assert_eq!(guild["name"], "Rust Guild");
    assert_eq!(guild["owner_id"], alice["user"]["id"]);
    assert_eq!(guild["member_count"], 1);

    let guild_id = guild["id"].as_str().unwrap();

    let (status, channels) = list_channels(&server, token, guild_id).await;
    assert_eq!(status, StatusCode::OK, "body: {channels}");
    let channels = channels.as_array().unwrap();
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0]["name"], "general");
    assert_eq!(channels[0]["kind"], "text");
    assert_eq!(channels[0]["guild_id"], guild_id);

    let (status, guilds) = server
        .send("GET", "/api/guilds", Some(token), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let guilds = guilds.as_array().expect("guild list should be an array");
    assert_eq!(guilds.len(), 1);
    assert_eq!(guilds[0]["id"], guild_id);
    assert_eq!(guilds[0]["member_count"], 1);

    // A non-member cannot enumerate channels.
    let bob = register_user(&server, "bob").await;
    let (status, body) = list_channels(&server, bob["token"].as_str().unwrap(), guild_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
}

#[tokio::test]
async fn join_guild_is_idempotent_and_opens_channels() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let bob = register_user(&server, "bob").await;

    let guild_id = create_guild(&server, alice["token"].as_str().unwrap(), "Join Me").await;
    let bob_token = bob["token"].as_str().unwrap();

    let (status, guild) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/join"),
            Some(bob_token),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {guild}");
    assert_eq!(guild["member_count"], 2);

    // Joining again must not double-count the member.
    let (status, guild) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/join"),
            Some(bob_token),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(guild["member_count"], 2);

    let (status, guilds) = server
        .send("GET", "/api/guilds", Some(bob_token), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let guilds = guilds.as_array().expect("guild list should be an array");
    assert_eq!(guilds.len(), 1);
    assert_eq!(guilds[0]["id"], guild_id);

    let (status, channels) = list_channels(&server, bob_token, &guild_id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(channels.as_array().unwrap().len(), 1);

    // Joining a missing guild is a 404.
    let (status, body) = server
        .send(
            "POST",
            "/api/guilds/00000000-0000-0000-0000-000000000000/join",
            Some(bob_token),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
}

#[tokio::test]
async fn channel_creation_requires_manage_channels() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let bob = register_user(&server, "bob").await;

    let guild_id = create_guild(&server, alice["token"].as_str().unwrap(), "Channels").await;
    let alice_token = alice["token"].as_str().unwrap();
    let bob_token = bob["token"].as_str().unwrap();

    // Bob joins so the 403 below is about permissions, not membership.
    let (status, body) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/join"),
            Some(bob_token),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // Alice can create channels and they get increasing positions.
    let (status, random) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(alice_token),
            json!({"name": "random", "topic": "off-topic"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {random}");
    assert_eq!(random["name"], "random");
    assert_eq!(random["kind"], "text");
    assert_eq!(random["position"], 1);
    assert_eq!(random["topic"], "off-topic");

    let (status, voice) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(alice_token),
            json!({"name": "voice-lounge", "kind": "voice"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "body: {voice}");
    assert_eq!(voice["kind"], "voice");
    assert_eq!(voice["position"], 2);

    // Duplicate names are rejected.
    let (status, body) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(alice_token),
            json!({"name": "general"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");

    // Invalid channel names are rejected.
    let (status, body) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(alice_token),
            json!({"name": "bad name"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // A regular member cannot create channels.
    let (status, body) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/channels"),
            Some(bob_token),
            json!({"name": "sneaky"}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");

    // Members can still list channels.
    let (status, channels) = list_channels(&server, bob_token, &guild_id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(channels.as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn messages_can_be_posted_and_fetched_in_order() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let bob = register_user(&server, "bob").await;

    let guild_id = create_guild(&server, alice["token"].as_str().unwrap(), "Messages").await;
    let (status, channels) =
        list_channels(&server, alice["token"].as_str().unwrap(), &guild_id).await;
    assert_eq!(status, StatusCode::OK);
    let general_id = channels[0]["id"].as_str().unwrap().to_string();

    // Bob must join before he can talk.
    let (status, body) = server
        .send(
            "POST",
            &format!("/api/guilds/{guild_id}/join"),
            Some(bob["token"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (status, first) = post_message(
        &server,
        alice["token"].as_str().unwrap(),
        &general_id,
        json!({"content": "hello world"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {first}");
    assert_eq!(first["content"], "hello world");
    assert_eq!(first["author_id"], alice["user"]["id"]);
    assert_eq!(first["channel_id"], general_id);
    assert!(first["reply_to_id"].is_null());

    let (status, second) = post_message(
        &server,
        bob["token"].as_str().unwrap(),
        &general_id,
        json!({"content": "hi back", "reply_to_id": first["id"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {second}");
    assert_eq!(second["reply_to_id"], first["id"]);

    let (status, messages) =
        history(&server, alice["token"].as_str().unwrap(), &general_id, "").await;
    assert_eq!(status, StatusCode::OK);
    let messages = messages.as_array().expect("history should be an array");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"], "hello world");
    assert_eq!(messages[1]["content"], "hi back");
    assert_eq!(messages[1]["reply_to_id"], first["id"]);

    // A small limit returns the newest page, oldest first.
    let (status, page) = history(
        &server,
        alice["token"].as_str().unwrap(),
        &general_id,
        "?limit=1",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page = page.as_array().unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0]["content"], "hi back");

    // Limit zero clamps to one instead of returning an empty page.
    let (status, body) = history(
        &server,
        alice["token"].as_str().unwrap(),
        &general_id,
        "?limit=0",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn message_pagination_is_consistent() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let guild_id = create_guild(&server, alice["token"].as_str().unwrap(), "Pages").await;
    let (status, channels) =
        list_channels(&server, alice["token"].as_str().unwrap(), &guild_id).await;
    assert_eq!(status, StatusCode::OK);
    let channel_id = channels[0]["id"].as_str().unwrap().to_string();
    let token = alice["token"].as_str().unwrap();

    for index in 0..5 {
        let (status, body) = post_message(
            &server,
            token,
            &channel_id,
            json!({"content": format!("message {index}")}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "body: {body}");
    }

    let (status, page1) = history(&server, token, &channel_id, "?limit=2").await;
    assert_eq!(status, StatusCode::OK);
    let page1 = page1.as_array().unwrap();
    assert_eq!(page1.len(), 2);
    assert_eq!(page1[0]["content"], "message 3");
    assert_eq!(page1[1]["content"], "message 4");

    // `before` pages backwards: the cursor is the oldest message of the page.
    let cursor = page1[0]["id"].as_str().unwrap();
    let (status, page2) = history(
        &server,
        token,
        &channel_id,
        &format!("?limit=2&before={cursor}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page2 = page2.as_array().unwrap();
    assert_eq!(page2.len(), 2);
    assert_eq!(page2[0]["content"], "message 1");
    assert_eq!(page2[1]["content"], "message 2");

    let cursor = page2[0]["id"].as_str().unwrap();
    let (status, page3) = history(
        &server,
        token,
        &channel_id,
        &format!("?limit=2&before={cursor}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page3 = page3.as_array().unwrap();
    assert_eq!(page3.len(), 1);
    assert_eq!(page3[0]["content"], "message 0");

    // All pages together cover every message exactly once.
    let mut contents: Vec<&str> = Vec::new();
    for page in [page1, page2, page3] {
        for message in page {
            contents.push(message["content"].as_str().unwrap());
        }
    }
    contents.sort();
    assert_eq!(
        contents,
        vec![
            "message 0",
            "message 1",
            "message 2",
            "message 3",
            "message 4"
        ]
    );
}

#[tokio::test]
async fn message_access_and_validation_rules() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let bob = register_user(&server, "bob").await;

    let guild_id = create_guild(&server, alice["token"].as_str().unwrap(), "Guards").await;
    let (status, channels) =
        list_channels(&server, alice["token"].as_str().unwrap(), &guild_id).await;
    assert_eq!(status, StatusCode::OK);
    let general = channels[0]["id"].as_str().unwrap().to_string();
    let random = create_channel(
        &server,
        alice["token"].as_str().unwrap(),
        &guild_id,
        "random",
    )
    .await;
    let token = alice["token"].as_str().unwrap();

    // Bob has not joined, so he gets 403 on both read and write.
    let (status, body) = history(&server, bob["token"].as_str().unwrap(), &general, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");

    let (status, body) = post_message(
        &server,
        bob["token"].as_str().unwrap(),
        &general,
        json!({"content": "nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");

    // Unknown channels are 404, not a 500.
    let (status, body) = history(&server, token, "00000000-0000-0000-0000-000000000000", "").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");

    let (status, body) = post_message(
        &server,
        token,
        "00000000-0000-0000-0000-000000000000",
        json!({"content": "nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");

    // Empty and whitespace-only content are rejected.
    for content in ["", "   ", "\n\t"] {
        let (status, body) =
            post_message(&server, token, &general, json!({"content": content})).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "content {content:?} body: {body}"
        );
    }

    // Content over the configured limit is rejected.
    let too_long = "x".repeat(2_001);
    let (status, body) = post_message(&server, token, &general, json!({"content": too_long})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // Replies must exist and live in the same channel.
    let (status, body) = post_message(
        &server,
        token,
        &general,
        json!({"content": "reply", "reply_to_id": "00000000-0000-0000-0000-000000000000"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    let (status, root) = post_message(&server, token, &general, json!({"content": "root"})).await;
    assert_eq!(status, StatusCode::CREATED, "body: {root}");

    let (status, body) = post_message(
        &server,
        token,
        &random,
        json!({"content": "wrong channel", "reply_to_id": root["id"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {body}");

    // A valid reply works.
    let (status, reply) = post_message(
        &server,
        token,
        &general,
        json!({"content": "good reply", "reply_to_id": root["id"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {reply}");
    assert_eq!(reply["reply_to_id"], root["id"]);
}

#[tokio::test]
async fn expired_and_forged_tokens_are_rejected() {
    let server = TestServer::start().await;
    let alice = register_user(&server, "alice").await;
    let user_id = alice["user"]["id"].as_str().unwrap().to_string();
    let valid_token = alice["token"].as_str().unwrap().to_string();

    let expired_claims = Claims {
        sub: user_id.clone(),
        username: "alice".to_string(),
        iat: 0,
        exp: 1,
        iss: "discord-clone".to_string(),
        aud: "discord-clone-client".to_string(),
    };
    let expired = encode_token(&expired_claims, "test-secret").expect("expired token should sign");

    let forged_claims = Claims {
        sub: user_id.clone(),
        username: "alice".to_string(),
        iat: 0,
        exp: 4_102_444_800,
        iss: "discord-clone".to_string(),
        aud: "discord-clone-client".to_string(),
    };
    let forged = encode_token(&forged_claims, "wrong-secret").expect("token should sign");

    let wrong_audience_claims = Claims {
        sub: user_id.clone(),
        username: "alice".to_string(),
        iat: 0,
        exp: 4_102_444_800,
        iss: "discord-clone".to_string(),
        aud: "some-other-app".to_string(),
    };
    let wrong_audience =
        encode_token(&wrong_audience_claims, "test-secret").expect("token should sign");

    for (label, bad_token) in [
        ("expired", expired.as_str()),
        ("forged", forged.as_str()),
        ("wrong audience", wrong_audience.as_str()),
    ] {
        let (status, body) = server
            .send("GET", "/api/auth/me", Some(bad_token), Value::Null)
            .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{label} token should be 401: {body}"
        );
    }

    // Tampering with the signature breaks verification.
    let mut parts: Vec<String> = valid_token.split('.').map(str::to_string).collect();
    let signature = parts.last_mut().expect("token should have a signature");
    let flipped = if signature.ends_with('A') {
        format!("{}B", signature.trim_end_matches('A'))
    } else {
        format!("{}A", signature.trim_end_matches('B'))
    };
    *signature = flipped;
    let (status, body) = server
        .send("GET", "/api/auth/me", Some(&parts.join(".")), Value::Null)
        .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "tampered token should be 401: {body}"
    );
}

#[tokio::test]
async fn passwords_are_stored_hashed() {
    let server = TestServer::start().await;

    let (status, body) = register(&server, "erin", "erin@example.com", "password123").await;
    assert_eq!(status, StatusCode::CREATED, "body: {body}");

    let credentials =
        discord_server::db::get_user_by_email_with_password(&server.pool, "erin@example.com")
            .await
            .expect("lookup should succeed")
            .expect("user should exist");

    assert_ne!(credentials.password_hash, "password123");
    assert!(
        credentials.password_hash.starts_with("$argon2"),
        "password should be stored as an Argon2 PHC string, got {:?}",
        credentials.password_hash
    );
    assert!(
        discord_server::auth::verify_password("password123", &credentials.password_hash)
            .expect("verification should succeed")
    );
    assert!(
        !discord_server::auth::verify_password("wrong-password", &credentials.password_hash)
            .expect("verification should succeed")
    );
    assert_eq!(credentials.user.username, "erin");
}

#[tokio::test]
async fn health_and_ready_endpoints_work() {
    let server = TestServer::start().await;

    let (status, body) = server.send_text("GET", "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok");

    let (status, body) = server.send_text("GET", "/ready").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ready");
}
