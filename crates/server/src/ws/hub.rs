//! In-memory connection hub: live sockets, guild subscriptions and presence.
//!
//! The hub is the runtime state of the gateway. It deliberately does no I/O:
//! it only records which user sockets are alive and fans events out to them.
//! All state lives behind [`DashMap`]s, so any number of connection tasks can
//! read and write it concurrently without a global lock on the hot path.
//!
//! Per-user state is `user_id -> one sender per open socket`, which means a
//! user with two tabs receives every event once per tab while still counting as
//! a single online presence. Guild subscriptions are `guild_id -> online user
//! ids`, which is exactly the set a broadcast needs to reach.

use std::ops::Deref;
use std::sync::Arc;

use dashmap::DashMap;
use discord_shared::models::UserStatus;
use discord_shared::protocol::ServerEvent;
use tokio::sync::mpsc;
use tracing::debug;
use uuid::Uuid;

/// Outbound queue of a single WebSocket connection, shared by the hub (which
/// pushes events into it) and the connection task (which drains it).
pub type ConnectionSender = Arc<mpsc::UnboundedSender<ServerEvent>>;

/// Detaches one connection from the hub.
///
/// One handle per connection: closing it removes that socket only, so a user
/// with several tabs stays online until the last one closes.
pub struct ConnectionHandle {
    hub: ConnectionHub,
    user_id: Uuid,
    sender: ConnectionSender,
}

impl ConnectionHandle {
    /// Detach this connection from the hub.
    ///
    /// When the user still has other connections they stay online and keep
    /// their guild subscriptions; when this was the last one, remaining guild
    /// members receive [`ServerEvent::PresenceUpdate`] with
    /// [`UserStatus::Offline`] and the subscriptions are dropped.
    pub fn close(&self) {
        self.hub.remove_connection(self.user_id, &self.sender);
    }
}

/// Thread-safe registry of WebSocket connections.
///
/// The maps live behind an [`Arc`] so cloning the hub — as [`crate::state::AppState`]
/// does for every request and every socket — shares one registry instead of
/// copying it. A copy would leave each connection invisible to the others.
#[derive(Clone, Debug, Default)]
pub struct ConnectionHub {
    inner: Arc<Inner>,
}

impl Deref for ConnectionHub {
    type Target = Inner;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// The maps behind a [`ConnectionHub`]; shared between all clones.
///
/// Public only because [`Deref`] exposes it; consumers should use the hub's own
/// methods.
#[derive(Debug, Default)]
pub struct Inner {
    /// user id -> senders of every open socket for that user.
    connections: DashMap<Uuid, Vec<ConnectionSender>>,
    /// guild id -> user ids currently connected and subscribed to it.
    guild_members: DashMap<Uuid, Vec<Uuid>>,
    /// user id -> presence while connected.
    presence: DashMap<Uuid, UserStatus>,
}

impl ConnectionHub {
    /// An empty hub.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a new connection for `user_id`.
    ///
    /// Returns the queue the connection task drains and a handle that detaches
    /// the connection (announcing the departure) when it is closed.
    pub fn connect(
        &self,
        user_id: Uuid,
    ) -> (mpsc::UnboundedReceiver<ServerEvent>, ConnectionHandle) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let sender: ConnectionSender = Arc::new(sender);

        match self.connections.entry(user_id) {
            dashmap::mapref::entry::Entry::Occupied(mut entry) => {
                entry.get_mut().push(sender.clone())
            }
            dashmap::mapref::entry::Entry::Vacant(entry) => {
                entry.insert(vec![sender.clone()]);
            }
        }

        self.presence.insert(user_id, UserStatus::Online);
        debug!(%user_id, "websocket connection registered");

        let handle = ConnectionHandle {
            hub: self.clone(),
            user_id,
            sender: sender.clone(),
        };
        (receiver, handle)
    }

