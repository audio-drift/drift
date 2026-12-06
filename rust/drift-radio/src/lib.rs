//! The radio behind Drift's Rust window prototypes (`drift-egui`,
//! `drift-slint`), so each of them is only a window: what `Backend` does in
//! the C++ app, on drift-core's queue, with YouTube Music's API, yt-dlp and
//! mpv. A window starts an [`engine::Handle`] with a callback that asks it
//! to redraw, sends [`engine::Command`]s and draws the latest
//! [`engine::Snapshot`].
#![forbid(unsafe_code)]

pub mod engine;
pub mod mpv;
pub mod net;
pub mod tools;

pub use engine::{Command, CommandSender, Cover, Handle, Snapshot};
