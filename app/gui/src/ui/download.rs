//! The Download screen: paste songs, start the downloads, see both lists.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, ParentElement as _, SharedString, Styled as _, div, prelude::*,
};
use music_core::jobs::{self, JobKind};
use music_core::library::{self, List};

use super::{MusicApp, Screen, Target, card};

impl MusicApp {
    pub(super) fn download(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.job.is_some();
        let downloading = self.job.as_ref().filter(|j| j.kind() == JobKind::Download);
        let current = downloading.map(|j| j.line.clone());

        let start = Button::new("start")
            .flex_1()
            .primary()
            .label(match downloading {
                Some(job) => t!(
                    "download.downloading",
                    current = job.done + 1,
                    total = job.total.max(1)
                ),
                None => t!("download.start"),
            })
            .loading(downloading.is_some())
            .disabled(busy || self.to_download.is_empty())
            .on_click(
                cx.listener(|app, _, window, cx| app.start(jobs::Task::Download, window, cx)),
            );
        // Songs not downloaded yet stay in the list: the next download resumes.
        let stop = downloading.map(|job| {
            Button::new("stop")
                .danger()
                .label(if job.stopping {
                    t!("home.stopping")
                } else {
                    t!("home.stop")
                })
                .disabled(job.stopping)
                .on_click(cx.listener(|app, _, _, cx| app.stop(cx)))
        });

        let clear = |id: &'static str, empty: bool, list: List| {
            Button::new(id)
                .ghost()
                .label(t!("download.clear"))
                .disabled(busy || empty)
                .on_click(cx.listener(move |app, _, window, cx| {
                    if app.job.is_none() {
                        app.change_lists(|| list.clear(), window, cx);
                    }
                }))
        };
        let todo_footer = h_flex()
            .justify_end()
            .child(clear(
                "clear-todo",
                self.to_download.is_empty(),
                List::ToDownload,
            ))
            .into_any_element();
        let failed_footer = h_flex()
            .justify_end()
            .gap_2()
            .when(!self.failed.is_empty(), |d| {
                d.child(
                    Button::new("retry")
                        .outline()
                        .label(t!("download.retry_all"))
                        .disabled(busy)
                        .on_click(cx.listener(|app, _, window, cx| {
                            if app.job.is_none() {
                                app.change_lists(library::retry_failed, window, cx);
                            }
                        })),
                )
            })
            .child(clear("clear-failed", self.failed.is_empty(), List::Failed))
            .into_any_element();

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Button::new("back")
                            .ghost()
                            .label(t!("common.back"))
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Home, cx))),
                    )
                    .child(
                        self.tour_target(
                            Target::Paste,
                            Button::new("paste")
                                .label(t!("download.paste"))
                                .on_click(cx.listener(|app, _, window, cx| app.paste(window, cx))),
                            cx,
                        )
                        .flex_1(),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(self.tour_target(Target::Start, start, cx).flex_1())
                    .children(stop),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .flex_1()
                    .min_h_0()
                    .child(song_list(
                        "todo",
                        ts!("download.to_download", count = self.to_download.len()),
                        &self.to_download,
                        current.as_deref(),
                        Some(todo_footer),
                        cx,
                    ))
                    .child(song_list(
                        "failed",
                        ts!("download.failed", count = self.failed.len()),
                        &self.failed,
                        None,
                        Some(failed_footer),
                        cx,
                    )),
            )
    }
}

fn song_list(
    id: &'static str,
    title: SharedString,
    songs: &[String],
    current: Option<&str>,
    footer: Option<AnyElement>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    card(cx)
        .flex_1()
        .h_full()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(title),
        )
        .child(
            TextView::markdown(id, songs_markdown(songs, current))
                .flex_1()
                .min_h_0()
                .scrollable(true)
                .selectable(true),
        )
        .children(footer)
}

/// One bullet per song; the one downloading now is in bold.
fn songs_markdown(songs: &[String], current: Option<&str>) -> String {
    songs
        .iter()
        .map(|song| {
            let text = escape_markdown(song);
            if current == Some(song.as_str()) {
                format!("- **{text}**\n")
            } else {
                format!("- {text}\n")
            }
        })
        .collect()
}

/// Song names can hold `*`, `_`, `[`, `#`…: escape them so they show as typed.
fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
