//! End-to-end tests for the async worker against a real server instance.
//!
//! The tests register two accounts, create and join a guild, exchange messages
//! over the WebSocket, load history and create a channel. They exercise the
//! same REST/WS code paths as the GUI, without needing a display.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use discord_client::config::ClientConfig;
use discord_client::net::{Command, Event, Net};
use discord_server::{build_app, config::Config, db};
use discord_shared::models::{Channel, GuildMember, Message, User};
use discord_shared::protocol::ServerEvent;
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    base_url: String,
}

async fn start_server() -> Harness {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique = format!(
        "{}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(format!("discord-client-e2e-{unique}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp directory");

    let database_url = format!("sqlite://{}", dir.join("test.db").display());
    let pool = db::connect(&database_url).await.expect("open database");
    let config = Config {
        database_url,
        bind_addr: "127.0.0.1:0".parse().expect("loopback address"),
        max_message_length: 2_000,
        history_limit: 50,
        jwt_secret: "e2e-test-secret".to_string(),
        jwt_ttl_secs: 3_600,
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind server");
    let addr = listener.local_addr().expect("server address");
    let app = build_app(pool, config);
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("server task");
    });

    Harness {
        base_url: format!("http://{addr}"),
    }
}

fn net(harness: &Harness) -> Net {
    Net::spawn(ClientConfig::new(&harness.base_url).expect("valid client URL"))
}

async fn wait_for(net: &mut Net, predicate: impl Fn(&Event) -> bool) -> Event {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    let mut last_error: Option<String> = None;

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let event = tokio::time::timeout(remaining, net.recv())
            .await
            .unwrap_or_else(|_| {
                panic!("the worker did not respond in time (last error: {last_error:?})")
            })
            .expect("the worker stopped");

        if predicate(&event) {
            return event;
        }

        match &event {
            Event::Error(message) | Event::AuthError(message) => last_error = Some(message.clone()),
            _ => {}
        }
    }
}

async fn register(net: &mut Net, username: &str, display_name: &str) -> User {
    net.send(Command::Register {
        username: username.to_string(),
        email: format!("{username}@example.com"),
        password: "password123".to_string(),
        display_name: Some(display_name.to_string()),
    });

    let user = match wait_for(net, |event| {
        matches!(event, Event::Authenticated { .. } | Event::AuthError(_))
    })
    .await
    {
        Event::Authenticated { user } => user,
        Event::AuthError(message) => panic!("registration failed: {message}"),
        other => panic!("expected authenticated, got {other:?}"),
    };

    // Make sure the gateway is connected before the caller sends anything over it.
    let _ = tokio::time::timeout(TIMEOUT, async {
        loop {
            match net.recv().await {
                Some(Event::Connected) => return,
                Some(Event::AuthError(message)) => panic!("gateway auth failed: {message}"),
                Some(_) => continue,
                None => panic!("the worker stopped while waiting for the gateway"),
            }
        }
    })
    .await;

    user
}

async fn create_guild(
    net: &mut Net,
    name: &str,
) -> (
    uuid::Uuid,
    uuid::Uuid,
    Vec<Channel>,
    Vec<GuildMember>,
    Vec<Message>,
) {
    net.send(Command::CreateGuild {
        name: name.to_string(),
    });

    match wait_for(
        net,
        |event| matches!(event, Event::GuildLoaded { guild, .. } if guild.name == name),
    )
    .await
    {
        Event::GuildLoaded {
            guild,
            channel_id,
            channels,
            members,
            messages,
        } => (guild.id, channel_id, channels, members, messages),
        other => panic!("expected guild loaded, got {other:?}"),
    }
}

async fn join_guild(net: &mut Net, guild_id: Uuid) -> (Uuid, Vec<Channel>, Vec<GuildMember>) {
    net.send(Command::JoinGuild {
        guild_id: guild_id.to_string(),
    });

    match wait_for(
        net,
        |event| matches!(event, Event::GuildLoaded { guild, .. } if guild.id == guild_id),
    )
    .await
    {
        Event::GuildLoaded {
            channel_id,
            channels,
            members,
            ..
        } => (channel_id, channels, members),
        other => panic!("expected guild loaded, got {other:?}"),
    }
}

