//! Desktop client for the Discord clone.
//!
//! The egui/eframe UI runs on the main thread. A dedicated tokio worker owns
//! all network I/O and communicates with the UI over unbounded channels, so
//! login, history loads and WebSocket traffic never freeze the interface.

pub mod app;
pub mod config;
pub mod net;
pub mod ui;

pub use app::App;
