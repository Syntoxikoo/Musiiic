//! Everything the app does, without its window: download songs, find
//! duplicates, sort the library by Rekordbox playlist.
//!
//! The UI starts work with [`jobs::run`] and listens to its [`jobs::Event`]s;
//! it reads and changes the song lists and settings through [`library`] and
//! [`settings`]. Nothing here depends on GPUI.

#[macro_use]
extern crate rust_i18n;

// `t!("key")` everywhere in the crate; a key missing in a language shows the French
i18n!("locales", fallback = "fr");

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

/// Set the language of the messages, for every crate that uses rust-i18n (the
/// UI's text too): a key of `settings::LANGUAGES`. Until then, English.
pub fn set_language(language: &str) {
    rust_i18n::set_locale(language);
}
