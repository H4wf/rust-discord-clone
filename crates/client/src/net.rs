//! Async background worker: REST and WebSocket client for the egui UI.
//!
//! The UI thread never performs I/O. It sends [`Command`]s through an
//! unbounded channel and drains [`Event`]s once per frame. A dedicated task
//! owns the WebSocket connection, reconnects with exponential backoff, and
//! streams [`ServerEvent`]s back to the UI. Every REST call happens here so
//! the interface stays responsive during login, history loads and
//! guild/channel creation.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use discord_shared::models::{
    Channel, ChannelType, DirectMessage, DmDirectory, Guild, GuildMember, Message, User,
};
use discord_shared::protocol::{ClientEvent, ServerEvent};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use uuid::Uuid;

use crate::config::ClientConfig;

/// Number of messages requested from the history endpoint per page.
const HISTORY_LIMIT: u32 = 50;

/// A request from the UI to the background worker.
#[derive(Debug, Clone)]
pub enum Command {
    /// Log in with an email address or username plus a password.
    Login {
        identifier: String,
        password: String,
    },
    /// Create an account and immediately sign in with it.
    Register {
        username: String,
        email: String,
        password: String,
        display_name: Option<String>,
    },
    /// Create a guild and open its default `#general` channel.
    CreateGuild { name: String },
    /// Join an existing guild by id and open it.
    JoinGuild { guild_id: String },
    /// Switch to a guild, optionally opening a specific channel.
    SelectGuild {
        guild_id: String,
        channel_id: Option<String>,
    },
    /// Load the history of a channel inside the already-selected guild.
    SelectChannel {
        guild_id: String,
        channel_id: String,
    },
    /// Create a text channel in a guild and open it.
    CreateChannel { guild_id: String, name: String },
    /// Send a message to a channel (WebSocket when connected, REST otherwise).
    SendMessage { channel_id: String, content: String },
    /// Send a direct message to a user (WebSocket when connected, REST otherwise).
    SendDirectMessage {
        recipient_id: String,
        content: String,
    },
    /// Load the DM directory: conversations, and/or users matching `query`.
    LoadDmConversations { query: Option<String> },
    /// Open a DM conversation and load its history.
    SelectDm { peer_id: String },
    /// Search users by username/display name for the "start new DM" modal.
    SearchDmUsers { query: String },
    /// Announce that the user is typing in a channel.
    Typing { channel_id: String },
    /// Re-fetch the current guild, channel and roster after a reconnect.
    ReloadCurrent,
    /// Close the WebSocket and forget the bearer token.
    Logout,
}

/// A notification from the background worker to the UI.
#[derive(Debug, Clone)]
pub enum Event {
    /// The REST login/register response succeeded; the user can now use the app.
    Authenticated { user: User },
    /// The server rejected credentials, a token or an action.
    AuthError(String),
    /// The worker dropped the session (logout or fatal auth error).
    LoggedOut,
    /// The user's guild list changed (login, create, join or refresh).
    GuildsLoaded(Vec<Guild>),
    /// A guild's channels, roster and the selected channel's history are ready.
    GuildLoaded {
        guild: Guild,
        channel_id: Uuid,
        channels: Vec<Channel>,
        members: Vec<GuildMember>,
        messages: Vec<Message>,
    },
    /// The history of one channel was loaded.
    MessagesLoaded {
        channel_id: Uuid,
        messages: Vec<Message>,
    },
    /// The DM directory (conversations and/or user search results) was loaded.
    DmConversations(DmDirectory),
    /// The history of one direct-message conversation was loaded.
    DmHistory {
        peer_id: Uuid,
        messages: Vec<DirectMessage>,
    },
    /// A user search for the "start new DM" modal returned matches.
    DmSearch(Vec<User>),
    /// A raw server event from the WebSocket.
    Server(ServerEvent),
    /// Transient information for the status bar.
    Status(String),
    /// The WebSocket reconnected after a drop.
    Resumed,
    /// The WebSocket is connected and authenticated.
    Connected,
    /// The WebSocket is gone.
    Disconnected,
    /// A request failed; show the message in an error banner.
    Error(String),
}

/// Handle to the background worker, owned by the UI.
pub struct Net {
    commands: UnboundedSender<Command>,
    events: UnboundedReceiver<Event>,
}

