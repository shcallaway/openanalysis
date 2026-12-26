//! Analysing one audio file: one decode feeds every detector.

use crate::boundary::{container_of, decoder_offset};
use crate::decode::{AudioStream, TrackSelect};
use crate::dsp::AnalysisConfig;
use crate::error::{Error, Result};
use crate::grid::{detect_grid, estimate_tempo, estimate_tempo_hint};
use crate::key::{detect_key, KeyEstimate};
use crate::tags::{read_tags, FileTags};
use crate::waveform;
use std::ops::ControlFlow;
use std::path::Path;

/// What the analyzer measured in one file, on the spec's `gapless-v1` timeline.
#[derive(Debug, Clone)]
pub struct FileAnalysis {
    /// Spec `audio.container`.
    pub container: &'static str,
    pub sample_rate: u32,
    pub channels: u32,
    /// Seconds on the `gapless-v1` timeline: the decoded length after the start trimming.
    pub duration: f64,
    /// A constant-tempo grid, when one could be solved.
    pub grid: Option<GridResult>,
    /// The tempo when there is no grid but an estimate exists.
    pub tempo: Option<f64>,
    pub key: Option<KeyEstimate>,
    /// Whether key detection ran (`AnalyzeOptions::skip_key` false). `key: None` with this set
    /// means the track has no tonal content.
    pub key_measured: bool,
    /// `waveform::BINS * 3` bytes.
    pub waveform: Vec<u8>,
    /// The stored detail waveform (spec 1.1, section 10a), `ceil(duration x 150) x 4` bytes on the
    /// `gapless-v1` timeline; see [`waveform::compute_detail`].
    pub detail: Vec<u8>,
    pub chromaprint: Option<Fingerprint>,
    /// What the file's own tags say (read only), when they say anything the spec has a field for.
    pub tags: Option<FileTags>,
}

/// A single-marker grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridResult {
    /// First downbeat at or after 0, seconds.
    pub first_downbeat: f64,
    pub bpm: f64,
    pub beats_per_bar: u32,
    /// Harmonic-sum evidence of the tempo (not written to the document).
    pub score: f64,
}

/// A Chromaprint fingerprint as `fpcalc` prints it.
#[derive(Debug, Clone)]
pub struct Fingerprint {
    pub version: u32,
    pub fingerprint: String,
    pub duration: u32,
}

/// Options of the library API.
#[derive(Debug, Clone, Default)]
pub struct AnalyzeOptions {
    /// A tempo the caller already trusts (Hypnosis passes the user's corrected BPM). The
    /// command line never sets it: its output depends on the audio alone.
    pub bpm_hint: Option<f64>,
    pub config: AnalysisConfig,
    /// Leave key detection out. The command line sets this unless `--key` is given: key
    /// detection is experimental and agrees with Rekordbox on only a minority of tracks.
    pub skip_key: bool,
}

/// Seconds of audio Chromaprint reads, as `fpcalc` does by default.
const FINGERPRINT_SECONDS: usize = 120;

