//! The quality card under the library card: how many songs fall in each bin
//! of the measure picked above the chart (grade by default).

use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{Context, Corners, Div, ParentElement as _, SharedString, Styled as _, div, px};
use music_core::audio_analysis::Report;
use music_core::quality::Grade;

use super::{MusicApp, card};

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

    fn label(self) -> &'static str {
        match self {
            Metric::Grade => "Note",
            Metric::Loudness => "LUFS",
            Metric::TruePeak => "dBTP",
            Metric::Cutoff => "Coupure",
            Metric::Bitrate => "Débit",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Metric::Grade => "Note de qualité, de A à F",
            Metric::Loudness => "Loudness intégrée (LUFS)",
            Metric::TruePeak => "True peak (dBTP) : au-dessus de 0, ça écrête",
            Metric::Cutoff => "Fréquence de coupure (kHz) : trahit le débit d'origine",
            Metric::Bitrate => "Débit du fichier (kb/s)",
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
        let Some(scale) = self.scale() else {
            let mut counts = [0usize; Grade::ALL.len()];
            for (_, grade) in songs {
                counts[*grade as usize] += 1;
            }
            // worst to best, left to right, like the other scales
            return Grade::ALL
                .into_iter()
                .zip(counts)
                .rev()
                .map(|(grade, count)| Bin {
                    band: grade.as_str().into(),
                    title: format!("{grade} · {}", meaning(grade)),
                    count,
                })
                .collect();
        };
        let counts = histogram(songs.map(|(r, _)| (scale.value)(r)), &scale);
        counts
            .into_iter()
            .enumerate()
            .map(|(i, count)| {
                let (band, title) = scale.names(i);
                Bin {
                    band: band.into(),
                    title,
                    count,
                }
            })
            .collect()
    }
}

impl Scale {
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
            format!(
                "{} à {} {} ({} exclu)",
                num(e[i - 1]),
                num(e[i]),
                self.unit,
                num(excluded)
            )
        };
        (band, title)
    }
}

/// How many values fall in each of the scale's `edges.len() + 1` bins.
fn histogram(values: impl Iterator<Item = f64>, scale: &Scale) -> Vec<usize> {
    let mut counts = vec![0; scale.edges.len() + 1];
    for v in values {
        let bin = scale
            .edges
            .iter()
            .take_while(|&&edge| {
                if scale.right_closed {
                    v > edge
                } else {
                    v >= edge
                }
            })
            .count();
        counts[bin] += 1;
    }
    counts
}

/// A number the French way: comma decimal, true minus sign.
fn num(x: f64) -> String {
    let s = if x.fract() == 0. {
        format!("{x:.0}")
    } else {
        format!("{x:.1}")
    };
    s.replace('.', ",").replace('-', "−")
}

/// One bar of the chart.
struct Bin {
    band: SharedString,
    title: String,
    count: usize,
}

/// What a grade means, for its bar's tooltip: mostly the bitrate the song
/// really had (an audible glitch or clipping costs one grade).
fn meaning(grade: Grade) -> &'static str {
    match grade {
        Grade::A => "sans perte ou ≥ 256 kb/s",
        Grade::B => "≈ 192 kb/s",
        Grade::C => "≈ 128 kb/s",
        Grade::D => "≈ 96 kb/s",
        Grade::E => "très compressé",
        Grade::F => "cassé : silence ou audio manquant",
    }
}

impl MusicApp {
    pub(super) fn quality_card(&self, cx: &mut Context<Self>) -> Div {
        let metric = self.metric;
        let bins = metric.bins(self.analyses.values());
        let summary = bins
            .iter()
            .map(|b| format!("{} : {}", b.band, b.count))
            .collect::<Vec<_>>()
            .join(", ");
        let songs = self.stats.in_playlists + self.stats.unsorted;
        let picker = ButtonGroup::new("metric")
            .outline()
            .small()
            .children(Metric::ALL.map(|m| {
                Button::new(m.label())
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
                            .child(div().text_sm().child("QUALITÉ AUDIO"))
                            .child(
                                div().text_xs().child(format!(
                                    "{} analysé(s) sur {songs}",
                                    self.analyses.len()
                                )),
                            ),
                    )
                    .child(picker),
            )
            .child(
                div().flex_1().min_h_0().w_full().child(
                    BarChart::new(bins)
                        .band(|b: &Bin| b.band.clone())
                        .value(|b: &Bin| b.count as f64)
                        .fill(move |_, _, _, _| bar)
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
                        .name("Morceaux")
                        .tooltip_title(|b: &Bin| b.title.clone().into())
                        .tooltip_value(|_, n| format!("{n:.0}").into())
                        .appear_key(metric)
                        .accessibility_label(format!(
                            "Morceaux par {} : {summary}",
                            metric.label()
                        )),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(metric: Metric, values: &[f64]) -> Vec<usize> {
        histogram(values.iter().copied(), &metric.scale().unwrap())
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
}
