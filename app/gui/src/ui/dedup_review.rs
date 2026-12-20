//! The dialog that ends a duplicate scan: the user picks the files to move.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    App, Context, Div, IntoElement, ParentElement as _, Render, Styled as _, WeakEntity, Window,
    div, prelude::*, px,
};
use music_core::dedup::{DuplicateKind, DuplicatePair, SongFile};
use music_core::jobs;

use super::{MusicApp, format_size};

impl MusicApp {
    pub(super) fn review_duplicates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<Row> = std::mem::take(&mut self.found)
            .into_iter()
            .map(|pair| Row {
                // only identical audio is ticked: the rest needs a look
                selected: pair.kind == DuplicateKind::Exact,
                pair,
            })
            .collect();
        let title = format!("{} doublon(s) trouvé(s)", rows.len());
        let app = cx.entity().downgrade();
        let root = self.library.root.clone();
        let review = cx.new(|_| DedupReview { app, root, rows });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(900.))
                .child(review.clone())
        });
    }
}

struct Row {
    pair: DuplicatePair,
    /// Move `pair.remove` to duplicates/
    selected: bool,
}

/// The dialog's content: one row per pair, ticked rows get cleaned.
struct DedupReview {
    app: WeakEntity<MusicApp>,
    root: PathBuf,
    rows: Vec<Row>,
}

impl DedupReview {
    fn clean(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut files: Vec<PathBuf> = self
            .rows
            .iter()
            .filter(|r| all || r.selected)
            .map(|r| r.pair.remove.path.clone())
            .collect();
        files.sort();
        files.dedup();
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
        h_flex()
            .gap_3()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Checkbox::new(("dup", ix))
                    .checked(row.selected)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.rows[ix].selected = *checked;
                        cx.notify();
                    })),
            )
            .child(song_cell(&row.pair.keep, &self.root, cx).flex_1().min_w_0())
            .child(
                Button::new(("swap", ix))
                    .ghost()
                    .small()
                    .label("⇄")
                    .tooltip("Garder l'autre fichier")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let pair = &mut this.rows[ix].pair;
                        std::mem::swap(&mut pair.keep, &mut pair.remove);
                        cx.notify();
                    })),
            )
            .child(
                song_cell(&row.pair.remove, &self.root, cx)
                    .flex_1()
                    .min_w_0(),
            )
            .child(info_cell(&row.pair, cx).w(px(160.)))
    }
}

impl Render for DedupReview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let selected = self.rows.iter().filter(|r| r.selected).count();
        let all = selected == self.rows.len();
        let header = h_flex()
            .gap_3()
            .px_2()
            .text_xs()
            .text_color(muted)
            .child(
                Checkbox::new("dup-all")
                    .checked(all)
                    .indeterminate(selected > 0 && !all)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        for row in &mut this.rows {
                            row.selected = *checked;
                        }
                        cx.notify();
                    })),
            )
            .child(div().flex_1().child("TITRE 1 · GARDÉ"))
            // the width of the swap button
            .child(div().w(px(28.)))
            .child(div().flex_1().child("TITRE 2 · DÉPLACÉ"))
            .child(div().w(px(160.)).child("INFOS"));
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.row(ix, row, cx).into_any_element())
            .collect();

        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(
                "Les fichiers cochés de la colonne « Titre 2 » vont dans duplicates/ \
                 (rien n'est supprimé). ⇄ change le fichier gardé.",
            ))
            .child(header)
            .child(
                v_flex()
                    .id("dup-rows")
                    .max_h(px(360.))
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
                            .label("Annuler")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("dup-all-clean")
                            .outline()
                            .label("Tout nettoyer")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.clean(true, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("dup-clean")
                            .primary()
                            .label(format!("Nettoyer la sélection ({selected})"))
                            .disabled(selected == 0)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.clean(false, window, cx)),
                            ),
                    ),
            )
    }
}

/// Title on top; folder, length, size and format below.
fn song_cell(file: &SongFile, root: &Path, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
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
    v_flex()
        .gap_0p5()
        .child(div().text_sm().truncate().child(title))
        .child(div().text_xs().text_color(muted).truncate().child(format!(
            "{folder} · {} · {} · {format}",
            minutes(file.seconds),
            format_size(file.bytes)
        )))
}

/// Why the two files were paired, and how far apart their lengths are.
fn info_cell(pair: &DuplicatePair, cx: &App) -> Div {
    let theme = cx.theme();
    let (label, color) = match pair.kind {
        DuplicateKind::Exact => ("Son identique".to_string(), theme.success),
        DuplicateKind::SameTitle => ("Même titre".to_string(), theme.warning),
        DuplicateKind::Laya(p) => (format!("Laya {:.0} %", p * 100.0), theme.warning),
    };
    let detail = match pair.kind {
        DuplicateKind::Exact => "Copie exacte".to_string(),
        _ => {
            let gap = (pair.keep.seconds - pair.remove.seconds).abs();
            format!("À vérifier · Δ {} s", format!("{gap:.1}").replace('.', ","))
        }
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

/// 245.3 → "4:05"
fn minutes(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_as_minutes() {
        assert_eq!(minutes(245.3), "4:05");
        assert_eq!(minutes(59.6), "1:00");
    }
}
