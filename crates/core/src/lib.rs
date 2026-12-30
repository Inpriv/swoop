//! Swoop core: everything except the overlay UI.
pub mod actions;
pub mod apps;
pub mod bench;
pub mod config;
pub mod desktop;
pub mod engine;
pub mod fit;
pub mod image;
pub mod ipc;
pub mod keys;
pub mod learn;
pub mod look;
pub mod openrouter;
pub mod prompt;
pub mod takeover;
pub mod slash;
pub mod undo;
pub mod update;
pub mod voice;
pub mod wm;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
