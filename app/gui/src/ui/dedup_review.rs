//! The dialog that ends a duplicate scan: in each group the user clicks the
//! version to keep, the others are moved.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, Context, Div, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window,
    div, prelude::*, px,
};
use music_core::dedup::{DuplicateGroup, DuplicateKind, SongFile};
use music_core::jobs;

use super::bin_songs::grade_color;
use super::{MusicApp, decimal, format_size, minutes};

impl MusicApp {
    pub(super) fn review_duplicates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<Row> = std::mem::take(&mut self.found)
            .into_iter()
            .map(|group| Row {
                keep: Some(group.keep),
                group,
            })
            .collect();
        let count = rows.len();
        let app = cx.entity().downgrade();
        let root = self.library.root.clone();
        let review = cx.new(|_| DedupReview { app, root, rows });
        window.open_dialog(cx, move |dialog, _, _| {
            let title = match count {
                1 => ts!("dedup.title_one", count = 1),
                n => ts!("dedup.title", count = n),
            };
            dialog.title(title).w(px(900.)).child(review.clone())
        });
    }
}

struct Row {
    group: DuplicateGroup,
    /// The version kept; the others go to duplicates/. None keeps them all.
    keep: Option<usize>,
}

impl Row {
    fn moved(&self) -> impl Iterator<Item = &SongFile> {
        let keep = self.keep;
        self.group
            .files
            .iter()
            .enumerate()
            .filter(move |(i, _)| keep.is_some_and(|k| k != *i))
            .map(|(_, f)| f)
    }
}

/// The dialog's content: one row per group, one card per version.
struct DedupReview {
    app: WeakEntity<MusicApp>,
    root: PathBuf,
    rows: Vec<Row>,
}

impl DedupReview {
    /// The files to move, each once (Laya groups can share a file).
    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self
            .rows
            .iter()
            .flat_map(|r| r.moved().map(|f| f.path.clone()))
            .collect();
        files.sort();
        files.dedup();
        files
    }

    fn clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.files();
        window.close_dialog(cx);
        if files.is_empty() {
            return;
        }
        let _ = self.app.update(cx, |app, cx| {
            app.start(jobs::Task::CleanDuplicates(files), window, cx)
        });
    }

    fn row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let cards: Vec<_> = row
            .group
            .files
            .iter()
            .enumerate()
            .map(|(fx, file)| {
                let name = file
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                song_card(file, row.keep.map(|k| k == fx), &self.root, cx)
                    .id(("dup", ix * 1000 + fx))
                    // the full name, which the card may truncate
                    .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                    .tooltip_show_delay(Duration::from_secs(1))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let keep = &mut this.rows[ix].keep;
                        // clicking the kept version again keeps them all
                        *keep = (*keep != Some(fx)).then_some(fx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        h_flex()
            .items_start()
            .gap_3()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(info_cell(row, cx).w(px(140.)).flex_none())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .children(cards),
            )
    }
}

impl Render for DedupReview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let moving = self.files().len();
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.row(ix, row, cx).into_any_element())
            .collect();

        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(ts!("dedup.help")))
            .child(
                v_flex()
                    .id("dup-rows")
                    .max_h(px(420.))
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("dup-cancel")
                            .ghost()
                            .label(t!("common.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("dup-clean")
                            .primary()
                            .label(match moving {
                                1 => t!("dedup.move_one", count = 1),
                                n => t!("dedup.move", count = n),
                            })
                            .disabled(moving == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.clean(window, cx))),
                    ),
            )
    }
}

/// One version: grade and title on top; folder, length, size and format
/// below. `kept`: Some(true) highlighted, Some(false) moved, None all kept.
fn song_card(file: &SongFile, kept: Option<bool>, root: &Path, cx: &App) -> Div {
    let theme = cx.theme();
    let title = file
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = file
        .path
        .parent()
        .and_then(|p| p.strip_prefix(root).ok())
        .map(|p| format!("{}/", p.display()))
        .unwrap_or_default();
    let format = file
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .unwrap_or_default();
    let (grade, grade_color) = match file.grade {
        Some(g) => (g.as_str(), grade_color(g, cx)),
        None => ("–", theme.muted_foreground),
    };
    let (status, status_color) = match kept {
        Some(true) => (ts!("dedup.kept"), theme.primary),
        Some(false) => ("→ duplicates/".into(), theme.muted_foreground),
        None => (ts!("dedup.kept_all"), theme.muted_foreground),
    };
    let card = v_flex()
        .flex_1()
        .min_w(px(220.))
        .gap_1()
        .px_3()
        .py_2()
        .rounded(theme.radius_lg)
        .border_2()
        .cursor_pointer()
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(px(22.))
                        .text_center()
                        .text_sm()
                        .font_semibold()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(grade_color)
                        .text_color(grade_color)
                        .child(grade),
                )
                .child(div().flex_1().min_w_0().text_sm().truncate().child(title))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .font_semibold()
                        .text_color(status_color)
                        .child(status),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .truncate()
                .child(format!(
                    "{folder} · {} · {} · {format}",
                    minutes(file.seconds),
                    format_size(file.bytes)
                )),
        );
    if kept == Some(true) {
        card.border_color(theme.primary)
            .bg(theme.primary.opacity(0.12))
    } else {
        let hover = theme.list_hover;
        card.border_color(theme.border)
            .opacity(if kept == Some(false) { 0.7 } else { 1.0 })
            .hover(move |s| s.bg(hover))
    }
}

/// Why the files were grouped, and how far apart their lengths are.
fn info_cell(row: &Row, cx: &App) -> Div {
    let theme = cx.theme();
    let group = &row.group;
    let (label, color) = match group.kind {
        DuplicateKind::Exact => (ts!("dedup.same_audio"), theme.success),
        DuplicateKind::SameTitle => (ts!("dedup.same_title"), theme.warning),
        DuplicateKind::Laya(p) => (
            ts!("dedup.laya", percent = format!("{:.0}", p * 100.0)),
            theme.warning,
        ),
    };
    let detail = match group.kind {
        DuplicateKind::Exact => ts!("dedup.exact_copy"),
        _ => {
            let lengths = group.files.iter().map(|f| f.seconds);
            let gap = lengths.clone().fold(f64::MIN, f64::max) - lengths.fold(f64::MAX, f64::min);
            ts!("dedup.to_check", gap = decimal(&format!("{gap:.1}")))
        }
    };
    let detail = match row.keep {
        Some(_) => detail,
        None => ts!("dedup.all_kept"),
    };
    v_flex()
        .gap_0p5()
        .child(div().text_sm().text_color(color).child(label))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(detail),
        )
}
