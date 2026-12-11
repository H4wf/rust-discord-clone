# Discord Clone — Rust Workspace

A 100% pure-Rust Discord clone. The repository is a Cargo workspace with three
crates (the shared one is `crates/shared`, sometimes referred to as the common
crate):

```
rust-discord-clone/
├── Cargo.toml                 # workspace definition + shared dependency versions
├── crates/
│   ├── shared/                # domain models, permission bits and the WS protocol
│   │   └── src/
│   │       ├── models.rs      # User, Guild, Channel, Message, DirectMessage, Member, UserStatus
│   │       ├── permissions.rs # bitflags Permissions
│   │       └── protocol.rs    # ClientEvent / ServerEvent (strict, tagged JSON)
│   ├── server/                # Axum + SQLx (SQLite) backend
│   │   ├── migrations/        # 001_initial_schema.sql, 002_add_password_hash.sql,
│   │   │                       # 003_unique_channel_names.sql
│   │   └── src/
│   │       ├── main.rs        # boot, config, HTTP routes (/health, /ready), graceful shutdown
│   │       ├── config.rs      # env / .env loading
│   │       ├── error.rs       # thiserror + axum::response::IntoResponse
│   │       ├── db.rs          # pool + migrations, repository queries
│   │       ├── auth.rs        # Argon2id hashing, HS256 JWTs, AuthUser extractor
│   │       ├── state.rs       # AppState + ServerState trait
│   │       ├── validation.rs  # input validation helpers
│   │       ├── permissions.rs # guild permission resolution
│   │       └── routes/        # auth, guilds/channels and message REST endpoints
│   │   └── tests/
│   │       ├── api.rs         # REST/auth integration tests (in-memory SQLite)
│   │       └── db.rs          # repository round-trip tests
│   └── client/                # egui/eframe 0.29.1 desktop client
```

## Features

* **Accounts & sessions** — register/login with Argon2id password hashes and
  HS256 JWT access tokens; `/api/auth/me` reloads the user from the database.
* **Guilds & channels** — create guilds (owner gets administrator, `#general`
  is created), join guilds, list channels, create text channels with
  `MANAGE_CHANNELS` and unique names.
* **Messaging** — channel history with id/timestamp cursors, replies and
  attachments metadata; live WebSocket delivery and typing indicators.
* **Direct messages** — a per-user DM directory (conversations with last-message
  previews plus user search by username/display name), paginated history,
  sending over REST or the gateway, and delivery to online recipients while
  still persisting for offline ones.
* **Desktop client** — login screen, guild rail, channel sidebar, chat with
  history and live messages, member roster, DM threads with a "start new DM by
  username" modal, guild/channel creation, and a responsive dark theme
  (`#1e1f22`, `#2b2d31`, `#313338`, `#5865f2`).
* **Resilience** — the client reconnects to the gateway and reloads state on
  resume; the server runs pending migrations on startup and exposes `/health`
  and `/ready`.

## Requirements

* Rust toolchain (edition 2021). `cargo check --workspace` and `cargo test --workspace`.
* On Windows, the MSVC target needs the C++ build tools: install
  "Visual Studio Build Tools 2022" with the C++ workload (provides `link.exe`
  and `cl.exe`), then build from a Developer Command Prompt or after running
  `vcvars64.bat`.

## Build and verify

```bash
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --workspace
```

On Windows with the MSVC toolchain, start a Developer Command Prompt (or run
`vcvars64.bat` first) so `link.exe`/`cl.exe` are on `PATH`, then run the same
commands. The equivalent one-liner is:

```bat
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" && set "PATH=C:\Users\comdb\.cargo\bin;%PATH%" && cd /d C:\Users\comdb\Desktop\rust-discord-clone && cargo fmt --all && cargo clippy --workspace --all-targets && cargo test --workspace
```

`cargo fmt --all` must be clean and `cargo clippy --workspace --all-targets`
should report no warnings before pushing.

## Running the server

```bash
cargo run -p discord-server
```

Configuration comes from environment variables, optionally a `.env` file in the
working directory (loaded with `dotenvy`):

| Variable             | Default                     | Description                          |
| -------------------- | --------------------------- | ------------------------------------ |
| `DATABASE_URL`        | `sqlite://data/discord.db`  | SQLite database path                 |
| `BIND_ADDR`           | `127.0.0.1:8080`            | HTTP listen address                  |
| `MAX_MESSAGE_LENGTH`  | `2000`                      | Max message length in characters     |
| `HISTORY_LIMIT`       | `50`                        | Default history page size            |
| `JWT_SECRET`          | dev fallback (insecure)     | Secret signed/verified JWTs must set |
| `JWT_TTL_SECONDS`     | `86400`                     | Access-token lifetime in seconds     |

The server exposes `GET /health` (liveness) and `GET /ready` (database
reachable). Pending migrations are applied automatically on startup.

Set `JWT_SECRET` to a long random value in any shared or production
environment; the development fallback is not secret and tokens signed with it
are trivial to forge.

## Running the client

```bash
cargo run -p discord-client
```