#[tokio::test]
async fn register_create_guild_exchange_messages_and_load_history() {
    let harness = start_server().await;

    let mut alice = net(&harness);
    let alice_user = register(&mut alice, "alice", "Alice").await;

    let (guild_id, channel_id, channels, members, messages) =
        create_guild(&mut alice, "Test Guild").await;

    assert!(messages.is_empty(), "a new guild should start empty");
    assert!(channels.iter().any(|channel| channel.name == "general"));
    assert_eq!(members.len(), 1, "the guild starts with one member");
    assert_eq!(alice_user.username, "alice");

    // Alice sends a message over the WebSocket and receives the broadcast echo.
    alice.send(Command::SendMessage {
        channel_id: channel_id.to_string(),
        content: "hello from alice".to_string(),
    });

    let echoed = match wait_for(
        &mut alice,
        |event| matches!(event, Event::Server(ServerEvent::MessageCreated { message }) if message.content == "hello from alice"),
    )
    .await
    {
        Event::Server(ServerEvent::MessageCreated { message }) => message,
        other => panic!("expected a message echo, got {other:?}"),
    };
    assert_eq!(echoed.channel_id, channel_id);
    assert_eq!(echoed.author_id, alice_user.id);

    // Bob registers, joins the guild and receives Alice's message live.
    let mut bob = net(&harness);
    let bob_user = register(&mut bob, "bob", "Bob").await;

    let (_, _, bob_members) = join_guild(&mut bob, guild_id).await;

    bob.send(Command::SendMessage {
        channel_id: channel_id.to_string(),
        content: "hello from bob".to_string(),
    });

    let received = match wait_for(
        &mut alice,
        |event| matches!(event, Event::Server(ServerEvent::MessageCreated { message }) if message.content == "hello from bob"),
    )
    .await
    {
        Event::Server(ServerEvent::MessageCreated { message }) => message,
        other => panic!("expected Bob's message on Alice's socket, got {other:?}"),
    };
    assert_eq!(received.author_id, bob_user.id);

    // Bob's guild roster shows Bob as its only member before he sends anything.
    assert_eq!(
        bob_members.len(),
        2,
        "Bob sees Alice and himself in the roster"
    );

    // History contains both messages, oldest first.
    alice.send(Command::SelectChannel {
        guild_id: guild_id.to_string(),
        channel_id: channel_id.to_string(),
    });

    let history = match wait_for(
        &mut alice,
        |event| matches!(event, Event::MessagesLoaded { channel_id: loaded, .. } if *loaded == channel_id),
    )
    .await
    {
        Event::MessagesLoaded { messages, .. } => messages,
        other => panic!("expected history, got {other:?}"),
    };

    let contents: Vec<&str> = history
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(contents, vec!["hello from alice", "hello from bob"]);

    // Alice's roster includes Bob after he joined.
    alice.send(Command::SelectGuild {
        guild_id: guild_id.to_string(),
        channel_id: None,
    });
    let roster = match wait_for(
        &mut alice,
        |event| matches!(event, Event::GuildLoaded { guild, .. } if guild.id == guild_id),
    )
    .await
    {
        Event::GuildLoaded { members, .. } => members,
        other => panic!("expected roster refresh, got {other:?}"),
    };
    assert!(roster.iter().any(|member| member.user_id == bob_user.id));
    assert_eq!(roster.len(), 2);
}

#[tokio::test]
async fn create_channel_opens_it_and_accepts_messages() {
    let harness = start_server().await;

    let mut alice = net(&harness);
    register(&mut alice, "carol", "Carol").await;

    let (guild_id, _channel_id, _, _, _) = create_guild(&mut alice, "Channel Guild").await;

    alice.send(Command::CreateChannel {
        guild_id: guild_id.to_string(),
        name: "random".to_string(),
    });

    let (new_channel_id, channels) = match wait_for(
        &mut alice,
        |event| matches!(event, Event::GuildLoaded { guild, .. } if guild.id == guild_id),
    )
    .await
    {
        Event::GuildLoaded {
            channel_id,
            channels,
            ..
        } => (channel_id, channels),
        other => panic!("expected channel refresh, got {other:?}"),
    };

    let random = channels
        .iter()
        .find(|channel| channel.name == "random")
        .expect("the new channel should exist");
    assert_eq!(
        random.id, new_channel_id,
        "the client should open the new channel"
    );

    alice.send(Command::SendMessage {
        channel_id: new_channel_id.to_string(),
        content: "in random".to_string(),
    });

    let message = match wait_for(
        &mut alice,
        |event| matches!(event, Event::Server(ServerEvent::MessageCreated { message }) if message.content == "in random"),
    )
    .await
    {
        Event::Server(ServerEvent::MessageCreated { message }) => message,
        other => panic!("expected the new channel message, got {other:?}"),
    };
    assert_eq!(message.channel_id, new_channel_id);
}

#[tokio::test]
async fn wrong_password_is_reported() {
    let harness = start_server().await;
    let mut net = net(&harness);
    register(&mut net, "dave", "Dave").await;

    net.send(Command::Login {
        identifier: "dave".to_string(),
        password: "wrong-password".to_string(),
    });

    match wait_for(&mut net, |event| matches!(event, Event::AuthError(_))).await {
        Event::AuthError(message) => assert!(!message.is_empty()),
        other => panic!("expected an auth error, got {other:?}"),
    }
}
