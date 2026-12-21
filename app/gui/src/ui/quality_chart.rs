//! The quality card under the library card: how many songs fall in each bin
//! of the measure picked above the chart (grade by default). A click on a bar
//! lists its songs (see `bin_songs`).

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::plot::scale::{Scale as _, ScaleBand};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Bounds, ClickEvent, Context, Corners, Div, InteractiveElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div, px,
};
use music_core::audio_analysis::Report;
use music_core::quality::Grade;

use super::{MusicApp, card, decimal};

/// What the chart counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Metric {
    Grade,
    Loudness,
    TruePeak,
    Cutoff,
    Bitrate,
}

/// How a measure is cut into bins: below the first edge, between each pair
/// of edges, above the last one.
struct Scale {
    edges: &'static [f64],
    unit: &'static str,
    /// Bins are `(low, high]` instead of `[low, high)`: so that 0 dBTP,
    /// which does not clip, falls with the songs below it
    right_closed: bool,
    value: fn(&Report) -> f64,
}

impl Metric {
    const ALL: [Metric; 5] = [
        Metric::Grade,
        Metric::Loudness,
        Metric::TruePeak,
        Metric::Cutoff,
        Metric::Bitrate,
    ];

    /// The picker button's id: the same in every language.
    fn id(self) -> &'static str {
        match self {
            Metric::Grade => "metric-grade",
            Metric::Loudness => "metric-loudness",
            Metric::TruePeak => "metric-true-peak",
            Metric::Cutoff => "metric-cutoff",
            Metric::Bitrate => "metric-bitrate",
        }
    }

    fn label(self) -> SharedString {
        match self {
            Metric::Grade => ts!("chart.grade"),
            Metric::Loudness => "LUFS".into(),
            Metric::TruePeak => "dBTP".into(),
            Metric::Cutoff => ts!("chart.cutoff"),
            Metric::Bitrate => ts!("chart.bitrate"),
        }
    }

    fn tooltip(self) -> SharedString {
        match self {
            Metric::Grade => ts!("chart.grade_tooltip"),
            Metric::Loudness => ts!("chart.loudness_tooltip"),
            Metric::TruePeak => ts!("chart.true_peak_tooltip"),
            Metric::Cutoff => ts!("chart.cutoff_tooltip"),
            Metric::Bitrate => ts!("chart.bitrate_tooltip"),
        }
    }

    fn scale(self) -> Option<Scale> {
        let (edges, unit, right_closed, value): (_, _, _, fn(&Report) -> f64) = match self {
            Metric::Grade => return None,
            Metric::Loudness => (
                &[-20., -18., -16., -14., -12., -10., -8., -6.][..],
                "LUFS",
                false,
                |r| r.integrated_lufs,
            ),
            Metric::TruePeak => (&[-4., -3., -2., -1., 0., 1., 2.][..], "dBTP", true, |r| {
                r.true_peak_dbtp
            }),
            Metric::Cutoff => (
                &[15., 16., 17., 18., 19., 20., 21.][..],
                "kHz",
                false,
                |r| r.cutoff_hz as f64 / 1000.,
            ),
            Metric::Bitrate => (
                &[96., 128., 160., 192., 256., 320., 500.][..],
                "kb/s",
                false,
                |r| r.bitrate_kbps as f64,
            ),
        };
        Some(Scale {
            edges,
            unit,
            right_closed,
            value,
        })
    }

    /// The chart's bars for these songs.
    fn bins<'a>(self, songs: impl Iterator<Item = &'a (Report, Grade)>) -> Vec<Bin> {
        let mut counts = vec![0; self.bin_count()];
        for (report, grade) in songs {
            counts[self.bin(report, *grade)] += 1;
        }
        counts
            .into_iter()
            .enumerate()
            .map(|(i, count)| {
                let (band, title) = self.names(i);
                Bin {
                    band: band.into(),
                    title,
                    count,
                }
            })
            .collect()
    }

    fn bin_count(self) -> usize {
        self.scale()
            .map_or(Grade::ALL.len(), |scale| scale.edges.len() + 1)
    }

    /// The bar a song falls in.
    pub(super) fn bin(self, report: &Report, grade: Grade) -> usize {
        match self.scale() {
            // worst to best, left to right, like the other scales
            None => Grade::ALL.len() - 1 - grade as usize,
            Some(scale) => scale.bin((scale.value)(report)),
        }
    }

    /// Bar `i`'s axis label and its tooltip title.
    pub(super) fn names(self, i: usize) -> (String, String) {
        match self.scale() {
            None => {
                let grade = Grade::ALL[Grade::ALL.len() - 1 - i];
                (
                    grade.as_str().into(),
                    format!("{grade} · {}", meaning(grade)),
                )
            }
            Some(scale) => scale.names(i),
        }
    }

    /// The song's measure, with its unit; `None` for the grade, shown apart.
    pub(super) fn value_text(self, report: &Report) -> Option<String> {
        let scale = self.scale()?;
        Some(format!("{} {}", num((scale.value)(report)), scale.unit))
    }

    /// What songs of the same bar are ordered by.
    pub(super) fn sort_key(self, report: &Report) -> f64 {
        self.scale().map_or(0., |scale| (scale.value)(report))
    }
}