Environment:

| Variable              | Default                    | Description              |
| --------------------- | -------------------------- | ------------------------ |
| `DISCORD_SERVER_URL`  | `ws://127.0.0.1:8080/ws`   | Server WebSocket URL     |
| `DISCORD_TOKEN`       | (none)                     | Token for the authenticate event |
| `DISCORD_USERNAME`    | `guest`                    | Banner name              |

The desktop client connects, authenticates and renders the guild rail, channel
sidebar, chat and member roster. All I/O runs in a tokio worker (REST +
WebSocket with reconnect) so the UI stays responsive. The DM button in the guild
rail switches the sidebar to a conversation list; **+** opens the "start a new
direct message" modal, which searches users by username/display name and opens
the selected thread. Guild channels and DMs share the same center view and
composer, and live messages, conversation previews and typing indicators update
from the gateway.

## Protocol

Both directions use internally tagged JSON with a `type` field and
`deny_unknown_fields`:

```json
{ "type": "send_message", "channel_id": "...", "content": "hello" }
```

`ClientEvent` variants (snake_case on the wire): `authenticate`,
`send_message`, `send_direct_message`, `create_guild`, `join_guild`,
`leave_guild`, `get_channel_history`, `typing_start`, `ping`.

`ServerEvent` variants: `authenticated`, `message_created`,
`direct_message_created`, `guild_created`, `member_joined`, `user_typing`,
`presence_update`, `pong`, `history`, `error`.

Direct messages use the same envelope as guild messages:

```json
{ "type": "send_direct_message", "recipient_id": "...", "content": "hello" }
```

The recipient receives `direct_message_created` with the persisted message; the
sender receives an echo so its thread updates immediately. If the recipient has
no live connection the message is still stored and appears in their conversation
list when they next connect or load the directory.

## REST API

Every endpoint except `/health` and `/ready` requires
`Authorization: Bearer <token>`. Error bodies are JSON:
`{"code": "...", "message": "..."}`.

### Authentication

| Method | Path                       | Description |
| ------ | -------------------------- | ----------- |
| POST   | `/api/auth/register`       | Body `username`, `email`, `password`, optional `display_name`. Creates the user and returns 201 `{token, token_type, expires_in, user}`. Passwords are hashed with Argon2id; 400 on invalid input (password minimum 8 characters) and 409 on a duplicate username or email. |
| POST   | `/api/auth/login`          | Body `identifier` (email **or** username; `email`/`username` are accepted aliases) + `password`. Returns 200 the same shape as registration. 401 for bad credentials, with no distinction between unknown users and wrong passwords. |
| GET    | `/api/auth/me`             | Protected; returns the current `User`. 401 without a bearer token or with an invalid/expired/foreign-signed token. |

Tokens are HS256 JWTs signed with `JWT_SECRET`, valid for `JWT_TTL_SECONDS`
(default 86400), with issuer `discord-clone` and audience
`discord-clone-client`. The `AuthUser` extractor verifies the signature, expiry,
issuer and audience, then reloads the user from the database.

### Guilds and channels

| Method | Path                              | Description |
| ------ | --------------------------------- | ----------- |
| POST   | `/api/guilds`                     | Body `{name, icon_url?}`. Creates the guild, adds the caller as owner (full administrator) and a default `#general` text channel. Returns 201 `Guild`. |
| GET    | `/api/guilds`                     | Lists the guilds the authenticated user belongs to, oldest first. |
| POST   | `/api/guilds/{guild_id}/join`      | Joins an existing guild. Idempotent: repeating it does not change the member count. Returns the updated `Guild`. 404 for an unknown guild. |
| GET    | `/api/guilds/{guild_id}/channels`  | Lists channels ordered by position. 403 for non-members. |
| POST   | `/api/guilds/{guild_id}/channels`  | Body `{name, kind?, topic?}`. Requires `MANAGE_CHANNELS` (the owner always has it). Returns 201 `Channel`; 400 on an invalid name and 409 on a duplicate name. |

### Messages

| Method | Path                                             | Description |
| ------ | ------------------------------------------------ | ----------- |
| GET    | `/api/channels/{channel_id}/messages?limit=&before=` | Newest `limit` messages (1-100, default `HISTORY_LIMIT`) older than the cursor, oldest first. `before` is a message id or an RFC 3339 timestamp; omit it for the newest page. 403 for non-members, 404 for an unknown channel. |
| POST   | `/api/channels/{channel_id}/messages`             | Body `{content, reply_to_id?, attachments?}`. Returns 201 `Message`. 400 for blank/oversized content or a reply target that does not exist in the channel; 403 for non-members. |

### Direct messages

Direct messages are pairwise and do not require guild membership.

