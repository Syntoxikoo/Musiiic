//! The dialog a click on a bar of the quality chart opens: the songs in that
//! bar, each one's whole analysis in its tooltip. The ticked ones can be
//! looked for on YouTube in a better copy, which takes their place (see
//! `music_core::upgrade`).

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, Context, Div, Hsla, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    WeakEntity, Window, div, prelude::*, px,
};
use music_core::audio_analysis::Report;
use music_core::jobs;
use music_core::quality::Grade;

use super::quality_chart::{Metric, num};
use super::{MusicApp, format_size, minutes, parse_details};

impl MusicApp {
    /// List the songs in bar `bin` of the chart; nothing for an empty bar.
    pub(super) fn show_bin(&mut self, bin: usize, window: &mut Window, cx: &mut Context<Self>) {
        let metric = self.metric;
        let mut songs: Vec<Song> = self
            .analyses
            .iter()
            .filter(|(_, (report, grade))| metric.bin(report, *grade) == bin)
            .map(|(path, (report, grade))| Song::new(path, report, *grade))
            .collect();
        if songs.is_empty() {
            return;
        }
        songs.sort_by(|a, b| {
            metric
                .sort_key(&a.report)
                .total_cmp(&metric.sort_key(&b.report))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        let title = format!("{} morceau(x) · {}", songs.len(), metric.names(bin).1);
        let app = cx.entity();
        let list = cx.new(|cx| SongList {
            app: app.downgrade(),
            metric,
            root: self.library.root.clone(),
            selected: vec![false; songs.len()],
            songs: songs.into_iter().map(Rc::new).collect(),
            // the search button waits for the running job to end
            _follow_app: cx.observe(&app, |_, _, cx| cx.notify()),
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title.clone()).w(px(720.)).child(list.clone())
        });
    }
}

struct Song {
    path: PathBuf,
    /// The file name without its extension
    title: String,
    report: Report,
    grade: Grade,
}

impl Song {
    fn new(path: &Path, report: &Report, grade: Grade) -> Self {
        Song {
            path: path.to_path_buf(),
            title: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            report: report.clone(),
            grade,
        }
    }
}

/// The dialog's content: one row per song; the ticked ones can be upgraded.
struct SongList {
    app: WeakEntity<MusicApp>,
    metric: Metric,
    root: PathBuf,
    songs: Vec<Rc<Song>>,
    /// Ticked, for each song
    selected: Vec<bool>,
    _follow_app: Subscription,
}

impl SongList {
    /// A song graded A has nothing better to find.
    fn can_upgrade(&self, ix: usize) -> bool {
        self.songs[ix].grade != Grade::A
    }

    fn upgrade(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = self
            .songs
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(song, _)| song.path.clone())
            .collect();
        if files.is_empty() {
            return;
        }
        window.close_dialog(cx);
        let _ = self.app.update(cx, |app, cx| {
            app.start(jobs::Task::Upgrade(files), window, cx)
        });
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let checkbox = Checkbox::new(("bin-pick", ix))
            .checked(self.selected[ix])
            .disabled(!self.can_upgrade(ix))
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                this.selected[ix] = *checked;
                cx.notify();
            }));
        let theme = cx.theme();
        let song = self.songs[ix].clone();
        let folder = song
            .path
            .parent()
            .and_then(|p| p.strip_prefix(&self.root).ok())
            .map(|p| format!("{}/", p.display()))
            .unwrap_or_default();
        let format = song
            .path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        let root = self.root.clone();
        h_flex()
            .id(("bin-song", ix))
            .gap_3()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .hover(|s| s.bg(theme.list_hover))
            .child(checkbox)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().text_sm().truncate().child(song.title.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(format!(
                                "{folder} · {} · {format}",
                                minutes(song.report.duration_s)
                            )),
                    ),
            )
            .children(
                self.metric
                    .value_text(&song.report)
                    .map(|value| div().text_sm().font_semibold().child(value)),
            )
            .child(
                div()
                    .w(px(24.))
                    .text_sm()
                    .font_semibold()
                    .text_right()
                    .text_color(grade_color(song.grade, cx))
                    .child(song.grade.as_str()),
            )
            .tooltip(move |window, cx| {
                let song = song.clone();
                let root = root.clone();
                Tooltip::element(move |_, cx| details(&song, &root, cx)).build(window, cx)
            })
    }
}

