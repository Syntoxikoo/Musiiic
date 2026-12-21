use ebur128::{EbuR128, Mode};
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use symphonia::core::codecs::audio::{AudioDecoderOptions, well_known::CODEC_ID_MP3};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, TrackType, probe::Hint};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Reported for silence, where the real value is -inf (the R128 absolute gate is -70 LUFS).
const SILENCE_DB: f64 = -70.0;
const FFT_SIZE: usize = 4096;
const HOP: usize = FFT_SIZE / 2;
const BINS: usize = FFT_SIZE / 2 + 1;
/// Spectrum is smoothed over +-9 bins (about 200 Hz at 44.1 kHz) so one dip is not a cliff.
const SMOOTH_HALF_WIDTH: usize = 9;
/// The cliff is measured as the level lost over this many (smoothed) bins, about 215 Hz.
const CLIFF_SPAN: usize = 20;
/// A drop smaller than this over `CLIFF_SPAN` is natural roll-off, not an encoder low-pass.
const MIN_DROP_DB: f64 = 20.0;
/// Encoders do not low-pass below this, so ignore any drop under it (bass, vocals).
const MIN_CUTOFF_HZ: f64 = 8_000.0;

pub struct Analysis {
    /// Symphonia's short name for the codec: "mp3", "aac", "flac", "pcm_s16le"…
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub frames_decoded: u64,
    pub frames_expected: Option<u64>,
    pub bad_packets: u32, // DecodeError count
    /// Size of the file, and of the ID3v2 tag at its start (0 if none).
    pub file_bytes: u64,
    pub tag_bytes: u64,
    /// The file is just tag + packets (mp3), so skipped bytes mean skipped audio.
    pub raw_packet_stream: bool,
    /// Bytes of audio the demuxer handed to the decoder.
    pub packet_bytes: u64,
    pub integrated_lufs: f64,
    pub lra: f64,
    pub true_peak_dbtp: f64,
    pub cutoff_hz: f32,
}

impl Analysis {
    /// Bytes the demuxer skipped over (corruption it resynced past, or a cut-off tail).
    /// Only meaningful when `raw_packet_stream` is set.
    pub fn unparsed_bytes(&self) -> u64 {
        self.file_bytes
            .saturating_sub(self.tag_bytes)
            .saturating_sub(self.packet_bytes)
    }

    /// Best estimate of the frames that were not decoded: the larger of two independent
    /// measures.
    ///
    /// * Container: announced length minus decoded frames. For mp3 without a Xing header
    ///   symphonia only guesses the length from the file size, which is wrong for VBR.
    /// * Bytes (mp3 only): skipped bytes converted to frames at this file's own
    ///   frames-per-byte rate. A demuxer that resyncs past garbage reports no error and its
    ///   timestamps just count packets, so `bad_packets` alone misses most of the loss.
    pub fn missing_frames(&self) -> u64 {
        let by_container = self
            .frames_expected
            .map_or(0, |e| e.saturating_sub(self.frames_decoded));
        let by_bytes = if self.raw_packet_stream && self.packet_bytes > 0 {
            let per_byte = self.frames_decoded as f64 / self.packet_bytes as f64;
            (self.unparsed_bytes() as f64 * per_byte).round() as u64
        } else {
            0
        };
        by_container.max(by_bytes)
    }

    pub fn report(&self) -> Report {
        let rate = self.sample_rate.max(1) as f64;
        let duration_s = self.frames_decoded as f64 / rate;
        let bitrate_kbps = if duration_s > 0.0 {
            (self.packet_bytes as f64 * 8.0 / duration_s / 1000.0).round() as u32
        } else {
            0
        };
        Report {
            version: REPORT_VERSION,
            codec: self.codec.clone(),
            sample_rate: self.sample_rate,
            channels: self.channels,
            duration_s: round_to(duration_s, 0.01),
            bitrate_kbps,
            missing_s: round_to(self.missing_frames() as f64 / rate, 0.01),
            bad_packets: self.bad_packets,
            integrated_lufs: round_to(self.integrated_lufs, 0.1),
            lra: round_to(self.lra, 0.1),
            true_peak_dbtp: round_to(self.true_peak_dbtp, 0.1),
            cutoff_hz: round_to(self.cutoff_hz as f64, 10.0) as u32,
        }
    }
}

/// Bump when the measurements change meaning (a new cutoff detector, a new field…): files
/// carrying an older report are analysed again.
pub const REPORT_VERSION: u32 = 1;

