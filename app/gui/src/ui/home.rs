//! The Home screen: the job buttons and the library card.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::chart::PieChart;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{App, Context, Div, Hsla, ParentElement as _, Styled as _, div, prelude::*, px};
use music_core::jobs::{self, JobKind};
use music_core::library::Stats;

use super::{MusicApp, Screen, card, format_size};

impl MusicApp {
    pub(super) fn home(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.job.is_some();
        let running = |kind| self.job.as_ref().is_some_and(|j| j.kind() == kind);
        let theme = cx.theme();
        let stats = &self.stats;
        let (sorted_color, unsorted_color) = donut_colors(cx);

        // Two full-height columns: the buttons centred vertically, the stats card
        h_flex()
            .items_stretch()
            .gap_4()
            .child(
                v_flex()
                    .justify_center()
                    .gap_3()
                    .w(px(320.))
                    .child(
                        Button::new("go-download")
                            .primary()
                            .label("Télécharger de la musique")
                            .on_click(cx.listener(|app, _, _, cx| app.go(Screen::Download, cx))),
                    )
                    .child(
                        Button::new("dedup")
                            .label("Nettoyer les doublons")
                            .loading(running(JobKind::Dedup))
                            .disabled(busy)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.start(jobs::Task::FindDuplicates, window, cx)
                            })),
                    )
                    .child(
                        Button::new("sort")
                            .label("Mettre à jour les dossiers")
                            .loading(running(JobKind::Sort))
                            .disabled(busy)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.start(jobs::Task::Sort { apply: false }, window, cx)
                            })),
                    ),
            )
            .child(
                card(cx)
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("MUSIQUE"),
                            )
                            .child(div().text_xl().child(format_size(stats.bytes))),
                    )
                    .child(library_donut(stats, cx))
                    .child(
                        v_flex()
                            .w_full()
                            .gap_2()
                            .child(series_line(
                                "Dans une playlist (in-play/)",
                                stats.in_playlists,
                                sorted_color,
                                theme.muted_foreground,
                            ))
                            .child(series_line(
                                "Non triés (unsorted/)",
                                stats.unsorted,
                                unsorted_color,
                                theme.muted_foreground,
                            ))
                            .child(div().h(px(1.)).my_1().bg(theme.border))
                            .child(stat_line(
                                "À télécharger",
                                self.to_download.len(),
                                theme.muted_foreground,
                            ))
                            .child(stat_line(
                                "Échecs",
                                self.failed.len(),
                                theme.muted_foreground,
                            )),
                    ),
            )
    }
}

/// The donut's colours, from the theme's main colour (or the one chosen in
/// the settings): solid for in-play/, faded for unsorted/. They differ in
/// lightness, not hue, so they stay apart for colour-blind eyes too.
fn donut_colors(cx: &App) -> (Hsla, Hsla) {
    let primary = cx.theme().primary;
    (primary, primary.opacity(0.35))
}

/// One slice of the library donut.
struct Slice {
    name: &'static str,
    count: usize,
    color: Hsla,
}

/// Rounded share of `part` in `total`, in percent.
fn percent(part: usize, total: usize) -> usize {
    if total == 0 {
        0
    } else {
        (part * 100 + total / 2) / total
    }
}

/// in-play/ against unsorted/, with the sorted share in the hole.
fn library_donut(stats: &Stats, cx: &App) -> Div {
    let theme = cx.theme();
    let total = stats.in_playlists + stats.unsorted;
    let (sorted_color, unsorted_color) = donut_colors(cx);
    let slices = [
        Slice {
            name: "Dans une playlist",
            count: stats.in_playlists,
            color: sorted_color,
        },
        Slice {
            name: "Non triés",
            count: stats.unsorted,
            color: unsorted_color,
        },
    ];
    let centre = if total == 0 {
        "—".to_string()
    } else {
        format!("{}\u{202f}%", percent(stats.in_playlists, total))
    };
    div()
        .relative()
        .size(px(220.))
        // The centre text sits under the chart, so the slices keep the hover
        .child(
            v_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(div().text_3xl().child(centre))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("triés"),
                ),
        )
        .when(total > 0, |this| {
            this.child(
                PieChart::new(slices)
                    .value(|s: &Slice| s.count as f32)
                    .color(|s: &Slice| s.color)
                    .outer_radius(100.)
                    .inner_radius_ratio(0.68)
                    .pad_angle(0.02)
                    .tooltip_name(|s: &Slice| s.name.into())
                    .tooltip_value(|s: &Slice, _, share| {
                        format!("{} ({:.0}\u{202f}%)", s.count, share).into()
                    })
                    .accessibility_label(format!(
                        "{} morceaux dans une playlist, {} non triés",
                        stats.in_playlists, stats.unsorted
                    )),
            )
        })
}

/// A stat line with a colour dot: the donut's legend and its exact counts.
fn series_line(label: &'static str, value: usize, color: Hsla, muted: Hsla) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .child(div().size(px(10.)).rounded_full().bg(color))
        .child(div().flex_1().text_color(muted).child(label))
        .child(value.to_string())
}

fn stat_line(label: &'static str, value: usize, muted: Hsla) -> Div {
    h_flex()
        .w_full()
        .gap_4()
        .justify_between()
        .child(div().text_color(muted).child(label))
        .child(value.to_string())
}
