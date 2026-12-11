//! Integration tests for the SQLite repository layer.
//!
//! Each test uses a private in-memory database, applies the real migrations and
//! round-trips rows through the same models the WebSocket protocol uses.

use chrono::{DateTime, Duration, Utc};
use discord_server::db;
use discord_shared::models::{Channel, ChannelType, DirectMessage, Guild, Member, Message, User};
use uuid::Uuid;

fn timestamp(seconds: i64) -> DateTime<Utc> {
    Utc::now() + Duration::seconds(seconds)
}

async fn in_memory_database() -> Result<sqlx::SqlitePool, discord_server::error::AppError> {
    db::connect("sqlite::memory:").await
}

async fn insert_user(
    pool: &sqlx::SqlitePool,
    username: &str,
) -> Result<User, discord_server::error::AppError> {
    let user = User::new(
        Uuid::new_v4(),
        username,
        username.to_uppercase(),
        format!("{username}@example.com"),
    );
    let password_hash = discord_server::auth::hash_password("password123")?;
    db::create_user(pool, &user, &password_hash).await?;
    Ok(user)
}

#[tokio::test]
async fn user_round_trips_through_sqlite() -> Result<(), discord_server::error::AppError> {
    let pool = in_memory_database().await?;

    let user = insert_user(&pool, "astra").await?;
    let loaded = db::get_user_by_id(&pool, user.id)
        .await?
        .expect("user should exist");

    assert_eq!(loaded, user);
    assert_eq!(loaded.status, discord_shared::models::UserStatus::Offline);

    Ok(())
}

#[tokio::test]
async fn missing_user_returns_none() -> Result<(), discord_server::error::AppError> {
    let pool = in_memory_database().await?;

    assert!(db::get_user_by_id(&pool, Uuid::new_v4()).await?.is_none());

    Ok(())
}

#[tokio::test]
async fn duplicate_username_is_rejected() -> Result<(), discord_server::error::AppError> {
    let pool = in_memory_database().await?;

    insert_user(&pool, "astra").await?;
    let duplicate = User::new(Uuid::new_v4(), "astra", "Other", "other@example.com");
    let password_hash = discord_server::auth::hash_password("password123")?;
    let result = db::create_user(&pool, &duplicate, &password_hash).await;

    assert!(
        result.is_err(),
        "duplicate username should violate the UNIQUE constraint"
    );

    Ok(())
}

#[tokio::test]
async fn messages_are_stored_and_listed_oldest_first() -> Result<(), discord_server::error::AppError>
{
    let pool = in_memory_database().await?;
    let author = insert_user(&pool, "astra").await?;

    let channel = Channel {
        id: Uuid::new_v4(),
        guild_id: None,
        name: "general".to_string(),
        kind: ChannelType::Text,
        topic: None,
        position: 0,
        created_at: timestamp(0),
    };
    db::create_channel(&pool, &channel).await?;

    let first = Message {
        id: Uuid::new_v4(),
        channel_id: channel.id,
        author_id: author.id,
        content: "hello".to_string(),
        reply_to_id: None,
        attachments: vec!["https://example.com/a.png".to_string()],
        edited_at: None,
        created_at: timestamp(0),
    };
    let second = Message {
        id: Uuid::new_v4(),
        channel_id: channel.id,
        author_id: author.id,
        content: "world".to_string(),
        reply_to_id: Some(first.id),
        attachments: Vec::new(),
        edited_at: Some(timestamp(30)),
        created_at: timestamp(30),
    };

    db::insert_message(&pool, &first).await?;
    db::insert_message(&pool, &second).await?;

    let messages = db::list_messages(&pool, channel.id, 10).await?;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content, "hello");
    assert_eq!(messages[1].content, "world");
    assert_eq!(messages[1].reply_to_id, Some(first.id));
    assert_eq!(
        messages[0].attachments,
        vec!["https://example.com/a.png".to_string()]
    );
    assert!(messages[0].created_at < messages[1].created_at);
    assert!(!messages[0].is_edited());
    assert!(messages[1].is_edited());
    assert!(!messages[0].is_reply());
    assert!(messages[1].is_reply());

    let limited = db::list_messages(&pool, channel.id, 1).await?;
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].content, "world");

    Ok(())
}

#[tokio::test]
async fn guild_membership_upsert_updates_roles() -> Result<(), discord_server::error::AppError> {
    let pool = in_memory_database().await?;
    let owner = insert_user(&pool, "owner").await?;
    let member_user = insert_user(&pool, "member").await?;

    let guild = Guild {
        id: Uuid::new_v4(),
        name: "Rust Guild".to_string(),
        icon_url: None,
        owner_id: owner.id,
        member_count: 2,
        created_at: timestamp(0),
        updated_at: timestamp(0),
    };
    db::create_guild(&pool, &guild).await?;

    let role = Uuid::new_v4();
    let member = Member {
        guild_id: guild.id,
        user_id: member_user.id,
        nick: Some("Member One".to_string()),
        roles: vec![role],
        joined_at: timestamp(0),
    };
    db::upsert_guild_member(&pool, &member).await?;

    let loaded = db::get_guild_member(&pool, guild.id, member_user.id)
        .await?
        .expect("membership should exist");
    assert_eq!(loaded.nick.as_deref(), Some("Member One"));
    assert_eq!(loaded.roles, vec![role]);
    assert!(loaded.has_role(role));

    let updated = Member {
        nick: Some("Member Two".to_string()),
        roles: Vec::new(),
        ..member
    };
    db::upsert_guild_member(&pool, &updated).await?;

    let reloaded = db::get_guild_member(&pool, guild.id, member_user.id)
        .await?
        .expect("membership should still exist");
    assert_eq!(reloaded.nick.as_deref(), Some("Member Two"));
    assert!(reloaded.roles.is_empty());

    Ok(())
}

#[tokio::test]
async fn direct_messages_are_listed_for_both_parties() -> Result<(), discord_server::error::AppError>
{
    let pool = in_memory_database().await?;
    let sender = insert_user(&pool, "sender").await?;
    let recipient = insert_user(&pool, "recipient").await?;

    let message = DirectMessage {
        id: Uuid::new_v4(),
        sender_id: sender.id,
        recipient_id: recipient.id,
        content: "hey there".to_string(),
        created_at: timestamp(0),
    };
    db::insert_direct_message(&pool, &message).await?;

    let for_sender = db::list_direct_messages(&pool, sender.id, 10).await?;
    let for_recipient = db::list_direct_messages(&pool, recipient.id, 10).await?;

    assert_eq!(for_sender.len(), 1);
    assert_eq!(for_recipient.len(), 1);
    assert_eq!(for_sender[0], message);
    assert!(message.involves(sender.id));
    assert!(!message.involves(Uuid::new_v4()));

    Ok(())
}