impl Scale {
    /// The bin `v` falls in.
    fn bin(&self, v: f64) -> usize {
        self.edges
            .iter()
            .take_while(|&&edge| {
                if self.right_closed {
                    v > edge
                } else {
                    v >= edge
                }
            })
            .count()
    }

    /// Bin `i`'s axis label and its tooltip title.
    fn names(&self, i: usize) -> (String, String) {
        let e = self.edges;
        let (below, above) = if self.right_closed {
            ("≤", ">")
        } else {
            ("<", "≥")
        };
        let band = if i == 0 {
            format!("{below} {}", num(e[0]))
        } else if i == e.len() {
            format!("{above} {}", num(e[i - 1]))
        } else {
            format!("{}…{}", num(e[i - 1]), num(e[i]))
        };
        let title = if i == 0 || i == e.len() {
            format!("{band} {}", self.unit)
        } else {
            let excluded = if self.right_closed { e[i - 1] } else { e[i] };
            t!(
                "chart.range",
                low = num(e[i - 1]),
                high = num(e[i]),
                unit = self.unit,
                excluded = num(excluded)
            )
            .into_owned()
        };
        (band, title)
    }
}

/// A number with the UI language's decimal mark and a true minus sign.
pub(super) fn num(x: f64) -> String {
    let s = if x.fract() == 0. {
        format!("{x:.0}")
    } else {
        format!("{x:.1}")
    };
    decimal(&s).replace('-', "−")
}

/// The bars' layout: set on the chart, and used again to find the clicked bar.
const MAX_BAR_WIDTH: f32 = 30.;
const PADDING_INNER: f32 = 0.4;
const PADDING_OUTER: f32 = 0.2;

/// The bar under `x`, across a chart `width` wide: the nearest one, as the
/// chart's own tooltip picks it.
fn bar_at(bars: usize, x: f32, width: f32) -> Option<usize> {
    if bars == 0 || !(0. ..=width).contains(&x) {
        return None;
    }
    let scale = ScaleBand::new(0..bars, [0., width])
        .max_band_width(MAX_BAR_WIDTH)
        .padding_inner(PADDING_INNER)
        .padding_outer(PADDING_OUTER);
    Some(scale.nearest_index(x))
}

/// One bar of the chart.
struct Bin {
    band: SharedString,
    title: String,
    count: usize,
}

/// What a grade means, for its bar's tooltip: mostly the bitrate the song
/// really had (an audible glitch or clipping costs one grade).
fn meaning(grade: Grade) -> SharedString {
    match grade {
        Grade::A => ts!("chart.grade_a"),
        Grade::B => "≈ 192 kb/s".into(),
        Grade::C => "≈ 128 kb/s".into(),
        Grade::D => "≈ 96 kb/s".into(),
        Grade::E => ts!("chart.grade_e"),
        Grade::F => ts!("chart.grade_f"),
    }
}