impl Net {
    /// Spawn the worker on the current tokio runtime.
    pub fn spawn(config: ClientConfig) -> Self {
        Self::spawn_on(Handle::current(), config)
    }

    /// Spawn the worker on an explicit runtime handle (used by the GUI).
    pub fn spawn_on(handle: Handle, config: ClientConfig) -> Self {
        let (commands, command_rx) = unbounded_channel();
        let (events, event_rx) = unbounded_channel();
        handle.spawn(worker(command_rx, events, config));

        Self {
            commands,
            events: event_rx,
        }
    }

    /// Receive the next event from the worker.
    ///
    /// The UI drains events in batches with [`Net::drain`]; this convenience
    /// method yields one event at a time and is used by the integration tests.
    pub async fn recv(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Queue a command for the worker. Dropping the handle is the only way to
    /// shut the worker down, which happens with the UI.
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Drain every event that has arrived, without blocking the UI thread.
    pub fn drain(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        events
    }
}

/// Outbound sender for one WebSocket session plus its connection flag.
struct WsHandle {
    sender: UnboundedSender<ClientEvent>,
    connected: Arc<AtomicBool>,
}

/// Shared state of the worker task. The UI never sees this directly.
struct Worker {
    http: reqwest::Client,
    events: UnboundedSender<Event>,
    config: ClientConfig,
    token: Option<String>,
    guilds: Vec<Guild>,
    guilds_by_id: HashMap<Uuid, Guild>,
    members_by_guild: HashMap<Uuid, Vec<GuildMember>>,
    last_channel_by_guild: HashMap<Uuid, Uuid>,
    current_guild: Option<Uuid>,
    current_channel: Option<Uuid>,
    ws: Option<WsHandle>,
}

/// Run the worker loop: dispatch commands, refresh state, send events.
async fn worker(
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<Event>,
    config: ClientConfig,
) {
    let mut worker = Worker {
        http: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .expect("the HTTP client configuration is valid"),
        events,
        config,
        token: None,
        guilds: Vec::new(),
        guilds_by_id: HashMap::new(),
        members_by_guild: HashMap::new(),
        last_channel_by_guild: HashMap::new(),
        current_guild: None,
        current_channel: None,
        ws: None,
    };

    while let Some(command) = commands.recv().await {
        match command {
            Command::Login {
                identifier,
                password,
            } => worker.login(&identifier, &password).await,
            Command::Register {
                username,
                email,
                password,
                display_name,
            } => {
                worker
                    .register(&username, &email, &password, display_name)
                    .await
            }
            Command::CreateGuild { name } => worker.create_guild(&name).await,
            Command::JoinGuild { guild_id } => worker.join_guild(&guild_id).await,
            Command::SelectGuild {
                guild_id,
                channel_id,
            } => {
                let guild_id = match Uuid::parse_str(&guild_id) {
                    Ok(id) => id,
                    Err(_) => {
                        let _ = worker
                            .events
                            .send(Event::Error("Invalid guild id.".to_string()));
                        continue;
                    }
                };
                let channel_id = channel_id
                    .map(|id| Uuid::parse_str(&id))
                    .transpose()
                    .ok()
                    .flatten();
                worker.select_guild(guild_id, channel_id).await;
            }
            Command::SelectChannel {
                guild_id,
                channel_id,
            } => {
                let guild_id = Uuid::parse_str(&guild_id);
                let channel_id = Uuid::parse_str(&channel_id);
                match (guild_id, channel_id) {
                    (Ok(guild_id), Ok(channel_id)) => {
                        worker.select_channel(guild_id, channel_id).await
                    }
                    _ => {
                        let _ = worker
                            .events
                            .send(Event::Error("Invalid channel id.".to_string()));
                    }
                }
            }
            Command::CreateChannel { guild_id, name } => {
                if let Ok(guild_id) = Uuid::parse_str(&guild_id) {
                    worker.create_channel(guild_id, &name).await;
                }
            }
            Command::SendMessage {
                channel_id,
                content,
            } => {
                if let Ok(channel_id) = Uuid::parse_str(&channel_id) {
                    worker.send_message(channel_id, &content).await;
                }
            }
            Command::SendDirectMessage {
                recipient_id,
                content,
            } => {
                if let Ok(recipient_id) = Uuid::parse_str(&recipient_id) {
                    worker.send_direct_message(recipient_id, &content).await;
                }
            }
            Command::LoadDmConversations { query } => {
                worker.load_dm_conversations(query.as_deref()).await;
            }
            Command::SelectDm { peer_id } => match Uuid::parse_str(&peer_id) {
                Ok(peer_id) => worker.select_dm(peer_id).await,
                Err(_) => {
                    let _ = worker
                        .events
                        .send(Event::Error("Invalid direct-message peer id.".to_string()));
                }
            },
            Command::SearchDmUsers { query } => worker.search_dm_users(&query).await,
            Command::Typing { channel_id } => {
                if let Ok(channel_id) = Uuid::parse_str(&channel_id) {
                    worker.typing(channel_id).await;
                }
            }
            Command::ReloadCurrent => worker.reload_current().await,
            Command::Logout => worker.logout(),
        }
    }
}

impl Worker {
    // ----------------------------------------------------------- auth -----

