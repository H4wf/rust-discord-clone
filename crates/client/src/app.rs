//! UI state and event handling for the desktop client.
//!
//! The [`App`] owns the persistent session (guilds, channels, roster and the
//! open channel's history) and applies the events delivered by the network
//! worker. It performs no I/O itself; all actions are queued as commands.

use std::collections::HashMap;

use discord_shared::models::{
    Channel, DirectMessage, DmConversation, Guild, GuildMember, Message, User, UserStatus,
};
use discord_shared::protocol::ServerEvent;
use eframe::egui;
use uuid::Uuid;

use crate::config::ClientConfig;
use crate::net::{Command, Event, Net};

/// Which screen is currently visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Auth,
    Main,
}

/// The login/register tab on the auth screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthTab {
    Login,
    Register,
}

/// Transient error/info banner shown under the status bar.
#[derive(Debug, Clone)]
struct Banner {
    text: String,
    until: f64,
}

/// Login and registration form state.
#[derive(Debug, Clone)]
pub struct AuthForm {
    pub tab: AuthTab,
    pub identifier: String,
    pub password: String,
    pub username: String,
    pub email: String,
    pub display_name: String,
    pub server_url: String,
    pub error: Option<String>,
    pub busy: bool,
}

impl Default for AuthForm {
    fn default() -> Self {
        Self {
            tab: AuthTab::Login,
            identifier: String::new(),
            password: String::new(),
            username: String::new(),
            email: String::new(),
            display_name: String::new(),
            server_url: ClientConfig::local().server_url,
            error: None,
            busy: false,
        }
    }
}

/// Modal for creating a guild or joining one by id/link.
#[derive(Debug, Clone)]
pub struct GuildModal {
    pub tab: GuildModalTab,
    pub name: String,
    pub guild_id: String,
    pub error: Option<String>,
}

/// The two actions offered by the guild rail's "+" button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuildModalTab {
    Create,
    Join,
}

/// Modal for creating a text channel in the selected guild.
#[derive(Debug, Clone)]
pub struct ChannelModal {
    pub guild_id: Uuid,
    pub name: String,
    pub error: Option<String>,
}

/// Modal for starting a direct message by username.
#[derive(Debug, Clone, Default)]
pub struct DmModal {
    pub query: String,
    pub error: Option<String>,
}

/// The desktop application state.
pub struct App {
    /// Keeps the worker runtime alive for as long as the window exists.
    runtime: tokio::runtime::Runtime,
    config: ClientConfig,
    screen: Screen,
    pub auth: AuthForm,
    net: Option<Net>,
    user: Option<User>,
    pub guilds: Vec<Guild>,
    pub channels: Vec<Channel>,
    pub members: Vec<GuildMember>,
    pub messages: Vec<Message>,
    pub selected_guild: Option<Uuid>,
    pub selected_channel: Option<Uuid>,
    pub loading_channel: Option<Uuid>,
    pub draft: String,
    status: String,
    banner: Option<Banner>,
    typing: HashMap<(Uuid, Uuid), f64>,
    pub guild_modal: Option<GuildModal>,
    pub channel_modal: Option<ChannelModal>,
    pub dm_peer: Option<Uuid>,
    pub dm_mode: bool,
    pub dm_conversations: Vec<DmConversation>,
    pub dm_search: Vec<User>,
    pub dm_query: String,
    pub dm_modal: Option<DmModal>,
    pub dm_loading: bool,
    pub dm_messages: Vec<DirectMessage>,
    connected: bool,
    last_repaint: f64,
    pub follow: bool,
    pub draft_len: usize,
    pub last_typing_at: Option<f64>,
}

impl App {
    /// Build the app, spawn the network worker and show the auth screen.
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to start the async runtime");
        let config = ClientConfig::from_env();
        let net = Net::spawn_on(runtime.handle().clone(), config.clone());