impl MusicApp {
    pub(super) fn quality_card(&self, cx: &mut Context<Self>) -> Div {
        let metric = self.metric;
        let bins = metric.bins(self.analyses.values());
        let summary = bins
            .iter()
            .map(|b| t!("chart.summary_item", band = b.band, count = b.count))
            .collect::<Vec<_>>()
            .join(", ");
        let songs = self.stats.in_playlists + self.stats.unsorted;
        let picker = ButtonGroup::new("metric")
            .outline()
            .small()
            .children(Metric::ALL.map(|m| {
                Button::new(m.id())
                    .label(m.label())
                    .tooltip(m.tooltip())
                    .selected(m == metric)
            }))
            .on_click(cx.listener(|app, clicked: &Vec<usize>, _, cx| {
                if let Some(&i) = clicked.first() {
                    app.metric = Metric::ALL[i];
                    cx.notify();
                }
            }));
        let bars = bins.len();
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let chart_bounds = bounds.clone();
        let theme = cx.theme();
        let bar = theme.primary;
        card(cx)
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .text_color(theme.muted_foreground)
                            .child(div().text_sm().child(ts!("chart.title")))
                            .child(div().text_xs().child(ts!(
                                "chart.analyzed",
                                analyzed = self.analyses.len(),
                                total = songs
                            ))),
                    )
                    .child(picker),
            )
            .child(
                div()
                    .id("quality-chart")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .cursor_pointer()
                    // where the chart is, for the click below
                    .child(
                        canvas(move |b, _, _| chart_bounds.set(b), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .on_click(cx.listener(move |app, e: &ClickEvent, window, cx| {
                        let Some(position) = e.mouse_position() else {
                            return;
                        };
                        let b = bounds.get();
                        let x = (position.x - b.origin.x).as_f32();
                        if let Some(i) = bar_at(bars, x, b.size.width.as_f32()) {
                            app.show_bin(i, window, cx);
                        }
                    }))
                    .child(
                        BarChart::new(bins)
                            .band(|b: &Bin| b.band.clone())
                            .value(|b: &Bin| b.count as f64)
                            .fill(move |_, _, _, _| bar)
                            .max_band_width(px(MAX_BAR_WIDTH))
                            .padding_inner(PADDING_INNER)
                            .padding_outer(PADDING_OUTER)
                            .corner_radii(Corners {
                                top_left: px(4.),
                                top_right: px(4.),
                                bottom_left: px(0.),
                                bottom_right: px(0.),
                            })
                            .label(|b: &Bin| match b.count {
                                0 => String::new(),
                                n => n.to_string(),
                            })
                            .name(ts!("chart.songs"))
                            .tooltip_title(|b: &Bin| b.title.clone().into())
                            .tooltip_value(|_, n| format!("{n:.0}").into())
                            .appear_key(metric)
                            .accessibility_label(ts!(
                                "chart.label",
                                metric = metric.label(),
                                summary = summary
                            )),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(metric: Metric, values: &[f64]) -> Vec<usize> {
        let scale = metric.scale().unwrap();
        let mut counts = vec![0; metric.bin_count()];
        for &v in values {
            counts[scale.bin(v)] += 1;
        }
        counts
    }

    #[test]
    fn values_fall_in_the_right_bins() {
        // [-14, -12) holds -14 but not -12
        let c = counts(Metric::Loudness, &[-25., -14., -12.1, -12., -3.]);
        assert_eq!(c, vec![1, 0, 0, 0, 2, 1, 0, 0, 1]);
    }

    #[test]
    fn zero_dbtp_is_not_counted_as_clipping() {
        // (-1, 0] holds 0; (0, 1] starts above it
        let c = counts(Metric::TruePeak, &[0., 0.1, -1.]);
        assert_eq!(c, vec![0, 0, 0, 1, 1, 1, 0, 0]);
    }

    #[test]
    fn bins_are_named_with_their_ends() {
        // the locale is global: tests only ever set French
        music_core::set_language("fr");
        let scale = Metric::TruePeak.scale().unwrap();
        assert_eq!(scale.names(0).0, "≤ −4");
        assert_eq!(scale.names(4).0, "−1…0");
        assert_eq!(scale.names(4).1, "−1 à 0 dBTP (−1 exclu)");
        assert_eq!(scale.names(7).0, "> 2");
        let lufs = Metric::Loudness.scale().unwrap();
        assert_eq!(lufs.names(0).0, "< −20");
        assert_eq!(lufs.names(8).1, "≥ −6 LUFS");
    }

    #[test]
    fn grades_count_every_letter() {
        let report = |cutoff_hz| Report {
            version: 1,
            codec: String::new(),
            sample_rate: 44_100,
            channels: 2,
            duration_s: 1.,
            bitrate_kbps: 320,
            missing_s: 0.,
            bad_packets: 0,
            integrated_lufs: -9.,
            lra: 5.,
            true_peak_dbtp: -1.,
            cutoff_hz,
        };
        let songs = [(report(20_000), Grade::A), (report(17_000), Grade::C)];
        let bins = Metric::Grade.bins(songs.iter());
        let got: Vec<_> = bins.iter().map(|b| (b.band.to_string(), b.count)).collect();
        let bands: Vec<_> = got.iter().map(|(band, _)| band.as_str()).collect();
        assert_eq!(bands, ["F", "E", "D", "C", "B", "A"]);
        assert_eq!(got[3], ("C".into(), 1));
        assert_eq!(got[5], ("A".into(), 1));
    }

    #[test]
    fn a_click_finds_the_bar_under_it() {
        // 6 bars across 600 px: each owns a 100 px column
        assert_eq!(bar_at(6, 10., 600.), Some(0));
        assert_eq!(bar_at(6, 250., 600.), Some(2));
        assert_eq!(bar_at(6, 599., 600.), Some(5));
        assert_eq!(bar_at(6, -1., 600.), None);
        assert_eq!(bar_at(0, 10., 600.), None);
    }

    #[test]
    fn a_song_falls_in_the_bar_that_counts_it() {
        music_core::set_language("fr");
        let report = Report {
            version: 1,
            codec: String::new(),
            sample_rate: 44_100,
            channels: 2,
            duration_s: 1.,
            bitrate_kbps: 320,
            missing_s: 0.,
            bad_packets: 0,
            integrated_lufs: -9.,
            lra: 5.,
            true_peak_dbtp: 0.5,
            cutoff_hz: 16_500,
        };
        for metric in Metric::ALL {
            let bins = metric.bins([(report.clone(), Grade::B)].iter());
            let counted = bins.iter().position(|b| b.count == 1).unwrap();
            assert_eq!(metric.bin(&report, Grade::B), counted, "{metric:?}");
        }
        assert_eq!(Metric::Grade.bin(&report, Grade::B), 4);
        assert_eq!(Metric::TruePeak.value_text(&report).unwrap(), "0,5 dBTP");
    }
}
