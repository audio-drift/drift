//! The radio behind Drift's Slint window (`drift-slint`): what `Backend`
//! does in the C++ app, on drift-core's queue, with YouTube Music's API,
//! yt-dlp and mpv, plus the settings and translations the window shares
//! with it. A window starts an [`engine::Handle`] with an observer that
//! hears of every change, sends [`engine::Command`]s and shows the latest
//! [`engine::Snapshot`].
// Only mpv's "end with Drift" on Linux needs a system call; it allows itself.
#![deny(unsafe_code)]

pub mod backdrop;
pub mod direct;
pub mod discord;
pub mod engine;
pub mod i18n;
pub mod likes;
pub mod log;
pub mod mpv;
pub mod net;
pub mod report;
pub mod settings;
pub mod theme;
pub mod themes;
pub mod tools;
pub mod updater;
pub mod watch;
#[cfg(windows)]
pub mod ytdlp;

pub use engine::{Command, CommandSender, Cover, Handle, Snapshot};