    async fn login(&mut self, identifier: &str, password: &str) {
        let result = self
            .post_json_anonymous::<AuthResponse, _>(
                "/api/auth/login",
                &serde_json::json!({ "identifier": identifier, "password": password }),
            )
            .await;

        match result {
            Ok(auth) => self.authenticate(auth).await,
            Err(err) => {
                let _ = self.events.send(Event::AuthError(err));
            }
        }
    }

    async fn register(
        &mut self,
        username: &str,
        email: &str,
        password: &str,
        display_name: Option<String>,
    ) {
        let mut body = serde_json::json!({
            "username": username,
            "email": email,
            "password": password,
        });
        if let Some(display_name) = display_name {
            body["display_name"] = serde_json::Value::String(display_name);
        }

        match self
            .post_json_anonymous::<AuthResponse, _>("/api/auth/register", &body)
            .await
        {
            Ok(auth) => self.authenticate(auth).await,
            Err(err) => {
                let _ = self.events.send(Event::AuthError(err));
            }
        }
    }

    /// Store the credentials, open the WebSocket and load the guild list.
    async fn authenticate(&mut self, auth: AuthResponse) {
        self.token = Some(auth.token);
        self.start_websocket();
        let _ = self.events.send(Event::Authenticated { user: auth.user });
        self.refresh_guilds(None).await;
        self.load_dm_conversations(None).await;
    }

    /// Open (or reopen) the persistent WebSocket session.
    fn start_websocket(&mut self) {
        if self.ws.is_some() {
            return;
        }

        let Some(token) = self.token.clone() else {
            return;
        };

        let (sender, receiver) = unbounded_channel();
        let connected = Arc::new(AtomicBool::new(false));
        let ws_url = self.config.ws_url.clone();
        let events = self.events.clone();
        let connected_flag = connected.clone();

        tokio::spawn(run_websocket(
            token,
            ws_url,
            receiver,
            events,
            connected_flag,
        ));

        self.ws = Some(WsHandle { sender, connected });
    }

    // --------------------------------------------------------- guilds ------

    /// Reload the guild list and optionally open one of them.
    async fn refresh_guilds(&mut self, select: Option<Uuid>) {
        match self.get_json::<Vec<Guild>>("/api/guilds").await {
            Ok(guilds) => {
                self.guilds = guilds.clone();
                self.guilds_by_id = guilds
                    .iter()
                    .map(|guild| (guild.id, guild.clone()))
                    .collect();

                let _ = self.events.send(Event::GuildsLoaded(guilds));

                let target = select.or_else(|| self.guilds.first().map(|guild| guild.id));
                if let Some(guild_id) = target {
                    self.select_guild(guild_id, None).await;
                }
            }
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
            }
        }
    }

    /// Load a guild's channels and roster, then the history of one channel.
    async fn select_guild(&mut self, guild_id: Uuid, preferred_channel: Option<Uuid>) {
        let Some(guild) = self.guilds_by_id.get(&guild_id).cloned() else {
            let _ = self.events.send(Event::Error(
                "That server is no longer available.".to_string(),
            ));
            return;
        };

        let channels = match self
            .get_json::<Vec<Channel>>(&format!("/api/guilds/{guild_id}/channels"))
            .await
        {
            Ok(channels) => channels,
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
                return;
            }
        };