/// What is kept of an [`Analysis`] in the file's tags, as JSON: enough to grade the file again
/// without decoding it. Raw byte counts are left out, since writing the tag changes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub version: u32,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub duration_s: f64,
    /// Average over the decoded audio, tags excluded.
    pub bitrate_kbps: u32,
    /// Audio lost to corruption or truncation (see [`Analysis::missing_frames`]).
    pub missing_s: f64,
    pub bad_packets: u32,
    pub integrated_lufs: f64,
    pub lra: f64,
    pub true_peak_dbtp: f64,
    /// Nyquist when no encoder low-pass was found.
    pub cutoff_hz: u32,
}

fn round_to(x: f64, step: f64) -> f64 {
    (x / step).round() * step
}

/// Length of the ID3v2 tag at the start of the file, header and footer included.
fn id3v2_len(path: &Path) -> std::io::Result<u64> {
    let mut h = [0u8; 10];
    if File::open(path)?.read_exact(&mut h).is_err() || &h[..3] != b"ID3" {
        return Ok(0);
    }
    let size = h[6..10]
        .iter()
        .fold(0u64, |n, b| (n << 7) | (*b & 0x7f) as u64); // syncsafe
    let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
    Ok(10 + size + footer)
}

pub fn analyze(path: &Path) -> anyhow::Result<Analysis> {
    let mss = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut format = symphonia::default::get_probe().probe(
        &Hint::new(),
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow::anyhow!("no audio track"))?;
    let (track_id, expected) = (track.id, track.num_frames);
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow::anyhow!("no audio"))?;
    let sample_rate = params.sample_rate.unwrap();
    let raw_packet_stream = params.codec == CODEC_ID_MP3;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())?;
    let codec = decoder.codec_info().short_name.to_owned();

    let mut meter: Option<EbuR128> = None;
    let mut spectrum = SpectrumAccumulator::new();
    let mut channels = 0u32;
    let (mut frames, mut bad, mut packet_bytes) = (0u64, 0u32, 0u64);
    let mut buf: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet()? {
        if packet.track_id != track_id {
            continue;
        }
        packet_bytes += packet.data.len() as u64;
        match decoder.decode(&packet) {
            Ok(audio) => {
                buf.resize(audio.samples_interleaved(), 0.0);
                audio.copy_to_slice_interleaved(&mut buf);
                frames += audio.frames() as u64;
                if meter.is_none() {
                    channels = audio.spec().channels().count() as u32;
                    meter = Some(EbuR128::new(
                        channels,
                        audio.spec().rate(),
                        Mode::I | Mode::LRA | Mode::TRUE_PEAK,
                    )?);
                }
                if let Some(m) = meter.as_mut() {
                    m.add_frames_f32(&buf)?;
                }
                spectrum.push(&buf, audio.spec().channels().count());
            }
            Err(Error::DecodeError(_)) => bad += 1,
            Err(e) => return Err(e.into()),
        }
    }
    let (integrated_lufs, lra, true_peak_dbtp) = match &meter {
        Some(m) => {
            let peak =
                (0..channels).try_fold(0.0f64, |max, ch| m.true_peak(ch).map(|p| max.max(p)))?;
            let finite = |db: f64| if db.is_finite() { db } else { SILENCE_DB };
            (
                finite(m.loudness_global()?),
                m.loudness_range()?,
                finite(20.0 * peak.log10()),
            )
        }
        None => (SILENCE_DB, 0.0, SILENCE_DB), // nothing decoded
    };
    Ok(Analysis {
        codec,
        sample_rate,
        channels,
        frames_decoded: frames,
        frames_expected: expected,
        bad_packets: bad,
        file_bytes: std::fs::metadata(path)?.len(),
        tag_bytes: id3v2_len(path)?,
        raw_packet_stream,
        packet_bytes,
        true_peak_dbtp,
        lra,
        integrated_lufs,
        cutoff_hz: spectrum.cutoff_hz(sample_rate),
    })
}

pub struct SpectrumAccumulator {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    pending: Vec<f32>,
    power_sum: Vec<f64>,
    windows: u64,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
}

