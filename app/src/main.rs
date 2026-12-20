// No console window behind the app on Windows (release builds)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod dedup;
mod download;
mod jobs;
mod library;
mod rekordbox;
mod settings;
mod titles;
mod tools;
mod ui;

use gpui_kit::{
    AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx); // first: themes and components
            settings::init(cx); // then the font and main colour over the theme
            let bounds = Bounds::centered(None, size(px(980.), px(660.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Music Downloader".into()),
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