| Method | Path                              | Description |
| ------ | --------------------------------- | ----------- |
| GET    | `/api/dms/conversations?query=`    | Returns `{conversations, users}`. `conversations` is the caller's DM list newest first, each `{peer, last_message}` (last_message may be null). When `query` is present, `users` contains matches by username or display name (excluding the caller) so the "start new DM" modal can search; `conversations` is still returned. 401 without a bearer token. |
| GET    | `/api/dms/{peer_id}?before=&limit=` | Returns the caller's history with `peer_id`, oldest first, newest page first when `before` is omitted (same cursor rules as channel messages: message id or RFC 3339 timestamp). 400 for a self-DM, malformed id/cursor or blank peer; 404 for an unknown peer. |
| POST   | `/api/dms/{peer_id}`               | Body `{content}`. Stores the message and returns 201 `DirectMessage`. 400 for self-DM, blank/oversized content or an unknown peer; 401 without a bearer token. |

`DirectMessage` is `{id, sender_id, recipient_id, content, created_at}`. The
WebSocket `send_direct_message` event follows the same rules and pushes
`direct_message_created` to both parties.

### Example

```bash
curl -X POST http://127.0.0.1:8080/api/auth/register \
  -H 'content-type: application/json' \
  -d '{"username":"alice","email":"alice@example.com","password":"password123"}'

TOKEN=paste_the_token_here

curl -X POST http://127.0.0.1:8080/api/guilds \
  -H "authorization: Bearer TOKEN" \
  -H 'content-type: application/json' \
  -d '{"name":"My Guild"}'

curl -X POST http://127.0.0.1:8080/api/channels/CHANNEL_ID/messages \
  -H "authorization: Bearer TOKEN" \
  -H 'content-type: application/json' \
  -d '{"content":"hello world"}'
```

The WebSocket gateway (`GET /ws`) is implemented in `crates/server/src/ws`:
a client sends a first `Authenticate` frame carrying its JWT, then publishes
and subscribes to events over the socket. This REST layer stays independent
and works without any live WebSocket connection.

## Permissions

`discord_shared::Permissions` is a `bitflags` u64 with Discord-compatible bits
(`CREATE_GUILD` through `ADMINISTRATOR`). Check them with
`permissions.can(Permissions::MANAGE_MESSAGES)` or `permissions.has_any(...)`.
`ADMINISTRATOR` implies every other permission.

Guild ownership is carried by `guilds.owner_id`; the guild owner resolves to
the full permission set (`Permissions::all()`), while other members receive
the default member set (`permissions::member_permissions()`): read history,
react, use commands, connect/speak in voice, embed links and attach files.

## Database schema

`crates/server/migrations/001_initial_schema.sql` creates the base schema.
`002_add_password_hash.sql` adds the `users.password_hash` column (Argon2id PHC
strings) and `003_unique_channel_names.sql` adds a partial unique index on
`(guild_id, name)` so guild channel names are unique at the database level.

Schema contents:

* `users` (including the password hash, never returned by the API)
* `guilds`
* `guild_members` (with a JSON `roles` array)
* `channels` (`guild_id` nullable for DM channels)
* `messages` (attachments as a JSON array, self-referencing reply)
* `direct_messages`

SQLx runs these migrations automatically on startup and stores their state in
`_sqlx_migrations`.

## Running the desktop client

```
cargo run -p discord-client
```

The client defaults to `ws://127.0.0.1:8080/ws`; override it with
`DISCORD_SERVER_URL` or by editing the URL on the sign-in screen. Sign up,
create a guild (a `#general` channel is created for you), then use the Discord
Home/DM button in the guild rail to open the DM list. Click **+** to start a new
direct message by username, pick a conversation to open the thread, and type in
the composer. Guild channels and DMs share the same center view and input; live
messages, conversation previews and typing indicators update from the gateway.
The server must already be running for the client to connect.

## Status

* **01 — foundation:** workspace, shared models/protocol, database schema and
  repository layer, configuration and error handling.
* **02 — authentication & REST API (this task):** Argon2id password hashing,
  HS256 JWT issuance/verification, the `AuthUser` extractor, and the guild,
  channel and message REST endpoints with permission checks. Covered by 15
  integration tests plus the repository tests; `cargo check --workspace` and
  `cargo test --workspace` pass with zero warnings.
* **03 — real-time WebSocket gateway:** `GET /ws` upgrade with a JWT
  authentication handshake, a connection hub with per-connection refcounting
  (so a user with two tabs is one online presence), guild subscriptions,
  presence announcements on connect/disconnect, message and typing
  broadcasts, channel history over the socket and ping/pong. Covered by 9
  end-to-end integration tests and 6 hub unit tests; `cargo test --workspace`
  passes with zero warnings.
* **04 — desktop client:** `crates/client` is an egui/eframe 0.29.1 desktop app
  with login/register, guild rail, channel sidebar, chat with history and live
  messages, member roster, guild/channel creation, and a tokio worker (REST +
  WebSocket with reconnect) so the UI stays responsive. Covered by 3
  end-to-end worker tests against a real server.
* **05 — DMs, UI polish & docs (this task):** DM REST endpoints and WebSocket
  `send_direct_message` with persistence and fan-out, the client's DM sidebar
  (conversation list, previews, "start new DM by username" modal) and DM chat
  thread, and this documentation. `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets` and `cargo test --workspace` pass
  with zero warnings.