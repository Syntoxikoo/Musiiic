//! Is a downloaded copy the same recording as a song, and how far is it
//! shifted?
//!
//! Rekordbox keeps a track's cue points, loops and beat grid in
//! milliseconds from the start of the file. A copy that takes the song's
//! place must start at the same instant, to the millisecond, or every cue
//! lands off the beat. So the two are lined up first: the copy's start is
//! cut or padded by the shift measured here.
//!
//! Both files are decoded to mono at [`RATE`] (ffmpeg). Below 5.5 kHz, a
//! low-passed mp3 and a full-band copy of the same recording look alike, so
//! the comparison ignores the quality difference. A window of the song is
//! slid along the copy's start (normalised cross-correlation, computed with
//! an FFT); the best match gives the shift and how alike they are.

use std::path::Path;

use anyhow::{Context as _, bail};
use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

use crate::tools;

/// Samples per second compared: 0.09 ms apart, so a shift is exact to a
/// tenth of a millisecond.
pub const RATE: u32 = 11_025;
/// The largest shift looked for, either way: a video's intro, a missing
/// silence.
const MAX_SHIFT_S: f64 = 15.0;
/// How much of the song is compared.
const WINDOW_S: f64 = 30.0;
/// A shorter song can't be compared.
const MIN_WINDOW_S: f64 = 5.0;
/// Two encodings of one recording match at 0.9 and above; another take or
/// another song stays under 0.3.
const SAME_RECORDING: f32 = 0.7;

/// Where the song starts in the copy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Alignment {
    /// The copy's audio at `t + shift_s` is the song's at `t`: positive, the
    /// copy has more before the song starts; negative, it lacks the song's
    /// first `-shift_s` seconds.
    pub shift_s: f64,
    /// How alike they are at that shift, from -1 to 1.
    pub similarity: f32,
}

impl Alignment {
    pub fn same_recording(&self) -> bool {
        self.similarity >= SAME_RECORDING
    }
}

/// How much of a file [`compare`] needs: the song's window plus the largest
/// shift each way.
pub const NEEDED_S: f64 = 2.0 * MAX_SHIFT_S + WINDOW_S;