        if channels.is_empty() {
            let _ = self
                .events
                .send(Event::Error("This server has no channels yet.".to_string()));
            return;
        }

        let members = match self
            .get_json::<Vec<GuildMember>>(&format!("/api/guilds/{guild_id}/members"))
            .await
        {
            Ok(members) => members,
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
                return;
            }
        };

        self.members_by_guild.insert(guild_id, members.clone());

        let channel_id = preferred_channel
            .filter(|id| channels.iter().any(|channel| channel.id == *id))
            .or_else(|| self.last_channel_by_guild.get(&guild_id).copied())
            .and_then(|id| channels.iter().find(|channel| channel.id == id).map(|_| id))
            .or_else(|| {
                channels
                    .iter()
                    .find(|channel| matches!(channel.kind, ChannelType::Text))
                    .map(|channel| channel.id)
            })
            .or_else(|| channels.first().map(|channel| channel.id));

        let messages = match channel_id {
            Some(id) => match self.fetch_history(id).await {
                Ok(messages) => {
                    self.last_channel_by_guild.insert(guild_id, id);
                    messages
                }
                Err(err) => {
                    let _ = self.events.send(Event::Error(err));
                    Vec::new()
                }
            },
            None => Vec::new(),
        };

        self.current_guild = Some(guild_id);
        self.current_channel = channel_id;

        let channel_id = match channel_id {
            Some(id) => id,
            None => {
                let _ = self
                    .events
                    .send(Event::Error("This server has no channels yet.".to_string()));
                return;
            }
        };

        let _ = self.events.send(Event::GuildLoaded {
            guild,
            channel_id,
            channels,
            members,
            messages,
        });
    }

    /// Load the history of one channel. When the guild differs, reload it first.
    async fn select_channel(&mut self, guild_id: Uuid, channel_id: Uuid) {
        if self.current_guild != Some(guild_id) {
            self.select_guild(guild_id, Some(channel_id)).await;
            return;
        }

        match self.fetch_history(channel_id).await {
            Ok(messages) => {
                self.current_channel = Some(channel_id);
                self.last_channel_by_guild.insert(guild_id, channel_id);
                let _ = self.events.send(Event::MessagesLoaded {
                    channel_id,
                    messages,
                });
            }
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
            }
        }
    }

    async fn create_guild(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            let _ = self
                .events
                .send(Event::Error("Server name cannot be empty.".to_string()));
            return;
        }

        let guild: Guild = match self
            .post_json::<Guild, _>("/api/guilds", &serde_json::json!({ "name": name }))
            .await
        {
            Ok(guild) => guild,
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
                return;
            }
        };

        let guild_id = guild.id;
        self.guilds_by_id.insert(guild_id, guild.clone());
        if !self.guilds.iter().any(|existing| existing.id == guild_id) {
            self.guilds.push(guild);
        }

        self.refresh_guilds(Some(guild_id)).await;
        self.notify_ws(ClientEvent::JoinGuild { guild_id });
    }

    async fn join_guild(&mut self, guild_id: &str) {
        let Ok(guild_id) = Uuid::parse_str(guild_id) else {
            let _ = self
                .events
                .send(Event::Error("That is not a valid server id.".to_string()));
            return;
        };

        let guild: Guild = match self
            .post_json::<Guild, _>(
                &format!("/api/guilds/{guild_id}/join"),
                &serde_json::json!({}),
            )
            .await
        {
            Ok(guild) => guild,
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
                return;
            }
        };

        let guild_id = guild.id;
        self.guilds_by_id.insert(guild_id, guild.clone());
        if !self.guilds.iter().any(|existing| existing.id == guild_id) {
            self.guilds.push(guild);
        }

        self.refresh_guilds(Some(guild_id)).await;
        self.notify_ws(ClientEvent::JoinGuild { guild_id });
    }

    async fn create_channel(&mut self, guild_id: Uuid, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            let _ = self
                .events
                .send(Event::Error("Channel name cannot be empty.".to_string()));
            return;
        }

        let created: Channel = match self
            .post_json::<Channel, _>(
                &format!("/api/guilds/{guild_id}/channels"),
                &serde_json::json!({ "name": name, "kind": "text" }),
            )
            .await
        {
            Ok(channel) => channel,
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
                return;
            }
        };

        let channels = match self
            .get_json::<Vec<Channel>>(&format!("/api/guilds/{guild_id}/channels"))
            .await
        {
            Ok(channels) => channels,
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
                return;
            }
        };

        let members = match self.members_by_guild.get(&guild_id) {
            Some(members) => members.clone(),
            None => match self
                .get_json::<Vec<GuildMember>>(&format!("/api/guilds/{guild_id}/members"))
                .await
            {
                Ok(members) => {
                    self.members_by_guild.insert(guild_id, members.clone());
                    members
                }
                Err(err) => {
                    let _ = self.events.send(Event::Error(err));
                    return;
                }
            },
        };

        let Some(guild) = self.guilds_by_id.get(&guild_id).cloned() else {
            let _ = self.events.send(Event::Error(
                "That server is no longer available.".to_string(),
            ));
            return;
        };

        self.last_channel_by_guild.insert(guild_id, created.id);
        self.current_guild = Some(guild_id);
        self.current_channel = Some(created.id);

        let messages = self.fetch_history(created.id).await.unwrap_or_default();

        let _ = self.events.send(Event::GuildLoaded {
            guild,
            channel_id: created.id,
            channels,
            members,
            messages,
        });
    }

    // ------------------------------------------------------- messages ------

    async fn send_message(&mut self, channel_id: Uuid, content: &str) {
        let content = content.trim();
        if content.is_empty() {
            return;
        }

        let connected = self
            .ws
            .as_ref()
            .is_some_and(|ws| ws.connected.load(Ordering::SeqCst));

        if connected {
            if let Some(ws) = &self.ws {
                if ws
                    .sender
                    .send(ClientEvent::SendMessage {
                        channel_id,
                        content: content.to_string(),
                    })
                    .is_ok()
                {
                    return;
                }
            }
        }

        if let Err(err) = self.send_message_rest(channel_id, content).await {
            let _ = self.events.send(Event::Error(err));
        }
    }

    async fn send_message_rest(&mut self, channel_id: Uuid, content: &str) -> Result<(), String> {
        let message: Message = self
            .post_json::<Message, _>(
                &format!("/api/channels/{channel_id}/messages"),
                &serde_json::json!({ "content": content }),
            )
            .await?;

        let _ = self
            .events
            .send(Event::Server(ServerEvent::MessageCreated { message }));
        Ok(())
    }

    // ------------------------------------------------------- direct messages -----

    /// Load the DM directory. With a query the response also contains matching
    /// users; without one it contains the caller's conversations.
    async fn load_dm_conversations(&mut self, query: Option<&str>) {
        let path = match query.map(str::trim).filter(|term| !term.is_empty()) {
            Some(term) => format!("/api/dms/conversations?query={}", encode_query(term)),
            None => "/api/dms/conversations".to_string(),
        };

        match self.get_json::<DmDirectory>(&path).await {
            Ok(directory) => {
                let _ = self.events.send(Event::DmConversations(directory));
            }
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
            }
        }
    }

    /// Load the history of a DM conversation.
    async fn select_dm(&mut self, peer_id: Uuid) {
        match self.fetch_dm_history(peer_id).await {
            Ok(messages) => {
                let _ = self.events.send(Event::DmHistory { peer_id, messages });
            }
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
            }
        }
    }

    /// Search users for the "start new DM" modal.
    async fn search_dm_users(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            let _ = self.events.send(Event::DmSearch(Vec::new()));
            return;
        }

        match self
            .get_json::<DmDirectory>(&format!(
                "/api/dms/conversations?query={}",
                encode_query(query)
            ))
            .await
        {
            Ok(directory) => {
                let _ = self.events.send(Event::DmSearch(directory.users));
            }
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
            }
        }
    }

    /// Send a direct message over the gateway when connected, otherwise via
    /// REST. Either way the UI receives a `DirectMessageCreated` event so the
    /// thread updates exactly once.
    async fn send_direct_message(&mut self, recipient_id: Uuid, content: &str) {
        let content = content.trim();
        if content.is_empty() {
            return;
        }

        let connected = self
            .ws
            .as_ref()
            .is_some_and(|ws| ws.connected.load(Ordering::SeqCst));

        if connected {
            if let Some(ws) = &self.ws {
                if ws
                    .sender
                    .send(ClientEvent::SendDirectMessage {
                        recipient_id,
                        content: content.to_string(),
                    })
                    .is_ok()
                {
                    return;
                }
            }
        }

        match self.send_direct_message_rest(recipient_id, content).await {
            Ok(message) => {
                let _ = self
                    .events
                    .send(Event::Server(ServerEvent::DirectMessageCreated { message }));
            }
            Err(err) => {
                let _ = self.events.send(Event::Error(err));
            }
        }
    }

    async fn send_direct_message_rest(
        &self,
        recipient_id: Uuid,
        content: &str,
    ) -> Result<DirectMessage, String> {
        self.post_json::<DirectMessage, _>(
            &format!("/api/dms/{recipient_id}"),
            &serde_json::json!({ "content": content }),
        )
        .await
    }

    async fn fetch_dm_history(&self, peer_id: Uuid) -> Result<Vec<DirectMessage>, String> {
        self.get_json(&format!("/api/dms/{peer_id}?limit={HISTORY_LIMIT}"))
            .await
    }

    /// Send an event over the gateway when the socket is up.
    fn notify_ws(&self, event: ClientEvent) {
        let connected = self
            .ws
            .as_ref()
            .is_some_and(|ws| ws.connected.load(Ordering::SeqCst));
        if connected {
            if let Some(ws) = &self.ws {
                let _ = ws.sender.send(event);
            }
        }
    }

    async fn typing(&mut self, channel_id: Uuid) {
        let connected = self
            .ws
            .as_ref()
            .is_some_and(|ws| ws.connected.load(Ordering::SeqCst));

        if connected {
            if let Some(ws) = &self.ws {
                let _ = ws.sender.send(ClientEvent::TypingStart { channel_id });
            }
        }
    }

    async fn fetch_history(&self, channel_id: Uuid) -> Result<Vec<Message>, String> {
        self.get_json(&format!(
            "/api/channels/{channel_id}/messages?limit={HISTORY_LIMIT}"
        ))
        .await
    }

    /// Re-fetch the current guild, channel and roster (after a reconnect).
    async fn reload_current(&mut self) {
        let Some(guild_id) = self.current_guild else {
            return;
        };
        self.select_guild(guild_id, self.current_channel).await;
        self.load_dm_conversations(None).await;
    }

    // -------------------------------------------------------- logout ------

    fn logout(&mut self) {
        self.token = None;
        self.ws = None;
        self.guilds.clear();
        self.guilds_by_id.clear();
        self.members_by_guild.clear();
        self.last_channel_by_guild.clear();
        self.current_guild = None;
        self.current_channel = None;
        let _ = self.events.send(Event::LoggedOut);
    }

    // ---------------------------------------------------------- http --------

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.config.server_url.trim_end_matches('/'), path)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let token = self
            .token
            .clone()
            .ok_or_else(|| "You are not signed in.".to_string())?;

        let response = self
            .http
            .get(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|err| format!("Request failed: {err}"))?;

        Self::decode(response).await
    }

    async fn post_json<T: serde::de::DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let token = self
            .token
            .clone()
            .ok_or_else(|| "You are not signed in.".to_string())?;

        let response = self
            .http
            .post(self.url(path))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .map_err(|err| format!("Request failed: {err}"))?;

        Self::decode(response).await
    }

    /// POST to a public endpoint (login/register) without a bearer token.
    async fn post_json_anonymous<T: serde::de::DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, String> {
        let response = self
            .http
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .map_err(|err| format!("Request failed: {err}"))?;

        Self::decode(response).await
    }

    /// Decode a response, surfacing the server's `{code, message}` body on
    /// errors instead of a raw HTTP status.
    async fn decode<T: serde::de::DeserializeOwned>(
        response: reqwest::Response,
    ) -> Result<T, String> {
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| format!("Request failed: {err}"))?;

        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map_err(|err| format!("Unexpected server response: {err}"));
        }

        let message = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|body| {
                body.get("message")
                    .and_then(|message| message.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("The server returned HTTP {status}."));

        Err(message)
    }
}

