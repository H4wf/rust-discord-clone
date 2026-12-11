//! Permission flags, modelled after Discord's permission bitfield.
//!
//! Bit 0 is the least significant bit. A permission is checked with
//! [`Permissions::contains`] or [`Permissions::can`].

use bitflags::bitflags;

bitflags! {
    /// Permissions a user (or role) may hold inside a guild.
    pub struct Permissions: u64 {
        /// Create new guilds.
        const CREATE_GUILD = 1u64 << 0;
        /// Create instant invites.
        const CREATE_INSTANT_INVITE = 1u64 << 1;
        /// Kick other members.
        const KICK_MEMBERS = 1u64 << 2;
        /// Ban other members.
        const BAN_MEMBERS = 1u64 << 3;
        /// Manage channels and permissions.
        const MANAGE_CHANNELS = 1u64 << 4;
        /// Manage guild settings.
        const MANAGE_GUILD = 1u64 << 5;
        /// Manage messages posted by others.
        const MANAGE_MESSAGES = 1u64 << 6;
        /// Embed links.
        const EMBED_LINKS = 1u64 << 7;
        /// Attach files.
        const ATTACH_FILES = 1u64 << 8;
        /// Read message history.
        const READ_MESSAGE_HISTORY = 1u64 << 9;
        /// Mention everyone.
        const MENTION_EVERYONE = 1u64 << 10;
        /// Use the external emoji.
        const EXTERNAL_EMOJI = 1u64 << 11;
        /// Add reactions.
        const ADD_REACTIONS = 1u64 << 12;
        /// View audit log.
        const VIEW_AUDIT_LOG = 1u64 << 13;
        /// Manage roles.
        const MANAGE_ROLES = 1u64 << 14;
        /// Manage webhooks.
        const MANAGE_WEBHOOKS = 1u64 << 15;
        /// Manage emojis and stickers.
        const MANAGE_EMOJIS_AND_STICKERS = 1u64 << 16;
        /// Use application commands.
        const USE_APPLICATION_COMMANDS = 1u64 << 17;
        /// Connect to a voice channel.
        const CONNECT = 1u64 << 18;
        /// Speak in a voice channel.
        const SPEAK = 1u64 << 19;
        /// Mute other members in voice channels.
        const MUTE_MEMBERS = 1u64 << 20;
        /// Deafen other members in voice channels.
        const DEAFEN_MEMBERS = 1u64 << 21;
        /// Move members between voice channels.
        const MOVE_MEMBERS = 1u64 << 22;
        /// Use the voice activity status.
        const USE_VOICE_ACTIVITY = 1u64 << 23;
        /// Change the channel name.
        const CHANGE_CHANNEL_NAME = 1u64 << 24;
        /// Modify the channel permissions.
        const MODIFY_CHANNEL_PERMS = 1u64 << 25;
        /// Administrator. Implies every other permission.
        const ADMINISTRATOR = 1u64 << 29;
    }
}

impl Permissions {
    /// Every permission, including administrator.
    pub const ALL: Self = Self::all();

    /// Whether `self` grants `permission`.
    pub fn can(self, permission: Self) -> bool {
        self.contains(permission)
    }

    /// Whether `self` grants at least one of `permissions`.
    pub fn has_any(self, permissions: Self) -> bool {
        self.intersects(permissions)
    }
}