impl SpectrumAccumulator {
    pub fn new() -> Self {
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (FFT_SIZE - 1) as f32).cos())
            .collect();
        SpectrumAccumulator {
            fft: RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE),
            window,
            pending: Vec::new(),
            power_sum: vec![0.0; BINS],
            windows: 0,
            input: vec![0.0; FFT_SIZE],
            output: vec![Complex::new(0.0, 0.0); BINS],
        }
    }
    pub fn push(&mut self, interleaved: &[f32], channels: usize) {
        self.pending.extend(
            interleaved
                .chunks(channels)
                .map(|f| f.iter().sum::<f32>() / f.len() as f32),
        );
        while self.pending.len() >= FFT_SIZE {
            self.process_window();
            self.pending.drain(..HOP);
        }
    }

    /// Mean power per bin over all windows, in dB. Empty if nothing was pushed.
    fn average_db(&self) -> Vec<f64> {
        if self.windows == 0 {
            return Vec::new();
        }
        self.power_sum
            .iter()
            .map(|p| 10.0 * (p / self.windows as f64 + 1e-20).log10())
            .collect()
    }

    /// Frequency of the steepest cliff in the average spectrum above 8 kHz: the low-pass a lossy
    /// encoder leaves behind. Returns Nyquist when there is no cliff (content reaches the top of
    /// the spectrum) or when there was too little audio to tell.
    pub fn cutoff_hz(&self, sample_rate: u32) -> f32 {
        let nyquist = sample_rate as f32 / 2.0;
        let db = smooth(&self.average_db(), SMOOTH_HALF_WIDTH);
        let bin_hz = sample_rate as f64 / FFT_SIZE as f64;
        let first = (MIN_CUTOFF_HZ / bin_hz) as usize;
        if db.len() <= first + CLIFF_SPAN {
            return nyquist;
        }
        // Level lost between bin k and bin k + CLIFF_SPAN; the steepest one is the cliff.
        let (k, drop) = (first..db.len() - CLIFF_SPAN)
            .map(|k| (k, db[k] - db[k + CLIFF_SPAN]))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
            .unwrap();
        if drop < MIN_DROP_DB {
            return nyquist;
        }
        ((k + CLIFF_SPAN / 2) as f64 * bin_hz) as f32
    }

    fn process_window(&mut self) {
        for (i, x) in self.pending[..FFT_SIZE].iter().enumerate() {
            self.input[i] = x * self.window[i];
        }
        self.fft.process(&mut self.input, &mut self.output).unwrap();
        for (idx, out) in self.output.iter().enumerate() {
            self.power_sum[idx] += out.norm_sqr() as f64;
        }
        self.windows += 1;
    }
}