impl Render for SongList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let selectable = (0..self.songs.len())
            .filter(|&ix| self.can_upgrade(ix))
            .count();
        let selected = self.selected.iter().filter(|s| **s).count();
        let all = selectable > 0 && selected == selectable;
        let busy = self
            .app
            .upgrade()
            .is_some_and(|app| app.read(cx).job.is_some());
        let rows: Vec<_> = (0..self.songs.len())
            .map(|ix| self.row(ix, cx).into_any_element())
            .collect();
        let header = h_flex()
            .gap_3()
            .px_2()
            .text_xs()
            .text_color(muted)
            .child(
                Checkbox::new("bin-pick-all")
                    .checked(all)
                    .indeterminate(selected > 0 && !all)
                    .disabled(selectable == 0)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        for ix in 0..this.songs.len() {
                            this.selected[ix] = *checked && this.can_upgrade(ix);
                        }
                        cx.notify();
                    })),
            )
            .child(div().flex_1().child("TOUT SÉLECTIONNER"));
        let search = Button::new("bin-upgrade")
            .primary()
            .label(format!("Chercher une meilleure version ({selected})"))
            .disabled(selected == 0 || busy)
            .on_click(cx.listener(|this, _, window, cx| this.upgrade(window, cx)));
        let search = if busy {
            search.tooltip("Une tâche est déjà en cours")
        } else {
            search
        };
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(
                "Cochez des morceaux pour chercher sur YouTube une meilleure version du même \
                 enregistrement : elle prend leur place, l'ancien fichier va dans replaced/. \
                 Survolez un morceau pour voir toute son analyse.",
            ))
            .child(header)
            .child(
                v_flex()
                    .id("bin-songs")
                    .max_h(px(420.))
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .child(
                h_flex()
                    .gap_3()
                    .justify_between()
                    // wraps, so the buttons keep their width
                    .child(div().flex_1().min_w_0().text_xs().text_color(cx.theme().warning).child(
                        "Fermez Rekordbox avant : ses morceaux gardent repères et playlists.",
                    ))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                Button::new("bin-close")
                                    .ghost()
                                    .label("Fermer")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(search),
                    ),
            )
    }
}

/// Green for the good grades, orange for the lossy ones, red for the bad.
pub(super) fn grade_color(grade: Grade, cx: &App) -> Hsla {
    let theme = cx.theme();
    match grade {
        Grade::A | Grade::B => theme.success,
        Grade::C | Grade::D => theme.warning,
        Grade::E | Grade::F => theme.danger,
    }
}

/// The tooltip: everything the analysis measured, and where the file is.
fn details(song: &Song, root: &Path, cx: &App) -> Div {
    let r = &song.report;
    let channels = match r.channels {
        1 => "mono".to_string(),
        2 => "stéréo".to_string(),
        n => format!("{n} canaux"),
    };
    // a cutoff at Nyquist means no encoder low-pass was found
    let cutoff = if r.cutoff_hz >= r.sample_rate / 2 {
        "aucune".to_string()
    } else {
        format!("{} kHz", num(r.cutoff_hz as f64 / 1000.))
    };
    let size = std::fs::metadata(&song.path)
        .map(|m| format_size(m.len()))
        .unwrap_or_else(|_| "?".into());
    let path = song.path.strip_prefix(root).unwrap_or(&song.path);
    let lines = [
        format!("Note : {}", song.grade),
        format!(
            "Format : {} · {} kHz · {channels}",
            r.codec,
            num(r.sample_rate as f64 / 1000.)
        ),
        format!("Durée : {}", minutes(r.duration_s)),
        format!("Taille : {size}"),
        format!("Débit : {} kb/s", r.bitrate_kbps),
        format!("Loudness : {} LUFS", num(r.integrated_lufs)),
        format!("LRA : {} LU", num(r.lra)),
        format!("True peak : {} dBTP", num(r.true_peak_dbtp)),
        format!("Coupure : {cutoff}"),
        format!("Audio manquant : {} s", num(r.missing_s)),
        format!("Paquets corrompus : {}", r.bad_packets),
    ];
    v_flex()
        .w(px(320.))
        .gap_1()
        .child(div().text_sm().font_semibold().child(song.title.clone()))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(path.display().to_string()),
        )
        .child(parse_details(&lines, cx))
}
