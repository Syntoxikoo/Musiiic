//! The app's settings, one file for the whole app: `<app folder>/settings.json`.
//!
//! The UI keeps the current settings in memory (see `ui/settings_store.rs`),
//! writes the file on each change, and hands a copy to each background job.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::library;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // ---- library
    /// The library's subfolder for songs in a playlist and new downloads.
    pub main_folder: String,

    // ---- download
    pub min_duration_s: u32,
    pub max_duration_s: u32,
    /// Whole words: a title containing one of them is skipped.
    pub unwanted_words: Vec<String>,
    /// mp3, m4a, opus, flac or wav.
    pub codec: String,
    /// Ignored by flac and wav.
    pub quality_kbps: u32,
    /// How hard downloads use the connection: one of `SPEEDS`.
    pub speed: String,
    /// The browser yt-dlp reads its cookies from (one of `BROWSERS`), so it
    /// is signed in as you there. Empty: no cookies.
    pub cookies_browser: String,
    /// A Netscape cookies.txt for yt-dlp. Set, it wins over `cookies_browser`.
    /// Empty: none.
    pub cookies_file: String,

    // ---- duplicates
    /// Ask Laya about near-matching titles. Off by default: its model is ≈ 840 MB.
    pub use_classifier: bool,

    // ---- interface
    /// The name of a gpui-kit theme. Empty: the default light or dark one,
    /// following the system.
    pub theme: String,
    /// Empty: the system font.
    pub font_family: String,
    pub font_size: u32,
    /// A key of the UI's accent list; anything else is the theme's own colour.
    pub accent: String,
    /// The UI's language: one of `LANGUAGES`.
    pub language: String,

    // ---- tutorial
    /// The guided tour was finished or skipped: it no longer opens at launch.
    pub tutorial_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            main_folder: library::DEFAULT_MAIN_FOLDER.into(),
            min_duration_s: 60,
            max_duration_s: 600,
            unwanted_words: ["cover", "live", "instrumental"].map(String::from).into(),
            codec: "mp3".into(),
            quality_kbps: 320,
            speed: DEFAULT_SPEED.into(),
            cookies_browser: String::new(),
            cookies_file: String::new(),
            use_classifier: false,
            theme: String::new(),
            font_family: String::new(),
            font_size: 16,
            accent: DEFAULT_ACCENT.into(),
            language: DEFAULT_LANGUAGE.into(),
            tutorial_done: false,
        }
    }
}

pub const CODECS: &[&str] = &["mp3", "m4a", "opus", "flac", "wav"];
pub const QUALITIES: &[u32] = &[128, 192, 256, 320];
/// Download speeds, gentlest first: each one downloads more songs at once and
/// splits each file into more parallel requests (see `download::speed`).
pub const SPEEDS: &[&str] = &["conservative", "balanced", "aggressive"];
pub const DEFAULT_SPEED: &str = "balanced";
/// The browsers yt-dlp's `--cookies-from-browser` knows.
pub const BROWSERS: &[&str] = &[
    "brave", "chrome", "chromium", "edge", "firefox", "opera", "safari", "vivaldi", "whale",
];

pub const DEFAULT_ACCENT: &str = "default";

/// The UI's languages: (locale key, name in its own language).
pub const LANGUAGES: &[(&str, &str)] = &[("fr", "Français"), ("en", "English")];
pub const DEFAULT_LANGUAGE: &str = "fr";

impl Settings {
    fn path() -> PathBuf {
        library::app_dir().join("settings.json")
    }

    /// The saved settings, or the defaults (missing fields too).
    pub fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_their_defaults() {
        let s: Settings = serde_json::from_str(r#"{"quality_kbps": 192}"#).unwrap();
        assert_eq!((s.quality_kbps, s.min_duration_s), (192, 60));
        assert_eq!((s.font_size, s.accent.as_str()), (16, DEFAULT_ACCENT));
        assert_eq!(s.main_folder, library::DEFAULT_MAIN_FOLDER);
        assert_eq!(s.speed, DEFAULT_SPEED);
        assert_eq!(s.language, DEFAULT_LANGUAGE);
        assert!(s.theme.is_empty() && s.cookies_browser.is_empty() && s.cookies_file.is_empty());
        assert!(!s.tutorial_done);
    }
}