/// Percent-encode a query value so arbitrary usernames (spaces, `&`, `#`)
/// survive in a URL path/query component.
fn encode_query(value: &str) -> String {
    const SAFE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if SAFE.contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Shape of the login/register responses from the REST API.
#[derive(Debug, Deserialize)]
struct AuthResponse {
    token: String,
    user: User,
}

/// Run the WebSocket connection for one token, reconnecting with backoff.
///
/// The loop ends permanently when the inbound command channel is closed
/// (the user logged out) or when the server rejects the token.
async fn run_websocket(
    token: String,
    url: String,
    mut inbound: UnboundedReceiver<ClientEvent>,
    events: UnboundedSender<Event>,
    connected: Arc<AtomicBool>,
) {
    let mut backoff = Duration::from_secs(1);

    loop {
        connected.store(false, Ordering::SeqCst);

        let socket = match tokio_tungstenite::connect_async(&url).await {
            Ok((socket, _response)) => socket,
            Err(err) => {
                let _ = events.send(Event::Disconnected);
                let _ = events.send(Event::Status(format!(
                    "Unable to reach the WebSocket server: {err}"
                )));
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            }
        };

        let mut socket = socket;
        let authenticate = ClientEvent::Authenticate {
            token: token.clone(),
        };
        let payload = match serde_json::to_string(&authenticate) {
            Ok(payload) => payload,
            Err(err) => {
                let _ = events.send(Event::Error(err.to_string()));
                return;
            }
        };

        if socket.send(WsMessage::Text(payload)).await.is_err() {
            drop(socket);
            continue;
        }

        connected.store(true, Ordering::SeqCst);

        let (mut write, mut read) = socket.split();
        let mut pings = tokio::time::interval(Duration::from_secs(20));
        pings.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut fatal: Option<String> = None;

        'session: loop {
            tokio::select! {
                frame = read.next() => {
                    match frame {
                        Some(Ok(WsMessage::Text(text))) => {
                            match serde_json::from_str::<ServerEvent>(&text) {
                                Ok(event) => {
                                    if let ServerEvent::Error { code, message } = &event {
                                        if matches!(
                                            code.as_str(),
                                            "unauthorized"
                                                | "invalid_handshake"
                                                | "handshake_timeout"
                                        ) {
                                            fatal = Some(message.clone());
                                            break 'session;
                                        }
                                    }

                                    if matches!(event, ServerEvent::Authenticated { .. }) {
                                        let _ = events.send(Event::Connected);
                                    }

                                    let _ = events.send(Event::Server(event));
                                }
                                Err(err) => {
                                    let _ = events.send(Event::Status(format!(
                                        "Ignoring malformed server frame: {err}"
                                    )));
                                }
                            }
                        }
                        Some(Ok(WsMessage::Close(_))) => break 'session,
                        Some(Ok(WsMessage::Ping(payload))) => {
                            if write.send(WsMessage::Pong(payload)).await.is_err() {
                                break 'session;
                            }
                        }
                        Some(Ok(_)) => {}
                        Some(Err(err)) => {
                            let _ = events.send(Event::Disconnected);
                            let _ = events
                                .send(Event::Status(format!("WebSocket error: {err}")));
                            break 'session;
                        }
                        None => {
                            let _ = events.send(Event::Disconnected);
                            break 'session;
                        }
                    }
                }
                incoming = inbound.recv() => {
                    match incoming {
                        Some(event) => {
                            let payload = match serde_json::to_string(&event) {
                                Ok(payload) => payload,
                                Err(err) => {
                                    let _ = events.send(Event::Error(err.to_string()));
                                    continue;
                                }
                            };

                            if write.send(WsMessage::Text(payload)).await.is_err() {
                                break 'session;
                            }
                        }
                        None => return, // the worker logged out
                    }
                }
                _ = pings.tick() => {
                    let ping = ClientEvent::Ping {
                        timestamp: chrono::Utc::now(),
                    };
                    let payload = match serde_json::to_string(&ping) {
                        Ok(payload) => payload,
                        Err(err) => {
                            let _ = events.send(Event::Error(err.to_string()));
                            continue;
                        }
                    };

                    if write.send(WsMessage::Text(payload)).await.is_err() {
                        break 'session;
                    }
                }
            }
        }

        drop(write);
        connected.store(false, Ordering::SeqCst);

        if let Some(message) = fatal {
            let _ = events.send(Event::Disconnected);
            let _ = events.send(Event::AuthError(message));
            return;
        }

        if inbound.is_closed() {
            return;
        }

        let _ = events.send(Event::Disconnected);
        let _ = events.send(Event::Resumed);

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}
