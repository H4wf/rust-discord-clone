//! Domain models and the WebSocket protocol shared by every crate in the workspace.

pub mod models;
pub mod permissions;
pub mod protocol;

pub use models::{Channel, ChannelType, DirectMessage, Guild, Member, Message, User, UserStatus};
pub use permissions::Permissions;
pub use protocol::{ClientEvent, ServerEvent};
