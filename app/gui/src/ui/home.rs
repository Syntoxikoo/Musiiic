//! The Home screen: the job buttons and the library card. Once songs are
//! graded, the card gets compact and the quality chart goes under it.
//!
//! The quality button grades only songs without a stored analysis; its menu
//! analyses every song again.

use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::chart::PieChart;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, ParentElement as _, SharedString, Styled as _, div,
    prelude::*, px,
};
use music_core::jobs::{self, JobKind};
use music_core::library::Stats;

use super::{MusicApp, Screen, Target, card, format_size};

impl MusicApp {
    pub(super) fn home(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.job.is_some();
        let running = |kind| self.job.as_ref().is_some_and(|j| j.kind() == kind);
        let grade = self.grade_buttons(cx);

        // Two full-height columns: the buttons centred vertically, the cards
        h_flex()
            .items_stretch()
            .gap_4()
            .child(
                v_flex()
                    .justify_center()
                    .gap_3()
                    .w(px(320.))
                    .child(
                        self.tour_target(
                            Target::GoDownload,
                            Button::new("go-download")
                                .primary()
                                .label(t!("home.download"))
                                .on_click(
                                    cx.listener(|app, _, _, cx| app.go(Screen::Download, cx)),
                                ),
                            cx,
                        ),
                    )
                    .child(
                        self.tour_target(
                            Target::Dedup,
                            Button::new("dedup")
                                .label(t!("home.dedup"))
                                .loading(running(JobKind::Dedup))
                                .disabled(busy)
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.start(jobs::Task::FindDuplicates, window, cx)
                                })),
                            cx,
                        ),
                    )
                    .child(
                        self.tour_target(
                            Target::Sort,
                            Button::new("sort")
                                .label(t!("home.sort"))
                                .loading(running(JobKind::Sort))
                                .disabled(busy)
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.start(jobs::Task::Sort { apply: false }, window, cx)
                                })),
                            cx,
                        ),
                    )
                    .child(grade),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_4()
                    .child(self.library_card(cx))
                    .when(!self.analyses.is_empty(), |col| {
                        col.child(self.quality_card(cx))
                    }),
            )
    }

    /// Size, sorted share and list counts. Compact (donut beside the
    /// numbers) when the quality card shares the column.
    fn library_card(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let stats = &self.stats;
        let (sorted_color, unsorted_color) = donut_colors(cx);
        let compact = !self.analyses.is_empty();
        let heading = v_flex()
            .when(!compact, |d| d.items_center())
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(ts!("home.music")),
            )
            .child(div().text_xl().child(format_size(stats.bytes)));
        let lines = v_flex()
            .w_full()
            .gap_2()
            .child(series_line(
                t!("home.in_playlist_folder", folder = self.library.main_folder),
                stats.in_playlists,
                sorted_color,
                theme.muted_foreground,
            ))
            .child(series_line(
                t!("home.unsorted_folder"),
                stats.unsorted,
                unsorted_color,
                theme.muted_foreground,
            ))
            .child(div().h(px(1.)).my_1().bg(theme.border))
            .child(stat_line(
                t!("home.to_download"),
                self.to_download.len(),
                theme.muted_foreground,
            ))
            .child(stat_line(
                t!("home.failed"),
                self.failed.len(),
                theme.muted_foreground,
            ));
        if compact {
            card(cx).child(
                h_flex()
                    .gap_5()
                    .child(library_donut(stats, 150., cx))
                    .child(v_flex().flex_1().gap_3().child(heading).child(lines)),
            )
        } else {
            card(cx)
                .flex_1()
                .items_center()
                .justify_center()
                .gap_4()
                .child(heading)
                .child(library_donut(stats, 220., cx))
                .child(lines)
        }
    }

    /// Grade the new songs, or everything again from the menu; a stop button
    /// beside it while the grading runs.
    fn grade_buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        let grading = self.job.as_ref().filter(|j| j.kind() == JobKind::Grade);
        let Some(job) = grading else {
            let app = cx.entity().downgrade();
            let grade = DropdownButton::new("grade")
                .button(
                    Button::new("grade-new")
                        .flex_1()
                        .label(t!("home.grade"))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.start(jobs::Task::GradeLibrary { force: false }, window, cx)
                        })),
                )
                .menu_accessibility_label(t!("home.other_analyses"))
                .dropdown_menu(move |menu, _, _| {
                    let app = app.clone();
                    menu.item(PopupMenuItem::new(t!("home.regrade_all")).on_click(
                        move |_, window, cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.start(jobs::Task::GradeLibrary { force: true }, window, cx)
                            });
                        },
                    ))
                })
                .disabled(self.job.is_some());
            return self
                .tour_target(Target::Grade, grade, cx)
                .into_any_element();
        };
        // The songs being analysed finish first; the next run picks up the rest.
        h_flex()
            .gap_3()
            .child(
                Button::new("grade-running")
                    .flex_1()
                    .label(t!("home.grade"))
                    .loading(true),
            )
            .child(
                Button::new("grade-stop")
                    .danger()
                    .label(if job.stopping {
                        t!("home.stopping")
                    } else {
                        t!("home.stop")
                    })
                    .disabled(job.stopping)
                    .on_click(cx.listener(|app, _, _, cx| app.stop(cx))),
            )
            .into_any_element()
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
    name: SharedString,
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
fn library_donut(stats: &Stats, diameter: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let total = stats.in_playlists + stats.unsorted;
    let (sorted_color, unsorted_color) = donut_colors(cx);
    let slices = [
        Slice {
            name: ts!("home.in_playlist"),
            count: stats.in_playlists,
            color: sorted_color,
        },
        Slice {
            name: ts!("home.unsorted"),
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
        .size(px(diameter))
        // The centre text sits under the chart, so the slices keep the hover
        .child(
            v_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(if diameter < 200. {
                    div().text_2xl().child(centre)
                } else {
                    div().text_3xl().child(centre)
                })
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(ts!("home.sorted")),
                ),
        )
        .when(total > 0, |this| {
            this.child(
                PieChart::new(slices)
                    .value(|s: &Slice| s.count as f32)
                    .color(|s: &Slice| s.color)
                    .outer_radius(diameter / 2. - 10.)
                    .inner_radius_ratio(0.68)
                    .pad_angle(0.02)
                    .tooltip_name(|s: &Slice| s.name.clone())
                    .tooltip_value(|s: &Slice, _, share| {
                        format!("{} ({:.0}\u{202f}%)", s.count, share).into()
                    })
                    .accessibility_label(t!(
                        "home.donut_label",
                        in_playlists = stats.in_playlists,
                        unsorted = stats.unsorted
                    )),
            )
        })
}

/// A stat line with a colour dot: the donut's legend and its exact counts.
fn series_line(label: impl Into<SharedString>, value: usize, color: Hsla, muted: Hsla) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .child(div().size(px(10.)).rounded_full().bg(color))
        .child(div().flex_1().text_color(muted).child(label.into()))
        .child(value.to_string())
}

fn stat_line(label: impl Into<SharedString>, value: usize, muted: Hsla) -> Div {
    h_flex()
        .w_full()
        .gap_4()
        .justify_between()
        .child(div().text_color(muted).child(label.into()))
        .child(value.to_string())
}
