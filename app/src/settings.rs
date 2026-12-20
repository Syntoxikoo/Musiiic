//! The app's settings, one file for the whole app: `<app folder>/settings.json`.
//!
//! The UI keeps the current settings in a GPUI global and writes the file on
//! each change; background jobs read the file with [`Settings::load`].

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeRegistry};
use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

use crate::library;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // ---- download
    pub min_duration_s: u32,
    pub max_duration_s: u32,
    /// Whole words: a title containing one of them is skipped.
    pub unwanted_words: Vec<String>,
    /// mp3, m4a, opus, flac or wav.
    pub codec: String,
    /// Ignored by flac and wav.
    pub quality_kbps: u32,

    // ---- duplicates
    /// Ask Laya about near-matching titles. Off by default: its model is ≈ 840 MB.
    pub use_classifier: bool,

    // ---- interface
    /// Empty: the system font.
    pub font_family: String,
    pub font_size: u32,
    /// A key of [`ACCENTS`]; anything else is the theme's own colour.
    pub accent: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            min_duration_s: 60,
            max_duration_s: 600,
            unwanted_words: ["cover", "live", "instrumental"].map(String::from).into(),
            codec: "mp3".into(),
            quality_kbps: 320,
            use_classifier: false,
            font_family: String::new(),
            font_size: 16,
            accent: DEFAULT_ACCENT.into(),
        }
    }
}

pub const CODECS: &[&str] = &["mp3", "m4a", "opus", "flac", "wav"];
pub const QUALITIES: &[u32] = &[128, 192, 256, 320];

pub const DEFAULT_ACCENT: &str = "default";

/// A main colour: key, French name, and the button colours (normal, hover, pressed).
pub struct Accent {
    pub key: &'static str,
    pub name: &'static str,
    pub colors: Option<[&'static str; 3]>,
}

pub const ACCENTS: &[Accent] = &[
    Accent { key: DEFAULT_ACCENT, name: "Par défaut (noir et blanc)", colors: None },
    Accent { key: "blue", name: "Bleu", colors: Some(["#2563eb", "#3b82f6", "#1d4ed8"]) },
    Accent { key: "violet", name: "Violet", colors: Some(["#7c3aed", "#8b5cf6", "#6d28d9"]) },
    Accent { key: "green", name: "Vert", colors: Some(["#16a34a", "#22c55e", "#15803d"]) },
    Accent { key: "orange", name: "Orange", colors: Some(["#ea580c", "#f97316", "#c2410c"]) },
    Accent { key: "pink", name: "Rose", colors: Some(["#db2777", "#ec4899", "#be185d"]) },
    Accent { key: "red", name: "Rouge", colors: Some(["#dc2626", "#ef4444", "#b91c1c"]) },
];

impl Settings {
    fn path() -> PathBuf {
        library::app_dir().join("settings.json")
    }

    /// The saved settings, or the defaults (missing fields too).
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    fn same_look(&self, other: &Self) -> bool {
        (&self.font_family, self.font_size, &self.accent)
            == (&other.font_family, other.font_size, &other.accent)
    }
}

/// The settings used to live in the library folder: take that file if the
/// app has none yet. Returns whether it was taken.
pub fn adopt_library_settings(root: &Path) -> std::io::Result<bool> {
    adopt(&root.join("settings.json"), &Settings::path())
}

fn adopt(old: &Path, new: &Path) -> std::io::Result<bool> {
    if !old.is_file() || new.exists() {
        return Ok(false);
    }
    if let Some(dir) = new.parent() {
        fs::create_dir_all(dir)?;
    }
    // copy, not rename: the library may be on another disk
    fs::copy(old, new)?;
    fs::remove_file(old)?;
    Ok(true)
}

// ---- the UI's copy ---------------------------------------------------------

struct Current(Settings);

impl Global for Current {}

/// Load the settings and apply the look. After `gpui_kit::init`.
pub fn init(cx: &mut App) {
    reload(cx);
}

/// Read the file again (after [`adopt_library_settings`]).
pub fn reload(cx: &mut App) {
    let settings = Settings::load();
    apply_look(&settings, cx);
    cx.set_global(Current(settings));
}

pub fn get(cx: &App) -> &Settings {
    &cx.global::<Current>().0
}

/// Change the settings, save them, and restyle the app if the look changed.
pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let before = get(cx).clone();
    let mut settings = before.clone();
    change(&mut settings);
    if settings == before {
        return;
    }
    if let Err(e) = settings.save() {
        eprintln!("paramètres non enregistrés : {e:#}");
    }
    if !settings.same_look(&before) {
        apply_look(&settings, cx);
    }
    cx.set_global(Current(settings));
}

/// Font and main colour, written into both the light and the dark theme so
/// they survive the system switching between the two.
fn apply_look(settings: &Settings, cx: &mut App) {
    let registry = ThemeRegistry::global(cx);
    let mut light = (**registry.default_light_theme()).clone();
    let mut dark = (**registry.default_dark_theme()).clone();
    let accent = ACCENTS.iter().find(|a| a.key == settings.accent);
    for config in [&mut light, &mut dark] {
        if !settings.font_family.is_empty() {
            config.font_family = Some(settings.font_family.clone().into());
        }
        config.font_size = Some(settings.font_size as f32);
        if let Some([normal, hover, pressed]) = accent.and_then(|a| a.colors) {
            config.colors.primary = Some(normal.into());
            config.colors.primary_hover = Some(hover.into());
            config.colors.primary_active = Some(pressed.into());
            config.colors.primary_foreground = Some("#ffffff".into());
        }
    }
    let mode = cx.theme().mode;
    Theme::update(cx, |theme| {
        theme.light_theme = Rc::new(light);
        theme.dark_theme = Rc::new(dark);
    });
    Theme::change(mode, None, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_their_defaults() {
        let s: Settings = serde_json::from_str(r#"{"quality_kbps": 192}"#).unwrap();
        assert_eq!((s.quality_kbps, s.min_duration_s), (192, 60));
        assert_eq!((s.font_size, s.accent.as_str()), (16, DEFAULT_ACCENT));
    }

    #[test]
    fn library_settings_move_only_when_the_app_has_none() {
        let dir = std::env::temp_dir().join(format!("musicdl-settings-{}", std::process::id()));
        let (old, new) = (dir.join("library/settings.json"), dir.join("app/settings.json"));
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, r#"{"codec": "flac"}"#).unwrap();
        assert!(adopt(&old, &new).unwrap());
        assert!(!old.exists());
        assert_eq!(Settings::load_from(&new).codec, "flac");

        fs::write(&old, r#"{"codec": "wav"}"#).unwrap();
        assert!(!adopt(&old, &new).unwrap()); // the app's file wins
        assert_eq!(Settings::load_from(&new).codec, "flac");
        fs::remove_dir_all(dir).unwrap();
    }
}