    /// Remove one connection, announcing offline when it was the last one.
    fn remove_connection(&self, user_id: Uuid, sender: &ConnectionSender) {
        // The write guard must not be held while broadcasting: broadcasts take
        // their own map locks and a shard lock would deadlock.
        {
            let Some(mut entry) = self.connections.get_mut(&user_id) else {
                return; // already detached
            };
            let Some(index) = entry
                .iter()
                .position(|existing| Arc::ptr_eq(existing, sender))
            else {
                return; // this connection is already gone
            };
            entry.swap_remove(index);

            if !entry.is_empty() {
                // Another tab is still connected: presence stays online and the
                // guild subscriptions stay valid for it.
                debug!(%user_id, "one of several websocket connections closed");
                return;
            }
        }

        self.connections.remove(&user_id);
        self.presence.remove(&user_id);

        // Collect before mutating: iteration and removal cannot overlap.
        let guilds: Vec<Uuid> = self
            .guild_members
            .iter()
            .filter(|members| members.value().contains(&user_id))
            .map(|members| *members.key())
            .collect();
        for guild_id in guilds {
            self.broadcast_presence(guild_id, user_id, UserStatus::Offline);
            self.unsubscribe_guild(guild_id, user_id);
        }

        debug!(%user_id, "websocket connection disconnected");
    }

    /// Drop every connection belonging to `user_id` and clear their presence.
    ///
    /// Unlike [`ConnectionHandle::close`] this removes all of the user's
    /// connections at once, announcing a single offline transition.
    pub fn disconnect(&self, user_id: Uuid) -> usize {
        let removed = self
            .connections
            .remove(&user_id)
            .map(|(_, senders)| senders.len())
            .unwrap_or(0);
        self.presence.remove(&user_id);

        let guilds = self.guild_subscriptions(user_id);
        for guild_id in guilds {
            self.broadcast_presence(guild_id, user_id, UserStatus::Offline);
            self.unsubscribe_guild(guild_id, user_id);
        }

        debug!(%user_id, removed, "websocket connections disconnected");
        removed
    }

    /// Whether `user_id` currently has at least one live connection.
    pub fn is_online(&self, user_id: Uuid) -> bool {
        self.presence.contains_key(&user_id)
    }

    /// The cached presence of `user_id`, if they are connected.
    pub fn presence(&self, user_id: Uuid) -> Option<UserStatus> {
        self.presence.get(&user_id).map(|status| *status)
    }

    /// Number of connected users (one entry per user, not per socket).
    pub fn online_users(&self) -> usize {
        self.presence.len()
    }

    /// Number of open sockets across all users.
    ///
    /// Differs from [`ConnectionHub::online_users`] for users with several
    /// tabs, which is why presence counts users and this counts sockets.
    pub fn connection_count(&self) -> usize {
        self.connections
            .iter()
            .map(|entry| entry.value().len())
            .sum()
    }

    /// Send `event` to every open socket of `user_id`.
    ///
    /// Returns `false` when the user has no live connection or every socket
    /// had already gone away. Dead senders are pruned so bookkeeping cannot
    /// leak.
    pub fn send_to(&self, user_id: Uuid, event: ServerEvent) -> bool {
        // Clone the senders so the read guard can be released before any
        // mutation of the map.
        let senders = self
            .connections
            .get(&user_id)
            .map(|senders| senders.clone());

        let Some(senders) = senders else {
            return false;
        };

        let mut alive = Vec::with_capacity(senders.len());
        let mut delivered = false;
        for sender in &senders {
            if sender.send(event.clone()).is_ok() {
                delivered = true;
                alive.push(sender.clone());
            }
        }

        if alive.len() != senders.len() {
            let emptied = alive.is_empty();
            if let Some(mut entry) = self.connections.get_mut(&user_id) {
                entry.clear();
                entry.extend(alive);
                if emptied {
                    drop(entry);
                    self.presence.remove(&user_id);
                }
            }
        }

        delivered
    }

    /// Subscribe `user_id` to live events for `guild_id`.
    ///
    /// Returns `false` when the subscription already existed.
    pub fn subscribe_guild(&self, guild_id: Uuid, user_id: Uuid) -> bool {
        let mut members = self.guild_members.entry(guild_id).or_default();
        if members.contains(&user_id) {
            return false;
        }
        members.push(user_id);
        true
    }

    /// Stop delivering guild events to `user_id`.
    ///
    /// Returns `true` when the subscription existed and removes the guild entry
    /// once nobody is subscribed to it any more.
    pub fn unsubscribe_guild(&self, guild_id: Uuid, user_id: Uuid) -> bool {
        let Some(mut members) = self.guild_members.get_mut(&guild_id) else {
            return false;
        };

        let Some(index) = members.iter().position(|id| *id == user_id) else {
            return false;
        };
        members.swap_remove(index);

        if members.is_empty() {
            drop(members);
            self.guild_members.remove(&guild_id);
        }
        true
    }

