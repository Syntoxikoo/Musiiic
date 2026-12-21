//! The look the settings give the app: theme, font, text size and main colour.

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::{App, SharedString};

use music_core::settings::{DEFAULT_ACCENT, Settings};

/// gpui-kit's built-in themes, from its repository's `themes/` folder at
/// v1.0.0 (Apache-2.0), built into the binary. Each file is a set of one or
/// more themes; the registry already holds "Default Light" and "Default Dark".
const BUILTIN_THEMES: &[&str] = &[
    include_str!("../../themes/adventure.json"),
    include_str!("../../themes/alduin.json"),
    include_str!("../../themes/asciinema.json"),
    include_str!("../../themes/aurora.json"),
    include_str!("../../themes/ayu.json"),
    include_str!("../../themes/catppuccin.json"),
    include_str!("../../themes/everforest.json"),
    include_str!("../../themes/fahrenheit.json"),
    include_str!("../../themes/flexoki.json"),
    include_str!("../../themes/gruvbox.json"),
    include_str!("../../themes/harper.json"),
    include_str!("../../themes/hybrid.json"),
    include_str!("../../themes/jellybeans.json"),
    include_str!("../../themes/kibble.json"),
    include_str!("../../themes/macos-classic.json"),
    include_str!("../../themes/mellifluous.json"),
    include_str!("../../themes/molokai.json"),
    include_str!("../../themes/solarized.json"),
    include_str!("../../themes/spaceduck.json"),
    include_str!("../../themes/tokyonight.json"),
    include_str!("../../themes/twilight.json"),
];

/// Add the built-in themes to the registry. After `gpui_kit::init`.
///
/// Changing the registry makes gpui-kit reload the active theme from it at the
/// end of the update, which drops the font and colour: apply the look after
/// that (`cx.defer`), not in the same update.
pub fn load_builtin_themes(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    for json in BUILTIN_THEMES {
        if let Err(e) = registry.load_themes_from_str(json) {
            eprintln!("{}", t!("settings.theme_skipped", error = format!("{e:#}")));
        }
    }
}

/// The theme picker's choices: the system's light or dark first, then every
/// registered theme, light ones before dark ones.
pub fn theme_options(cx: &App) -> Vec<(SharedString, SharedString)> {
    let themes = ThemeRegistry::global(cx).sorted_themes();
    std::iter::once((SharedString::default(), ts!("settings.theme_system")))
        .chain(themes.into_iter().map(|t| (t.name.clone(), t.name.clone())))
        .collect()
}

/// A main colour: key, the key of its name in `locales/app.yml` (looked up
/// when shown, so it follows the language), and the button colours (normal,
/// hover, pressed).
pub struct Accent {
    pub key: &'static str,
    pub name_key: &'static str,
    pub colors: Option<[&'static str; 3]>,
}

impl Accent {
    /// The colour's name in the UI's language.
    pub fn name(&self) -> SharedString {
        ts!(self.name_key)
    }
}

pub const ACCENTS: &[Accent] = &[
    Accent {
        key: DEFAULT_ACCENT,
        name_key: "settings.accent_theme",
        colors: None,
    },
    Accent {
        key: "blue",
        name_key: "settings.accent_blue",
        colors: Some(["#2563eb", "#3b82f6", "#1d4ed8"]),
    },
    Accent {
        key: "violet",
        name_key: "settings.accent_violet",
        colors: Some(["#7c3aed", "#8b5cf6", "#6d28d9"]),
    },
    Accent {
        key: "green",
        name_key: "settings.accent_green",
        colors: Some(["#16a34a", "#22c55e", "#15803d"]),
    },
    Accent {
        key: "orange",
        name_key: "settings.accent_orange",
        colors: Some(["#ea580c", "#f97316", "#c2410c"]),
    },
    Accent {
        key: "pink",
        name_key: "settings.accent_pink",
        colors: Some(["#db2777", "#ec4899", "#be185d"]),
    },
    Accent {
        key: "red",
        name_key: "settings.accent_red",
        colors: Some(["#dc2626", "#ef4444", "#b91c1c"]),
    },
];

/// Theme, font and main colour.
///
/// "System" (no theme, or one no longer registered) uses the default light
/// and dark themes and follows the system (see `MusicApp::new`). A chosen
/// theme fills both slots, so the system switching changes nothing.
pub fn apply_look(settings: &Settings, cx: &mut App) {
    let registry = ThemeRegistry::global(cx);
    let (light, dark, mode) = match registry.themes().get(settings.theme.as_str()) {
        Some(chosen) => (chosen.clone(), chosen.clone(), chosen.mode),
        None => (
            registry.default_light_theme().clone(),
            registry.default_dark_theme().clone(),
            ThemeMode::from(cx.window_appearance()),
        ),
    };
    let (light, dark) = (customize(&light, settings), customize(&dark, settings));
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    Theme::change(mode, None, cx);
}

/// A copy of `config` with the settings' font and main colour.
fn customize(config: &ThemeConfig, settings: &Settings) -> Rc<ThemeConfig> {
    let mut config = config.clone();
    if !settings.font_family.is_empty() {
        config.font_family = Some(settings.font_family.clone().into());
    }
    config.font_size = Some(settings.font_size as f32);
    let accent = ACCENTS.iter().find(|a| a.key == settings.accent);
    if let Some([normal, hover, pressed]) = accent.and_then(|a| a.colors) {
        config.colors.primary = Some(normal.into());
        config.colors.primary_hover = Some(hover.into());
        config.colors.primary_active = Some(pressed.into());
        config.colors.primary_foreground = Some("#ffffff".into());
    }
    Rc::new(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every bundled file parses with this gpui-kit version, and no theme name
    /// is used twice (the registry keeps only the first).
    #[test]
    fn builtin_themes_load() {
        let mut registry = ThemeRegistry::default();
        for json in BUILTIN_THEMES {
            registry.load_themes_from_str(json).unwrap();
        }
        let total: usize = BUILTIN_THEMES
            .iter()
            .map(|json| {
                serde_json::from_str::<serde_json::Value>(json).unwrap()["themes"]
                    .as_array()
                    .unwrap()
                    .len()
            })
            .sum();
        assert_eq!(registry.themes().len(), total);
        assert!(registry.themes().contains_key("Tokyo Night"));
    }

    /// A key missing from the locales would show as "<locale>.<key>".
    #[test]
    fn accent_names_are_translated() {
        for accent in ACCENTS {
            assert!(!accent.name().ends_with(accent.name_key), "{}", accent.key);
        }
    }
}
