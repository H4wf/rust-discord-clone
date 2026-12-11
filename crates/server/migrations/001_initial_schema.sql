-- Initial schema for the Discord clone.
--
-- All identifiers are UUIDv4 strings stored as TEXT so that the same JSON
-- representation is used by the client, the protocol and the database.
-- Timestamps are RFC 3339 strings in UTC.

PRAGMA foreign_keys = ON;

CREATE TABLE users (
    id            TEXT    PRIMARY KEY,
    username      TEXT    NOT NULL UNIQUE,
    display_name  TEXT    NOT NULL,
    email         TEXT    NOT NULL UNIQUE,
    avatar_url    TEXT,
    status        TEXT    NOT NULL DEFAULT 'offline'
                          CHECK (status IN ('offline', 'online', 'idle', 'dnd', 'invisible')),
    created_at    TEXT    NOT NULL,
    updated_at    TEXT    NOT NULL
);

CREATE TABLE guilds (
    id            TEXT    PRIMARY KEY,
    name          TEXT    NOT NULL,
    icon_url      TEXT,
    owner_id      TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    member_count  INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT    NOT NULL,
    updated_at    TEXT    NOT NULL
);

CREATE TABLE guild_members (
    guild_id      TEXT    NOT NULL REFERENCES guilds (id) ON DELETE CASCADE,
    user_id       TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    nick          TEXT,
    roles         TEXT    NOT NULL DEFAULT '[]',
    joined_at     TEXT    NOT NULL,
    PRIMARY KEY (guild_id, user_id)
);

CREATE INDEX idx_guild_members_user ON guild_members (user_id);

CREATE TABLE channels (
    id            TEXT    PRIMARY KEY,
    guild_id      TEXT    REFERENCES guilds (id) ON DELETE CASCADE,
    name          TEXT    NOT NULL,
    kind          TEXT    NOT NULL CHECK (kind IN ('text', 'voice', 'category', 'announcement')),
    topic         TEXT,
    position      INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT    NOT NULL
);

CREATE INDEX idx_channels_guild ON channels (guild_id);

CREATE TABLE messages (
    id            TEXT    PRIMARY KEY,
    channel_id    TEXT    NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    author_id     TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    content       TEXT    NOT NULL,
    reply_to_id   TEXT    REFERENCES messages (id) ON DELETE SET NULL,
    attachments   TEXT    NOT NULL DEFAULT '[]',
    edited_at     TEXT,
    created_at    TEXT    NOT NULL
);

CREATE INDEX idx_messages_channel_created ON messages (channel_id, created_at DESC);

CREATE TABLE direct_messages (
    id            TEXT    PRIMARY KEY,
    sender_id     TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    recipient_id  TEXT    NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    content       TEXT    NOT NULL,
    created_at    TEXT    NOT NULL,
    CONSTRAINT direct_messages_not_self CHECK (sender_id <> recipient_id)
);

CREATE INDEX idx_direct_messages_recipient ON direct_messages (recipient_id, created_at DESC);
CREATE INDEX idx_direct_messages_sender ON direct_messages (sender_id, created_at DESC);