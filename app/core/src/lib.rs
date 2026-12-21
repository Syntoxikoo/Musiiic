//! Everything the app does, without its window: download songs, find
//! duplicates, sort the library by Rekordbox playlist.
//!
//! The UI starts work with [`jobs::run`] and listens to its [`jobs::Event`]s;
//! it reads and changes the song lists and settings through [`library`] and
//! [`settings`]. Nothing here depends on GPUI.

mod align;
pub mod audio_analysis;
pub mod command_line;
pub mod dedup;
pub mod jobs;
pub mod library;
pub mod quality;
pub mod settings;

mod download;
mod rekordbox;
mod search;
mod tags;
mod titles;
mod tools;
mod upgrade;

pub use tools::installed as tools_installed;
