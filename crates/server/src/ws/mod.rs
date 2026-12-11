//! Real-time WebSocket gateway.
//!
//! * [`hub`] — in-memory connection registry, guild subscriptions and presence.
//! * [`handler`] — the `GET /ws` route, handshake and event router.

pub mod handler;
pub mod hub;
