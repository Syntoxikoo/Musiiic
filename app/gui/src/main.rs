// No console window behind the app on Windows (release builds)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
extern crate rust_i18n;

// `t!("key")` everywhere in the crate; a key missing in a language shows the French
i18n!("locales", fallback = "fr");

/// `t!` as a `SharedString`, for what `t!`'s `Cow<str>` doesn't fit: `.child(…)`,
/// descriptions, struct fields.
macro_rules! ts {
    ($($arg:tt)*) => {
        gpui_kit::SharedString::from(t!($($arg)*))
    };
}

mod ui;

use gpui_kit::{
    AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            set_dock_icon();
            gpui_kit::init(cx); // first: themes and components
            ui::init(cx); // then the settings: font and main colour over the theme
            let bounds = Bounds::centered(None, size(px(980.), px(660.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("MUSIIIC".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            // gpui_kit::open_window wraps the view in a `Root`, which draws notifications
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ui::MusicApp::new(window, cx))
            })
            .detach_and_log_err(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}

/// A bare binary has no bundle to take an icon from: give the Dock ours.
/// (Windows: the icon is in the .exe, see build.rs.)
#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use objc2::{AnyThread as _, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(include_bytes!("../assets/icon.png"));
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        // SAFETY: on the main thread, with a valid image
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
    }
}

#[cfg(not(target_os = "macos"))]
fn set_dock_icon() {}