/// The best alignment of `copy` on `song` (both mono at [`RATE`], from their
/// start), or `None` when the song is too short or silent.
pub fn compare(song: &[f32], copy: &[f32]) -> Option<Alignment> {
    let rate = RATE as f64;
    let max_shift = (MAX_SHIFT_S * rate) as usize;
    // The song's window starts after the largest shift, so a copy that lacks
    // the song's start can still match it.
    let start = max_shift.min(song.len().saturating_sub((MIN_WINDOW_S * rate) as usize));
    let window = song
        .len()
        .saturating_sub(start)
        .min((WINDOW_S * rate) as usize);
    if window < (MIN_WINDOW_S * rate) as usize {
        return None;
    }
    let x = &song[start..start + window];
    let y = &copy[..copy.len().min(start + window + max_shift)];
    if y.len() < window {
        return None;
    }
    let x_energy: f64 = x.iter().map(|v| f64::from(*v).powi(2)).sum();
    if x_energy <= 0.0 {
        return None;
    }

    // dot[k] = Σ x[i]·y[i + k], for every k that keeps the window inside y
    let dot = cross_correlation(x, y);
    // energy of y[k .. k + window], from running sums
    let mut sums = Vec::with_capacity(y.len() + 1);
    sums.push(0.0f64);
    for v in y {
        sums.push(sums.last().unwrap() + f64::from(*v).powi(2));
    }
    let lags = y.len() - window + 1;
    let (lag, similarity) = (0..lags)
        .map(|k| {
            let y_energy = sums[k + window] - sums[k];
            let s = if y_energy > 0.0 {
                dot[k] / (x_energy * y_energy).sqrt()
            } else {
                0.0
            };
            (k, s)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    Some(Alignment {
        shift_s: (lag as f64 - start as f64) / rate,
        similarity: similarity as f32,
    })
}

/// `Σ x[i]·y[i + k]` for k in `0..=y.len() - x.len()`, by FFT.
fn cross_correlation(x: &[f32], y: &[f32]) -> Vec<f64> {
    let n = (x.len() + y.len()).next_power_of_two();
    let mut planner = RealFftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(n);
    let inverse = planner.plan_fft_inverse(n);
    let spectrum = |signal: &[f32]| {
        let mut input = vec![0.0; n];
        for (slot, v) in input.iter_mut().zip(signal) {
            *slot = f64::from(*v);
        }
        let mut out = forward.make_output_vec();
        forward.process(&mut input, &mut out).expect("FFT sizes");
        out
    };
    let (fx, fy) = (spectrum(x), spectrum(y));
    let mut product: Vec<Complex<f64>> = fx.iter().zip(&fy).map(|(a, b)| a.conj() * b).collect();
    // a real signal's spectrum has real ends: the rounding errors go
    product[0].im = 0.0;
    product[n / 2].im = 0.0;
    let mut out = inverse.make_output_vec();
    inverse.process(&mut product, &mut out).expect("FFT sizes");
    out.truncate(y.len() - x.len() + 1);
    out.iter().map(|v| v / n as f64).collect()
}

/// The first `seconds` of a file, mono at [`RATE`], decoded by ffmpeg.
pub async fn decode(ffmpeg: &Path, path: &Path, seconds: f64) -> anyhow::Result<Vec<f32>> {
    let mut command = tools::command(ffmpeg);
    command
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-t", &format!("{seconds:.3}"), "-vn", "-ac", "1"])
        .args(["-ar", &RATE.to_string(), "-f", "f32le", "-"]);
    let output = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .output()
        .await
        .context(t!("align.ffmpeg_not_started"))?;
    if !output.status.success() {
        bail!(
            "{}",
            t!(
                "align.decode_failed",
                error = String::from_utf8_lossy(&output.stderr).trim()
            )
        );
    }
    Ok(output
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reproducible noise with a rhythm, like music: bursts every 0.5 s.
    fn music(seconds: f64, seed: u64) -> Vec<f32> {
        let mut state = seed;
        (0..(seconds * RATE as f64) as usize)
            .map(|i| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                let noise = (state >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                let beat = if i % (RATE as usize / 2) < 800 {
                    1.0
                } else {
                    0.3
                };
                noise * beat
            })
            .collect()
    }

    fn shifted(song: &[f32], shift_s: f64) -> Vec<f32> {
        let n = (shift_s.abs() * RATE as f64).round() as usize;
        if shift_s >= 0.0 {
            let mut copy = music(shift_s, 99);
            copy.extend_from_slice(song);
            copy
        } else {
            song[n..].to_vec()
        }
    }

    #[test]
    fn finds_an_intro_the_copy_adds_or_lacks() {
        let song = music(120.0, 1);
        for shift in [0.0, 0.0371, 2.5, 14.0, -0.0213, -3.0] {
            let found = compare(&song, &shifted(&song, shift)).unwrap();
            assert!(
                (found.shift_s - shift).abs() < 0.5 / RATE as f64 + 1e-9,
                "{shift} s found as {} s",
                found.shift_s
            );
            assert!(found.same_recording(), "{shift} s: {}", found.similarity);
        }
    }

    #[test]
    fn a_quieter_noisier_copy_is_still_the_same_recording() {
        let song = music(90.0, 2);
        let hiss = music(90.0, 3);
        let copy: Vec<f32> = song
            .iter()
            .zip(&hiss)
            .map(|(s, h)| 0.5 * s + 0.05 * h)
            .collect();
        let found = compare(&song, &shifted(&copy, 1.0)).unwrap();
        assert!(found.same_recording(), "{}", found.similarity);
        assert!((found.shift_s - 1.0).abs() < 1e-3);
    }

    #[test]
    fn another_song_is_not() {
        let found = compare(&music(90.0, 4), &music(90.0, 5)).unwrap();
        assert!(!found.same_recording(), "{}", found.similarity);
    }

    #[test]
    fn too_short_or_silent_says_nothing() {
        assert_eq!(compare(&music(3.0, 6), &music(60.0, 6)), None);
        assert_eq!(
            compare(&vec![0.0; 60 * RATE as usize], &music(60.0, 7)),
            None
        );
    }

    #[test]
    fn a_short_song_is_compared_from_its_start() {
        let song = music(12.0, 8);
        let found = compare(&song, &shifted(&song, 0.5)).unwrap();
        assert!((found.shift_s - 0.5).abs() < 1e-3, "{}", found.shift_s);
    }
}