        Self {
            runtime,
            config,
            screen: Screen::Auth,
            auth: AuthForm::default(),
            net: Some(net),
            user: None,
            guilds: Vec::new(),
            channels: Vec::new(),
            members: Vec::new(),
            messages: Vec::new(),
            selected_guild: None,
            selected_channel: None,
            loading_channel: None,
            draft: String::new(),
            status: "Signed out".to_string(),
            banner: None,
            typing: HashMap::new(),
            guild_modal: None,
            channel_modal: None,
            dm_mode: false,
            dm_conversations: Vec::new(),
            dm_search: Vec::new(),
            dm_query: String::new(),
            dm_modal: None,
            dm_loading: false,
            dm_messages: Vec::new(),
            connected: false,
            last_repaint: 0.0,
            follow: true,
            dm_peer: None,
            draft_len: 0,
            last_typing_at: None,
        }
    }

    /// egui entry point: drain worker events, update state, draw the UI.
    pub fn update_ui(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|input| input.time);

        if self.screen == Screen::Main && ctx.input(|input| input.smooth_scroll_delta.y != 0.0) {
            self.follow = false;
        }

        let mut received = false;
        if let Some(net) = &mut self.net {
            for event in net.drain() {
                received = true;
                self.apply(event, now);
            }
        }

        self.expire_banner(now);
        self.retain_typing(now);

        if received || self.needs_repaint(now) {
            ctx.request_repaint();
            self.last_repaint = now;
        }

        crate::ui::draw(self, ctx);
    }

    fn needs_repaint(&self, now: f64) -> bool {
        let dynamic = !self.typing.is_empty() || self.banner.is_some() || !self.connected;
        dynamic && now - self.last_repaint > 0.25
    }

    fn expire_banner(&mut self, now: f64) {
        if let Some(banner) = &self.banner {
            if now >= banner.until {
                self.banner = None;
            }
        }
    }

    fn retain_typing(&mut self, now: f64) {
        self.typing.retain(|_, started_at| now - *started_at < 8.0);
    }

    fn set_banner(&mut self, message: &str, now: f64) {
        self.banner = Some(Banner {
            text: message.to_string(),
            until: now + 8.0,
        });
    }

    // ----------------------------------------------------------- events ----

    fn apply(&mut self, event: Event, now: f64) {
        match event {
            Event::Authenticated { user } => {
                self.user = Some(user);
                self.screen = Screen::Main;
                self.auth.busy = false;
                self.auth.error = None;
            }
            Event::AuthError(message) => {
                self.auth.busy = false;
                if self.screen == Screen::Main {
                    self.sign_out();
                    self.auth.error = Some(message.clone());
                    self.set_banner(&message, now);
                } else {
                    self.auth.error = Some(message);
                }
            }
            Event::LoggedOut => self.sign_out(),
            Event::GuildsLoaded(guilds) => {
                self.guilds = guilds;
                if self.user.is_some() {
                    self.screen = Screen::Main;
                }
            }
            Event::GuildLoaded {
                guild,
                channel_id,
                channels,
                members,
                messages,
            } => {
                if !self.guilds.iter().any(|existing| existing.id == guild.id) {
                    self.guilds.push(guild.clone());
                }
                self.selected_guild = Some(guild.id);
                self.channels = channels;
                self.members = members;
                self.messages = messages;
                self.selected_channel = Some(channel_id);
                self.loading_channel = None;
                self.draft.clear();
                self.typing.clear();
                self.follow = true;
                self.screen = Screen::Main;
                self.auth.busy = false;
            }
            Event::MessagesLoaded {
                channel_id,
                messages,
            } => {
                if self.selected_channel == Some(channel_id) {
                    self.messages = messages;
                    self.loading_channel = None;
                    self.follow = true;
                }
            }
            Event::DmConversations(directory) => {
                self.dm_conversations = directory.conversations;
                self.dm_loading = false;
            }
            Event::DmHistory { peer_id, messages } => {
                if self.dm_peer == Some(peer_id) {
                    self.dm_messages = messages;
                    self.follow = true;
                    self.dm_loading = false;
                }
            }
            Event::DmSearch(users) => {
                self.dm_search = users;
                self.dm_loading = false;
            }
            Event::Server(event) => self.apply_server(event, now),
            Event::Status(message) => self.status = message,
            Event::Resumed => {
                self.connected = false;
                if let Some(net) = &self.net {
                    net.send(Command::ReloadCurrent);
                }
            }
            Event::Connected => self.connected = true,
            Event::Disconnected => self.connected = false,
            Event::Error(message) => self.set_banner(&message, now),
        }
    }

    fn apply_server(&mut self, event: ServerEvent, now: f64) {
        match event {
            ServerEvent::MessageCreated { message } => {
                if self.selected_channel == Some(message.channel_id)
                    && !self
                        .messages
                        .iter()
                        .any(|existing| existing.id == message.id)
                {
                    self.messages.push(message);
                    self.messages.sort_by_key(|message| message.created_at);
                }
            }
            ServerEvent::History { messages } => {
                if messages
                    .first()
                    .is_some_and(|message| Some(message.channel_id) == self.selected_channel)
                {
                    self.messages = messages;
                    self.loading_channel = None;
                }
            }
            ServerEvent::PresenceUpdate { user_id, status } => {
                if let Some(member) = self
                    .members
                    .iter_mut()
                    .find(|member| member.user_id == user_id)
                {
                    member.status = status;
                }
            }
            ServerEvent::UserTyping {
                user_id,
                channel_id,
            } => {
                if Some(channel_id) == self.selected_channel {
                    self.typing.insert((channel_id, user_id), now);
                }
            }
            ServerEvent::Authenticated { user } => self.user = Some(user),
            ServerEvent::Error { message, .. } => {
                if self.screen == Screen::Main {
                    self.set_banner(&message, now);
                } else {
                    self.auth.error = Some(message);
                }
            }
            ServerEvent::GuildCreated { guild } => {
                if !self.guilds.iter().any(|existing| existing.id == guild.id) {
                    self.guilds.push(guild);
                }
            }
            // The roster is authoritative from REST; a join is reflected by the
            // next guild refresh rather than by a partial member object.
            ServerEvent::MemberJoined { .. } => {}
            ServerEvent::DirectMessageCreated { message } => {
                let is_open_conversation = self
                    .dm_peer
                    .is_some_and(|peer| peer == message.sender_id || peer == message.recipient_id);

                if is_open_conversation {
                    if !self
                        .dm_messages
                        .iter()
                        .any(|existing| existing.id == message.id)
                    {
                        self.dm_messages.push(message.clone());
                        self.dm_messages.sort_by_key(|message| message.created_at);
                        self.follow = true;
                    }

                    let peer_is_known = self.dm_conversations.iter().any(|conversation| {
                        conversation.peer.id == message.sender_id
                            || conversation.peer.id == message.recipient_id
                    });

                    if peer_is_known {
                        if let Some(conversation) =
                            self.dm_conversations.iter_mut().find(|conversation| {
                                conversation.peer.id == message.sender_id
                                    || conversation.peer.id == message.recipient_id
                            })
                        {
                            conversation.last_message = Some(message.clone());
                        }
                    } else if self.dm_mode {
                        // The peer is not in the directory yet (for example the
                        // list was still loading): refresh it so the thread is
                        // reachable from the sidebar.
                        self.refresh_dm_conversations();
                    }
                } else {
                    self.set_banner("New direct message", now);
                }
            }
            ServerEvent::Pong { .. } => {}
        }
    }

    pub fn sign_out(&mut self) {
        if self.screen == Screen::Auth && self.user.is_none() {
            return;
        }

        if let Some(net) = &self.net {
            net.send(Command::Logout);
        }

        self.user = None;
        self.guilds.clear();
        self.channels.clear();
        self.members.clear();
        self.messages.clear();
        self.selected_guild = None;
        self.selected_channel = None;
        self.loading_channel = None;
        self.draft.clear();
        self.draft_len = 0;
        self.last_typing_at = None;
        self.typing.clear();
        self.guild_modal = None;
        self.channel_modal = None;
        self.dm_mode = false;
        self.dm_peer = None;
        self.dm_conversations.clear();
        self.dm_search.clear();
        self.dm_query.clear();
        self.dm_modal = None;
        self.dm_loading = false;
        self.dm_messages.clear();
        self.screen = Screen::Auth;
        self.auth.busy = false;
        self.auth.password.clear();
        self.auth.error = None;
        self.status = "Signed out".to_string();
        self.connected = false;
    }

    // ------------------------------------------------------------ actions ---

    /// Switch to a guild, optionally opening a specific channel.
    pub fn open_guild(&mut self, guild_id: Uuid, channel_id: Option<Uuid>) {
        if self.selected_guild == Some(guild_id)
            && channel_id.is_none()
            && !self.channels.is_empty()
        {
            return;
        }

        self.dm_mode = false;
        self.dm_peer = None;
        self.dm_messages.clear();
        self.dm_search.clear();
        self.dm_modal = None;
        self.dm_loading = false;
        self.selected_guild = Some(guild_id);
        self.selected_channel = channel_id;
        self.loading_channel = channel_id;
        self.follow = true;
        self.draft_len = 0;
        self.last_typing_at = None;
        self.channels.clear();
        self.members.clear();
        self.messages.clear();
        self.draft.clear();
        self.typing.clear();

        if let Some(net) = &self.net {
            net.send(Command::SelectGuild {
                guild_id: guild_id.to_string(),
                channel_id: channel_id.map(|id| id.to_string()),
            });
        }
    }

    /// Select a channel in the already-open guild (or switch guild first).
    pub fn select_channel(&mut self, channel_id: Uuid) {
        let Some(channel) = self
            .channels
            .iter()
            .find(|channel| channel.id == channel_id)
            .cloned()
        else {
            return;
        };

        let guild_id = channel
            .guild_id
            .unwrap_or_else(|| self.selected_guild.unwrap_or(channel_id));

        if self.selected_guild != Some(guild_id) {
            self.open_guild(guild_id, Some(channel_id));
            return;
        }

        if self.selected_channel == Some(channel_id) {
            return;
        }

        self.selected_channel = Some(channel_id);
        self.loading_channel = Some(channel_id);
        self.follow = true;
        self.draft_len = 0;
        self.last_typing_at = None;
        self.messages.clear();
        self.draft.clear();
        self.typing.clear();

        if let Some(net) = &self.net {
            net.send(Command::SelectChannel {
                guild_id: guild_id.to_string(),
                channel_id: channel_id.to_string(),
            });
        }
    }

    /// Toggle the direct-message browser.
    ///
    /// Entering DM mode loads the conversation directory and clears the guild
    /// thread so the center view never shows stale guild messages; leaving it
    /// clears the DM thread and restores the last guild selection.
    pub fn toggle_dm(&mut self) {
        self.dm_mode = !self.dm_mode;

        if self.dm_mode {
            self.dm_peer = None;
            self.dm_messages.clear();
            self.dm_search.clear();
            self.selected_channel = None;
            self.messages.clear();
            self.loading_channel = None;
            self.draft.clear();
            self.draft_len = 0;
            self.typing.clear();
            self.follow = true;
            self.dm_loading = true;
            self.queue(Command::LoadDmConversations { query: None });
        } else {
            self.dm_peer = None;
            self.dm_messages.clear();
            self.dm_search.clear();
            self.dm_modal = None;
            self.selected_channel = None;
            self.messages.clear();
            self.draft.clear();
            self.draft_len = 0;
            self.typing.clear();
            self.loading_channel = None;
            self.follow = true;
        }
    }

    /// Open (or reload) the DM conversation with `user_id`.
    ///
    /// History is fetched over REST; the live `DirectMessageCreated` event
    /// updates the thread while it is open.
    pub fn select_dm_peer(&mut self, user_id: Uuid) {
        if !self.dm_mode {
            return;
        }
        if self.dm_peer == Some(user_id) && !self.dm_messages.is_empty() {
            return;
        }

        self.dm_peer = Some(user_id);
        self.dm_messages.clear();
        self.draft.clear();
        self.draft_len = 0;
        self.typing.clear();
        self.follow = true;
        self.dm_loading = true;
        self.queue(Command::SelectDm {
            peer_id: user_id.to_string(),
        });
    }

    /// Start a DM with `user`, adding them to the conversation list if this is
    /// a new conversation, and open the thread.
    pub fn start_dm_with(&mut self, user: &User) {
        if !self.dm_mode {
            self.dm_mode = true;
            self.dm_loading = true;
            self.queue(Command::LoadDmConversations { query: None });
        }

        if !self
            .dm_conversations
            .iter()
            .any(|conversation| conversation.peer.id == user.id)
        {
            self.dm_conversations.push(DmConversation {
                peer: user.clone(),
                last_message: None,
            });
        }

        self.dm_modal = None;
        self.select_dm_peer(user.id);
    }

    /// Search users for the "start new DM" modal.
    pub fn submit_dm_search(&mut self) {
        let Some(modal) = &mut self.dm_modal else {
            return;
        };

        let query = modal.query.trim();
        if query.is_empty() {
            modal.error = Some("Enter a username to search for.".to_string());
            return;
        }

        modal.error = None;
        let query = query.to_string();
        self.dm_loading = true;
        self.queue(Command::SearchDmUsers { query });
    }

    /// Reload the DM conversation directory (e.g. after receiving a message
    /// from a peer that is not listed yet).
    pub fn refresh_dm_conversations(&mut self) {
        self.dm_loading = true;
        self.queue(Command::LoadDmConversations { query: None });
    }

    /// The profile of the currently selected DM peer, if it is known.
    pub fn dm_peer_user(&self) -> Option<&User> {
        let peer_id = self.dm_peer?;
        self.dm_conversations
            .iter()
            .find(|conversation| conversation.peer.id == peer_id)
            .map(|conversation| &conversation.peer)
            .or_else(|| self.dm_search.iter().find(|user| user.id == peer_id))
    }

    /// Open the create/join guild modal.
    pub fn open_guild_modal(&mut self) {
        self.guild_modal = Some(GuildModal {
            tab: GuildModalTab::Create,
            name: String::new(),
            guild_id: String::new(),
            error: None,
        });
    }

    /// Validate and submit the create/join guild modal.
    pub fn submit_guild_modal(&mut self) {
        let Some(modal) = &mut self.guild_modal else {
            return;
        };

        match modal.tab {
            GuildModalTab::Create => {
                let name = modal.name.trim();
                if name.is_empty() {
                    modal.error = Some("Enter a server name.".to_string());
                    return;
                }
                let name = name.to_string();
                self.guild_modal = None;
                if let Some(net) = &self.net {
                    net.send(Command::CreateGuild { name });
                }
            }
            GuildModalTab::Join => {
                let raw = modal.guild_id.trim();
                if raw.is_empty() {
                    modal.error = Some("Enter a server id or link.".to_string());
                    return;
                }
                match parse_guild_id(raw) {
                    Some(guild_id) => {
                        self.guild_modal = None;
                        if let Some(net) = &self.net {
                            net.send(Command::JoinGuild {
                                guild_id: guild_id.to_string(),
                            });
                        }
                    }
                    None => {
                        modal.error = Some("That doesn't look like a server id.".to_string());
                    }
                }
            }
        }
    }

    /// Open the create-channel modal for the selected guild.
    pub fn open_channel_modal(&mut self) {
        let Some(guild_id) = self.selected_guild else {
            return;
        };

        self.channel_modal = Some(ChannelModal {
            guild_id,
            name: String::new(),
            error: None,
        });
    }

    /// Open the "start a new DM" modal, keeping the current query when one is
    /// already open.
    pub fn open_dm_modal(&mut self) {
        self.dm_modal = Some(DmModal {
            query: self
                .dm_modal
                .as_ref()
                .map(|modal| modal.query.clone())
                .unwrap_or_default(),
            error: None,
        });
    }

    /// Validate and submit the create-channel modal.
    pub fn submit_channel_modal(&mut self) {
        let Some((guild_id, name)) = self
            .channel_modal
            .as_ref()
            .map(|modal| (modal.guild_id, modal.name.trim().to_string()))
        else {
            return;
        };

        if name.is_empty() {
            if let Some(modal) = &mut self.channel_modal {
                modal.error = Some("Enter a channel name.".to_string());
            }
            return;
        }

        self.channel_modal = None;
        self.queue(Command::CreateChannel {
            guild_id: guild_id.to_string(),
            name,
        });
    }

    /// Submit the login or registration form.
    pub fn submit_auth(&mut self) {
        if self.auth.busy {
            return;
        }

        self.auth.error = None;

        let url = self.auth.server_url.trim().to_string();
        if let Err(err) = self.ensure_server(&url) {
            self.auth.error = Some(err);
            return;
        }

        match self.auth.tab {
            AuthTab::Login => {
                if self.auth.identifier.trim().is_empty() || self.auth.password.is_empty() {
                    self.auth.error =
                        Some("Enter your email or username and your password.".to_string());
                    return;
                }

                if let Some(net) = &self.net {
                    self.auth.busy = true;
                    net.send(Command::Login {
                        identifier: self.auth.identifier.trim().to_string(),
                        password: self.auth.password.clone(),
                    });
                }
            }
            AuthTab::Register => {
                let username = self.auth.username.trim();
                let email = self.auth.email.trim();
                let password = self.auth.password.clone();

                if username.is_empty() || email.is_empty() || password.is_empty() {
                    self.auth.error =
                        Some("Fill in your username, email and password.".to_string());
                    return;
                }
                if password.len() < 8 {
                    self.auth.error = Some("Passwords must be at least 8 characters.".to_string());
                    return;
                }

                let display_name = {
                    let display = self.auth.display_name.trim();
                    if display.is_empty() {
                        None
                    } else {
                        Some(display.to_string())
                    }
                };

                if let Some(net) = &self.net {
                    self.auth.busy = true;
                    net.send(Command::Register {
                        username: username.to_string(),
                        email: email.to_string(),
                        password,
                        display_name,
                    });
                }
            }
        }
    }

    /// Point the worker at a different server URL, keeping the UI on the
    /// auth screen (the old session is discarded).
    fn ensure_server(&mut self, url: &str) -> Result<(), String> {
        let config = ClientConfig::new(url)?;

        if config.server_url == self.config.server_url {
            return Ok(());
        }

        let net = Net::spawn_on(self.runtime.handle().clone(), config.clone());
        self.config = config;
        self.net = Some(net);
        self.reset_conversation();
        Ok(())
    }

    fn reset_conversation(&mut self) {
        self.user = None;
        self.guilds.clear();
        self.channels.clear();
        self.members.clear();
        self.messages.clear();
        self.selected_guild = None;
        self.selected_channel = None;
        self.loading_channel = None;
        self.draft.clear();
        self.draft_len = 0;
        self.last_typing_at = None;
        self.typing.clear();
        self.guild_modal = None;
        self.channel_modal = None;
        self.dm_mode = false;
        self.connected = false;
        self.status = "Signed out".to_string();
    }

    // ------------------------------------------------------------- lookups --

    pub fn guild(&self, id: Uuid) -> Option<&Guild> {
        self.guilds.iter().find(|guild| guild.id == id)
    }

    pub fn channel(&self, id: Uuid) -> Option<&Channel> {
        self.channels.iter().find(|channel| channel.id == id)
    }

    pub fn member(&self, user_id: Uuid) -> Option<&GuildMember> {
        self.members.iter().find(|member| member.user_id == user_id)
    }

    pub fn user(&self) -> Option<&User> {
        self.user.as_ref()
    }

    pub fn selected_channel(&self) -> Option<&Channel> {
        self.selected_channel.and_then(|id| self.channel(id))
    }

    pub fn selected_guild(&self) -> Option<Uuid> {
        self.selected_guild
    }

    pub fn dm_peer(&self) -> Option<Uuid> {
        self.dm_peer
    }

    pub fn max_message_length(&self) -> usize {
        self.config.max_message_length
    }

    pub fn notify(&mut self, message: &str, now: f64) {
        self.set_banner(message, now);
    }

    pub fn dismiss_banner(&mut self) {
        self.banner = None;
    }

    pub fn server_url(&self) -> &str {
        &self.config.server_url
    }

    /// Queue a command for the network worker.
    pub fn queue(&mut self, command: Command) {
        if let Some(net) = &self.net {
            net.send(command);
        }
    }

    pub fn is_typing(&self, user_id: Uuid) -> bool {
        self.selected_channel
            .is_some_and(|channel_id| self.typing.contains_key(&(channel_id, user_id)))
    }

    pub fn typing_names(&self) -> Vec<&str> {
        let Some(channel_id) = self.selected_channel else {
            return Vec::new();
        };

        let mut names: Vec<&str> = self
            .typing
            .keys()
            .filter(|(typed_channel, _)| *typed_channel == channel_id)
            .filter_map(|(user_id, _)| self.member(*user_id).map(|member| member.label()))
            .collect();

        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn banner_text(&self) -> Option<&str> {
        self.banner.as_ref().map(|banner| banner.text.as_str())
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn dm_mode(&self) -> bool {
        self.dm_mode
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn status(&self) -> &str {
        &self.status
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.update_ui(ctx, frame);
    }
}

/// Parse a UUID from a raw input, tolerating surrounding text such as a URL.
pub fn parse_guild_id(input: &str) -> Option<Uuid> {
    let input = input.trim();
    if let Ok(id) = Uuid::parse_str(input) {
        return Some(id);
    }

    let bytes = input.as_bytes();
    if bytes.len() < 36 {
        return None;
    }

    let mut start = 0;
    while start + 36 <= bytes.len() {
        if input.is_char_boundary(start) && input.is_char_boundary(start + 36) {
            if let Ok(id) = Uuid::parse_str(&input[start..start + 36]) {
                return Some(id);
            }
        }
        start += 1;
    }

    None
}

/// Formatting helper used by the header and empty states.
pub fn format_member_status(status: UserStatus) -> &'static str {
    match status {
        UserStatus::Online => "Online",
        UserStatus::Idle => "Idle",
        UserStatus::Dnd => "Do Not Disturb",
        UserStatus::Invisible => "Invisible",
        UserStatus::Offline => "Offline",
    }
}
