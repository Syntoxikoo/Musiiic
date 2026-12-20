//! The UI's copy of the settings, in a GPUI global. Each change is saved to
//! the file and restyles the app if it touched the look.

use gpui_kit::{App, Global};

use super::theme;
use music_core::settings::Settings;

struct Current(Settings);

impl Global for Current {}

/// Load the themes and the settings, and apply the look. After `gpui_kit::init`.
pub fn init(cx: &mut App) {
    theme::load_builtin_themes(cx);
    cx.set_global(Current(Settings::load()));
    // after gpui-kit has reloaded the active theme from the changed registry
    cx.defer(|cx| theme::apply_look(&get(cx).clone(), cx));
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
    if !same_look(&settings, &before) {
        theme::apply_look(&settings, cx);
    }
    cx.set_global(Current(settings));
}

fn same_look(a: &Settings, b: &Settings) -> bool {
    (&a.theme, &a.font_family, a.font_size, &a.accent)
        == (&b.theme, &b.font_family, b.font_size, &b.accent)
}