/// Decode `path` once and run every detector over it.
pub fn analyze_file(path: &Path, options: &AnalyzeOptions) -> Result<FileAnalysis> {
    let container = container_of(path)?;
    let offset = decoder_offset(path)?;
    let mut stream = AudioStream::open(path, TrackSelect::Default)?;
    let info = stream.info();
    let sample_rate = info
        .sample_rate
        .ok_or_else(|| Error::Decode("no sample rate".into()))?;
    let channels = info.channels.unwrap_or(1).max(1);

    let config = rusty_chromaprint::Configuration::preset_test2();
    let mut printer = rusty_chromaprint::Fingerprinter::new(&config);
    let printer_ok = printer.start(sample_rate, channels as u32).is_ok();
    let fingerprint_limit = FINGERPRINT_SECONDS * sample_rate as usize * channels;
    let mut fingerprint_fed = 0usize;
    let mut i16_buf: Vec<i16> = Vec::new();

    let mut mono: Vec<f32> = Vec::with_capacity(info.n_frames.unwrap_or(0).min(1 << 28) as usize);
    stream.decode_chunks::<f32>(|samples, chunk_channels, _rate| {
        for frame in samples.chunks(chunk_channels) {
            mono.push(frame.iter().sum::<f32>() / chunk_channels as f32);
        }
        if printer_ok && fingerprint_fed < fingerprint_limit && chunk_channels == channels {
            use symphonia::core::conv::IntoSample;
            let take = samples.len().min(fingerprint_limit - fingerprint_fed);
            i16_buf.clear();
            i16_buf.extend(samples[..take].iter().map(|&s| -> i16 { s.into_sample() }));
            printer.consume(&i16_buf);
            fingerprint_fed += take;
        }
        ControlFlow::Continue(())
    })?;
    if mono.is_empty() {
        return Err(Error::Decode("no audio decoded".into()));
    }

    let offset_secs =
        f64::from(offset.samples) / f64::from(offset.sample_rate.unwrap_or(sample_rate));
    let decoded_secs = mono.len() as f64 / f64::from(sample_rate);
    // The length the file signals wins (spec section 4); else what is decoded after the
    // start trimming, less any end padding symphonia leaves in.
    let rate = f64::from(sample_rate);
    let duration = round6(
        offset
            .length_secs
            .or(offset.length_samples.map(|n| n as f64 / rate))
            .unwrap_or(decoded_secs - offset_secs - f64::from(offset.end_trim) / rate)
            .max(0.0),
    );

    let chromaprint = if printer_ok && fingerprint_fed > 0 {
        printer.finish();
        let compressed =
            rusty_chromaprint::FingerprintCompressor::from(&config).compress(printer.fingerprint());
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        Some(Fingerprint {
            version: 2,
            fingerprint: URL_SAFE_NO_PAD.encode(compressed),
            duration: decoded_secs as u32,
        })
    } else {
        None
    };

    let silent = mono.iter().all(|s| s.abs() <= f32::EPSILON);
    let hint = if silent {
        None
    } else {
        options
            .bpm_hint
            .or_else(|| estimate_tempo_hint(&mono, sample_rate))
    };
    let solved = hint.and_then(|h| detect_grid(&mono, sample_rate, h, &options.config));
    let mut grid = None;
    if let Some(g) = solved {
        let period = 60.0 / g.bpm;
        let mut k = 0usize;
        while k < 4096 {
            if g.beat_in_bar(k) == 1 {
                let t = round6(g.anchor_secs + k as f64 * period - offset_secs);
                if t >= 0.0 {
                    if t <= duration {
                        grid = Some(GridResult {
                            first_downbeat: t,
                            bpm: round3(g.bpm),
                            beats_per_bar: g.beats_per_bar as u32,
                            score: g.score,
                        });
                    }
                    break;
                }
            }
            k += 1;
        }
    }
    let tempo = if grid.is_none() {
        hint.and_then(|h| estimate_tempo(&mono, sample_rate, h, &options.config))
            .map(round3)
            .filter(|b| (20.0..=999.0).contains(b))
    } else {
        None
    };
    let key = if options.skip_key {
        None
    } else {
        detect_key(&mono, sample_rate)?
    };
    let waveform = waveform::preview(&mono, sample_rate);
    let detail = waveform::on_spec_timeline(
        &waveform::compute_detail(&mono, sample_rate),
        offset_secs,
        duration,
    );
    Ok(FileAnalysis {
        container,
        sample_rate,
        channels: channels as u32,
        duration,
        grid,
        tempo,
        key,
        key_measured: !options.skip_key,
        waveform,
        detail,
        chromaprint,
        tags: read_tags(path),
    })
}

pub(crate) fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

pub(crate) fn round3(x: f64) -> f64 {
    (x * 1e3).round() / 1e3
}