    /// Guilds `user_id` is currently subscribed to.
    pub fn guild_subscriptions(&self, user_id: Uuid) -> Vec<Uuid> {
        self.guild_members
            .iter()
            .filter(|members| members.value().contains(&user_id))
            .map(|members| *members.key())
            .collect()
    }

    /// Number of online subscribers of `guild_id`.
    pub fn guild_member_count(&self, guild_id: Uuid) -> usize {
        self.guild_members
            .get(&guild_id)
            .map(|members| members.len())
            .unwrap_or(0)
    }

    /// Send `event` to every online member of `guild_id`, optionally skipping
    /// one user (e.g. the author of a message or the typist).
    ///
    /// Returns the number of connections that accepted the event.
    pub fn broadcast_to_guild(
        &self,
        guild_id: Uuid,
        event: ServerEvent,
        exclude: Option<Uuid>,
    ) -> usize {
        let Some(members) = self
            .guild_members
            .get(&guild_id)
            .map(|members| members.clone())
        else {
            return 0;
        };

        let mut delivered = 0;
        for user_id in members {
            if Some(user_id) == exclude {
                continue;
            }
            if self.send_to(user_id, event.clone()) {
                delivered += 1;
            }
        }

        delivered
    }

    /// Broadcast a [`ServerEvent::PresenceUpdate`] for `user_id` to `guild_id`.
    ///
    /// The user themselves is excluded: a connection does not need to be told
    /// that it just went online or offline.
    pub fn broadcast_presence(&self, guild_id: Uuid, user_id: Uuid, status: UserStatus) -> usize {
        self.broadcast_to_guild(
            guild_id,
            ServerEvent::PresenceUpdate { user_id, status },
            Some(user_id),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use tokio::sync::mpsc::error::TryRecvError;
    use tokio::sync::mpsc::UnboundedReceiver;

    /// Fixed timestamp so events can be compared by value.
    fn timestamp() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn event() -> ServerEvent {
        ServerEvent::Pong {
            timestamp: timestamp(),
        }
    }

    /// Assert that the queue holds exactly `event` and nothing else.
    fn assert_single(receiver: &mut UnboundedReceiver<ServerEvent>, expected: ServerEvent) {
        assert_eq!(
            receiver.try_recv().expect("should receive an event"),
            expected
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn connect_tracks_presence_and_close_clears_it() {
        let hub = ConnectionHub::new();
        let user_id = Uuid::new_v4();

        let (mut receiver, handle) = hub.connect(user_id);
        assert!(hub.is_online(user_id));
        assert_eq!(hub.online_users(), 1);
        assert_eq!(hub.connection_count(), 1);
        assert_eq!(hub.presence(user_id), Some(UserStatus::Online));

        assert!(hub.send_to(user_id, event()));
        assert_single(&mut receiver, event());

        handle.close();
        assert!(!hub.is_online(user_id));
        assert_eq!(hub.online_users(), 0);
        assert_eq!(hub.connection_count(), 0);
        assert!(!hub.send_to(user_id, event()));

        // Closing twice is a no-op, not an error.
        handle.close();
        assert_eq!(hub.disconnect(user_id), 0);
    }

    #[test]
    fn cloned_hub_shares_the_same_registry() {
        let hub = ConnectionHub::new();
        let clone = hub.clone();
        let user_id = Uuid::new_v4();

        let (mut receiver, handle) = clone.connect(user_id);
        assert!(
            hub.is_online(user_id),
            "the original must see the clone's connection"
        );
        assert!(hub.send_to(user_id, event()));
        assert_single(&mut receiver, event());

        handle.close();
        assert!(!hub.is_online(user_id));
    }

    #[test]
    fn closing_one_tab_keeps_the_user_online() {
        let hub = ConnectionHub::new();
        let guild_id = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();

        let (mut alice_tab_a, tab_a) = hub.connect(alice);
        let (mut alice_tab_b, tab_b) = hub.connect(alice);
        let (mut bob_receiver, _bob) = hub.connect(bob);
        hub.subscribe_guild(guild_id, alice);
        hub.subscribe_guild(guild_id, bob);

        assert_eq!(hub.online_users(), 2, "two tabs are one online user");
        assert_eq!(hub.connection_count(), 3);

        tab_a.close();
        assert!(hub.is_online(alice), "one tab should keep the user online");
        assert_eq!(hub.connection_count(), 2);

        // Both remaining connections (the other tab and bob) receive the event.
        // The closed tab is gone from the hub, so its receiver is no longer a
        // member of the broadcast.
        assert_eq!(hub.broadcast_to_guild(guild_id, event(), None), 2);
        assert_single(&mut alice_tab_b, event());
        assert_single(&mut bob_receiver, event());
        assert!(matches!(alice_tab_a.try_recv(), Err(TryRecvError::Empty)));

        tab_b.close();
        assert!(!hub.is_online(alice));
        assert_eq!(hub.connection_count(), 1);
        assert!(matches!(
            bob_receiver.try_recv(),
            Ok(ServerEvent::PresenceUpdate {
                status: UserStatus::Offline,
                ..
            })
        ));
    }

    #[test]
    fn guild_broadcast_reaches_only_online_members() {
        let hub = ConnectionHub::new();
        let guild_id = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let carol = Uuid::new_v4();

        let (mut alice_receiver, _alice) = hub.connect(alice);
        let (mut bob_receiver, _bob) = hub.connect(bob);
        let (mut carol_receiver, _carol) = hub.connect(carol);

        assert!(hub.subscribe_guild(guild_id, alice));
        assert!(hub.subscribe_guild(guild_id, bob));
        assert!(
            !hub.subscribe_guild(guild_id, alice),
            "duplicate subscription"
        );

        let delivered = hub.broadcast_to_guild(guild_id, event(), None);
        assert_eq!(delivered, 2);
        assert_single(&mut alice_receiver, event());
        assert_single(&mut bob_receiver, event());
        assert!(matches!(
            carol_receiver.try_recv(),
            Err(TryRecvError::Empty)
        ));

        hub.disconnect(bob);
        assert_eq!(hub.broadcast_to_guild(guild_id, event(), None), 1);
        // Disconnecting bob is itself a presence event for alice, delivered
        // before the next broadcast.
        assert!(matches!(
            alice_receiver.try_recv(),
            Ok(ServerEvent::PresenceUpdate {
                user_id,
                status: UserStatus::Offline
            }) if user_id == bob
        ));
        assert_single(&mut alice_receiver, event());
        assert!(matches!(
            carol_receiver.try_recv(),
            Err(TryRecvError::Empty)
        ));
    }

    #[test]
    fn presence_broadcast_excludes_the_actor() {
        let hub = ConnectionHub::new();
        let guild_id = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();

        let (mut alice_receiver, _alice) = hub.connect(alice);
        let (mut bob_receiver, _bob) = hub.connect(bob);
        hub.subscribe_guild(guild_id, alice);
        hub.subscribe_guild(guild_id, bob);

        let delivered = hub.broadcast_presence(guild_id, alice, UserStatus::Online);
        assert_eq!(delivered, 1, "bob should be the only recipient");
        assert!(matches!(
            bob_receiver.try_recv(),
            Ok(ServerEvent::PresenceUpdate {
                user_id,
                status: UserStatus::Online
            }) if user_id == alice
        ));
        assert!(matches!(
            alice_receiver.try_recv(),
            Err(TryRecvError::Empty)
        ));
    }

    #[test]
    fn empty_guild_entries_are_removed() {
        let hub = ConnectionHub::new();
        let guild_id = Uuid::new_v4();
        let alice = Uuid::new_v4();

        let (_receiver, handle) = hub.connect(alice);
        hub.subscribe_guild(guild_id, alice);
        assert_eq!(hub.guild_member_count(guild_id), 1);
        assert!(hub.guild_subscriptions(alice).contains(&guild_id));

        assert!(hub.unsubscribe_guild(guild_id, alice));
        assert_eq!(hub.guild_member_count(guild_id), 0);
        assert!(hub.guild_subscriptions(alice).is_empty());

        // Unsubscribing twice is a no-op, not an error.
        assert!(!hub.unsubscribe_guild(guild_id, alice));

        handle.close();
        assert!(!hub.is_online(alice));
    }
}