/// Moving average over `[k - half_width, k + half_width]`, clamped at both ends and divided by
/// the number of items actually averaged, so the edges are not pulled toward zero.
fn smooth(db: &[f64], half_width: usize) -> Vec<f64> {
    (0..db.len())
        .map(|k| {
            let window = &db[k.saturating_sub(half_width)..(k + half_width + 1).min(db.len())];
            window.iter().sum::<f64>() / window.len() as f64
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    /// Minimal 16-bit PCM WAV with a 1 kHz sine, so the exact frame count is known.
    fn write_sine_wav(path: &Path, rate: u32, channels: u16, frames: u32) {
        write_sine_wav_db(path, rate, channels, frames, -8.7);
    }

    /// Same, with the sine's peak level in dBFS.
    fn write_sine_wav_db(path: &Path, rate: u32, channels: u16, frames: u32, dbfs: f32) {
        let amp = 10f32.powf(dbfs / 20.0) * 32_767.0;
        let data_len = frames * channels as u32 * 2;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + data_len).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes()); // PCM
        b.extend(channels.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * channels as u32 * 2).to_le_bytes());
        b.extend((channels * 2).to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data_len.to_le_bytes());
        for n in 0..frames {
            let phase = n as f32 * 1000.0 * std::f32::consts::TAU / rate as f32;
            let s = (phase.sin() * amp) as i16;
            for _ in 0..channels {
                b.extend(s.to_le_bytes());
            }
        }
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn wav_decodes_every_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sine.wav");
        write_sine_wav(&path, 44_100, 2, 44_100);

        let a = analyze(&path).unwrap();

        assert_eq!(a.sample_rate, 44_100);
        assert_eq!(a.frames_decoded, 44_100);
        assert_eq!(a.frames_expected, Some(44_100));
        assert_eq!(a.bad_packets, 0);
    }

    #[test]
    fn report_of_a_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sine.wav");
        write_sine_wav(&path, 44_100, 2, 88_200);

        let r = analyze(&path).unwrap().report();

        assert_eq!(r.codec, "pcm_s16le");
        assert_eq!((r.sample_rate, r.channels), (44_100, 2));
        assert_eq!(r.duration_s, 2.0);
        assert_eq!(r.bitrate_kbps, 1411); // 44 100 × 16 bits × 2
        assert_eq!(r.missing_s, 0.0);
    }

    fn sine_analysis(dbfs: f32, secs: u32) -> Analysis {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.wav");
        write_sine_wav_db(&path, 48_000, 2, 48_000 * secs, dbfs);
        analyze(&path).unwrap()
    }

    #[test]
    fn minus_23_dbfs_stereo_sine_is_minus_23_lufs() {
        let a = sine_analysis(-23.0, 10);
        assert!(
            (a.integrated_lufs + 23.0).abs() < 0.1,
            "{} LUFS",
            a.integrated_lufs
        );
    }

    #[test]
    fn true_peak_matches_sine_level() {
        let a = sine_analysis(-6.0, 5);
        assert!(
            (a.true_peak_dbtp + 6.0).abs() < 0.2,
            "{} dBTP",
            a.true_peak_dbtp
        );
    }

    #[test]
    fn steady_sine_has_no_loudness_range() {
        let a = sine_analysis(-20.0, 10);
        assert!(a.lra < 0.5, "{} LU", a.lra);
    }

    #[test]
    fn silence_reports_the_sentinel() {
        let a = sine_analysis(-200.0, 5);
        assert_eq!(a.integrated_lufs, SILENCE_DB);
        assert_eq!(a.true_peak_dbtp, SILENCE_DB);
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    /// Copy `name` to a tempdir with `bytes[range]` replaced by deterministic noise.
    fn corrupted_copy(
        name: &str,
        range: std::ops::Range<usize>,
    ) -> (tempfile::TempDir, std::path::PathBuf) {
        let mut bytes = std::fs::read(fixture(name)).unwrap();
        let mut x = 0x2545_F491u32;
        for b in &mut bytes[range] {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *b = (x >> 24) as u8;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    /// Frames lost to a stretch of noise, give or take a few mp3 frames of resync.
    const MP3_FRAME: u64 = 1152;

    #[test]
    fn complete_mp3_with_xing_has_nothing_missing() {
        let a = analyze(&fixture("complete_xing.mp3")).unwrap();

        assert_eq!(a.bad_packets, 0);
        assert!(
            a.frames_expected.is_some(),
            "Xing header should announce the length"
        );
        assert!(
            a.missing_frames() <= MP3_FRAME,
            "missing {}",
            a.missing_frames()
        );
    }

    #[test]
    fn complete_vbr_mp3_without_header_has_nothing_missing() {
        // symphonia guesses 160 128 frames here from the file size; the truth is 176 400.
        let a = analyze(&fixture("complete_vbr_noheader.mp3")).unwrap();

        assert_eq!(a.bad_packets, 0);
        assert!(
            a.missing_frames() <= MP3_FRAME,
            "missing {}",
            a.missing_frames()
        );
    }

    #[test]
    fn corruption_is_counted_when_container_announces_length() {
        let (_dir, path) = corrupted_copy("complete_xing.mp3", 30_000..38_000);

        let a = analyze(&path).unwrap();

        // 8 000 bytes of 128 kbps ≈ 0.5 s ≈ 22 000 frames at 44.1 kHz.
        assert!(
            a.missing_frames() > 15_000,
            "missing {}",
            a.missing_frames()
        );
    }

    #[test]
    fn corruption_is_counted_when_the_announced_length_is_only_a_guess() {
        let (_dir, path) = corrupted_copy("complete_vbr_noheader.mp3", 20_000..28_000);

        let a = analyze(&path).unwrap();

        assert!(
            a.missing_frames() > 15_000,
            "missing {}",
            a.missing_frames()
        );
    }

    #[test]
    fn bad_packets_are_counted() {
        let (_dir, path) = corrupted_copy("complete_noxing.mp3", 20_000..50_000);

        let a = analyze(&path).unwrap();

        assert!(a.bad_packets > 0);
    }

    #[test]
    fn truncated_mp3_is_detected() {
        let bytes = std::fs::read(fixture("complete_xing.mp3")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cut.mp3");
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();

        let a = analyze(&path).unwrap();

        // Half of ~4 s at 44.1 kHz is gone.
        assert!(
            a.missing_frames() > 44_100,
            "missing {}",
            a.missing_frames()
        );
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(analyze(Path::new("/nonexistent/nope.mp3")).is_err());
    }
    fn build_sine(freq: f32, n: u32, rate: u32) -> Vec<f32> {
        (0..n)
            .map(|i| (TAU * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    /// Push in packet-sized chunks, like the decoder does.
    fn accumulate(samples: &[f32]) -> SpectrumAccumulator {
        let mut acc = SpectrumAccumulator::new();
        for chunk in samples.chunks(1152) {
            acc.push(chunk, 1);
        }
        acc
    }

    #[test]
    fn spectrum_accumulator_count_window() {
        // 10 s at 44.1 kHz: (441 000 - 4096) / 2048 + 1 = 214 windows.
        let acc = accumulate(&build_sine(1000.0, 441_000, 44_100));
        assert_eq!(acc.windows, 214);
    }

    #[test]
    fn spectrum_accumulator_peak_bin() {
        // 1000 Hz / (44 100 / 4096 = 10.77 Hz per bin) = bin 92.9.
        let acc = accumulate(&build_sine(1000.0, 441_000, 44_100));
        let (peak_bin, _) = acc
            .power_sum
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        assert!((92..=93).contains(&peak_bin), "peak at bin {peak_bin}");
    }

    /// Uniform white noise, then a Blackman-windowed sinc low-pass: a steep, encoder-like cliff.
    fn lowpassed_noise(cutoff_hz: f32, rate: u32, n: usize) -> Vec<f32> {
        let mut x = 0x2545_F491u32;
        let noise: Vec<f32> = (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 8) as f32 / (1u32 << 23) as f32 - 1.0
            })
            .collect();
        const TAPS: usize = 1023;
        let (m, fc) = ((TAPS - 1) as f32 / 2.0, cutoff_hz / rate as f32);
        let h: Vec<f32> = (0..TAPS)
            .map(|i| {
                let t = i as f32 - m;
                let sinc = if t == 0.0 {
                    2.0 * fc
                } else {
                    (TAU * fc * t).sin() / (std::f32::consts::PI * t)
                };
                let w = 0.42 - 0.5 * (TAU * i as f32 / (TAPS - 1) as f32).cos()
                    + 0.08 * (2.0 * TAU * i as f32 / (TAPS - 1) as f32).cos();
                sinc * w
            })
            .collect();
        (TAPS..n)
            .map(|i| h.iter().enumerate().map(|(k, c)| c * noise[i - k]).sum())
            .collect()
    }

    #[test]
    fn smooth_keeps_a_constant_and_spreads_a_spike() {
        assert!(smooth(&[3.0; 10], 2).iter().all(|&v| v == 3.0));
        let s = smooth(&[0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0], 2);
        assert_eq!(s[3], 2.0);
        assert_eq!(s[0], 0.0);
    }

    #[test]
    fn average_db_of_silence_is_finite() {
        let acc = accumulate(&vec![0.0; 44_100]);
        let db = acc.average_db();
        assert_eq!(db.len(), BINS);
        assert!(db.iter().all(|&d| (d + 200.0).abs() < 1e-6));
    }

    #[test]
    fn cutoff_of_a_16k_lowpass_is_found() {
        let acc = accumulate(&lowpassed_noise(16_000.0, 44_100, 88_200));
        let c = acc.cutoff_hz(44_100);
        assert!((15_500.0..16_500.0).contains(&c), "cutoff {c}");
    }

    #[test]
    fn cutoff_of_a_19k_lowpass_is_found() {
        let acc = accumulate(&lowpassed_noise(19_000.0, 44_100, 88_200));
        let c = acc.cutoff_hz(44_100);
        assert!((18_500.0..19_500.0).contains(&c), "cutoff {c}");
    }

    #[test]
    fn full_band_noise_has_no_cutoff() {
        let acc = accumulate(&lowpassed_noise(22_000.0, 44_100, 88_200));
        assert!(acc.cutoff_hz(44_100) > 21_000.0);
    }

    #[test]
    fn silence_and_short_audio_report_nyquist() {
        assert_eq!(accumulate(&vec![0.0; 44_100]).cutoff_hz(44_100), 22_050.0);
        assert_eq!(accumulate(&[0.1; 100]).cutoff_hz(44_100), 22_050.0);
    }

    #[test]
    fn mp3_fixture_shows_the_encoder_lowpass() {
        let a = analyze(&fixture("complete_xing.mp3")).unwrap();
        eprintln!("mp3 cutoff {}", a.cutoff_hz);
        assert!(
            (15_000.0..19_000.0).contains(&a.cutoff_hz),
            "cutoff {}",
            a.cutoff_hz
        );
    }
}
