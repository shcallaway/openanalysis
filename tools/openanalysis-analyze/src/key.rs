//! Key detection: Krumhansl-Schmuckler profile correlation over chroma evidence from a
//! pitch tracker (YIN) and from simultaneous stable spectral peaks (chords).

use crate::error::Result;
use crate::yin::{Yin, FRAME};
use serde::Serialize;

// Krumhansl-Schmuckler key profiles (normalized perceived prevalence of each
// scale degree). Used by correlating against an observed chromagram.
const MAJOR_PROFILE: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR_PROFILE: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];
const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Pitch-period confidence alone is not tonal evidence: a kick's downward
/// frequency sweep can be periodic yet says nothing about major/minor key.
/// Require a short stable note before contributing to the key profile.
#[derive(Default)]
pub(crate) struct PitchEvidence {
    pub(crate) chroma: [f64; 12],
    stable_midi: Option<f64>,
    stable_seconds: f64,
}

impl PitchEvidence {
    pub(crate) fn push(&mut self, hz: f32, confidence: f32, seconds: f64) {
        if !hz.is_finite()
            || !confidence.is_finite()
            || confidence <= 0.4
            || !(20.0..8000.0).contains(&hz)
        {
            self.stable_midi = None;
            self.stable_seconds = 0.0;
            return;
        }
        let midi = 69.0 + 12.0 * (f64::from(hz) / 440.0).log2();
        if self
            .stable_midi
            .is_some_and(|note| (midi - note).abs() <= 0.35)
        {
            self.stable_seconds += seconds;
        } else {
            self.stable_midi = Some(midi);
            self.stable_seconds = 0.0;
        }
        // Compare against the run's initial pitch, not merely the preceding
        // frame; otherwise a smooth glissando could look indefinitely stable.
        if self.stable_seconds >= 0.075 {
            self.chroma[(midi.round() as i32).rem_euclid(12) as usize] +=
                f64::from(confidence) * seconds;
        }
    }
}

/// A periodic mixture can give YIN a stable subharmonic that is not a note
/// actually present in the audio. Require energy at the proposed fundamental
/// before counting that pitch as tonal evidence. The Hann window limits
/// leakage from other notes; the ratio is level-independent, not a volume gate.
pub(crate) fn fundamental_present(samples: &[f32], hz: f32, sample_rate: u32) -> bool {
    if samples.len() < 2 || !hz.is_finite() || !(20.0..8000.0).contains(&hz) || sample_rate == 0 {
        return false;
    }
    let mut real = 0.0;
    let mut imaginary = 0.0;
    let mut energy = 0.0;
    let mut weight = 0.0;
    for (i, &sample) in samples.iter().enumerate() {
        let window =
            0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (samples.len() - 1) as f64).cos();
        let angle = std::f64::consts::TAU * f64::from(hz) * i as f64 / f64::from(sample_rate);
        let value = f64::from(sample);
        real += window * value * angle.cos();
        imaginary += window * value * angle.sin();
        energy += window * value * value;
        weight += window;
    }
    energy > f64::EPSILON && 2.0 * (real * real + imaginary * imaginary) >= 0.05 * energy * weight
}

fn pearson(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let mean_a: f64 = a.iter().sum::<f64>() / 12.0;
    let mean_b: f64 = b.iter().sum::<f64>() / 12.0;
    let mut num = 0.0;
    let mut da = 0.0;
    let mut db = 0.0;
    for i in 0..12 {
        let ai = a[i] - mean_a;
        let bi = b[i] - mean_b;
        num += ai * bi;
        da += ai * ai;
        db += bi * bi;
    }
    if da == 0.0 || db == 0.0 {
        return 0.0;
    }
    num / (da.sqrt() * db.sqrt())
}

pub(crate) fn pick_key(chroma: &[f64; 12]) -> (Option<String>, Option<f64>, Option<f64>) {
    let total: f64 = chroma.iter().sum();
    if total == 0.0 {
        return (None, None, None);
    }
    let mut best_score = f64::MIN;
    let mut second_score = f64::MIN;
    let mut best: Option<(usize, bool)> = None;
    for tonic in 0..12 {
        let mut rotated_major = [0.0_f64; 12];
        let mut rotated_minor = [0.0_f64; 12];
        for i in 0..12 {
            rotated_major[i] = MAJOR_PROFILE[(i + 12 - tonic) % 12];
            rotated_minor[i] = MINOR_PROFILE[(i + 12 - tonic) % 12];
        }
        let s_major = pearson(chroma, &rotated_major);
        let s_minor = pearson(chroma, &rotated_minor);
        if s_major > best_score {
            second_score = best_score;
            best_score = s_major;
            best = Some((tonic, false));
        } else if s_major > second_score {
            second_score = s_major;
        }
        if s_minor > best_score {
            second_score = best_score;
            best_score = s_minor;
            best = Some((tonic, true));
        } else if s_minor > second_score {
            second_score = s_minor;
        }
    }
    let key = best.map(|(tonic, is_minor)| {
        format!("{}{}", NOTE_NAMES[tonic], if is_minor { "m" } else { "" })
    });
    (
        key,
        Some(best_score),
        Some((best_score - second_score).max(0.0)),
    )
}

/// The 24 canonical spellings of spec section 7, indexed by pitch class.
const MAJOR_CANON: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
const MINOR_CANON: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B",
];

/// The detected key and its evidence.
#[derive(Debug, Clone, Serialize)]
pub struct KeyEstimate {
    /// Canonical name (`"A:minor"`), or `"N"` when the audio has no tonal evidence.
    pub name: String,
    /// Raw profile correlation and lead over the runner-up, not probabilities.
    pub score: Option<f64>,
    pub margin: Option<f64>,
}

fn canonical(name: &str) -> String {
    let (tonic, minor) = match name.strip_suffix('m') {
        Some(t) => (t, true),
        None => (name, false),
    };
    let pc = NOTE_NAMES.iter().position(|n| *n == tonic).unwrap_or(0);
    if minor {
        format!("{}:minor", MINOR_CANON[pc])
    } else {
        format!("{}:major", MAJOR_CANON[pc])
    }
}

/// Seconds of audio the key evidence is gathered from: it converges early.
const MAX_SECONDS: f64 = 45.0;
const HOP_SIZE: usize = 1024;

/// Key of mono `samples`. `None` when the signal is silent.
pub fn detect_key(samples: &[f32], sample_rate: u32) -> Result<Option<KeyEstimate>> {
    if samples.iter().all(|s| s.abs() <= f32::EPSILON) {
        return Ok(None);
    }
    let limit = ((f64::from(sample_rate) * MAX_SECONDS) as usize).min(samples.len());
    let head = &samples[..limit];
    let mut yin = Yin::new(sample_rate);
    let mut pitch_evidence = PitchEvidence::default();
    let mut chord_evidence = spectral::ChordEvidence::new(sample_rate)?;
    let seconds = HOP_SIZE as f64 / f64::from(sample_rate);
    let mut start = 0;
    while start + HOP_SIZE <= head.len() {
        let hop = &head[start..start + HOP_SIZE];
        chord_evidence.push(hop)?;
        // The pitch frame is the last two hops, as a tracker with a 2048 buffer sees them.
        if start + HOP_SIZE >= FRAME {
            let frame = &head[start + HOP_SIZE - FRAME..start + HOP_SIZE];
            match yin.process(frame) {
                Some((hz, confidence)) => pitch_evidence.push(
                    hz,
                    if fundamental_present(hop, hz, sample_rate) {
                        confidence
                    } else {
                        0.0
                    },
                    seconds,
                ),
                None => pitch_evidence.push(0.0, 0.0, 0.0),
            }
        }
        start += HOP_SIZE;
    }
    let (key, score, margin) = pick_key(chord_evidence.chroma().unwrap_or(&pitch_evidence.chroma));
    Ok(Some(match key {
        Some(name) => KeyEstimate {
            name: canonical(&name),
            score,
            margin,
        },
        None => KeyEstimate {
            name: "N".to_string(),
            score: None,
            margin: None,
        },
    }))
}

mod spectral {
    //! Conservative polyphonic evidence for key detection. A monophonic period
    //! estimator cannot represent a sustained chord: it may select only its third
    //! or a common subharmonic. Keep simultaneous, stable spectral peaks instead.

    use crate::error::{Error, Result};
    use realfft::num_complex::Complex;
    use realfft::{RealFftPlanner, RealToComplex};
    use std::sync::Arc;

    pub(crate) struct ChordEvidence {
        fft: Arc<dyn RealToComplex<f32>>,
        samples: Vec<f32>,
        window: Vec<f32>,
        input: Vec<f32>,
        spectrum: Vec<Complex<f32>>,
        magnitudes: Vec<f32>,
        filled: usize,
        rate: u32,
        stable: [Option<(f64, f64)>; 128],
        chroma: [f64; 12],
        seconds: f64,
        chord_seconds: f64,
    }

    impl ChordEvidence {
        pub(crate) fn new(rate: u32) -> Result<Self> {
            // At least 125 ms at every input rate, with a radix-2 FFT. Resolve
            // adjacent bass notes without changing the existing tempo hop size.
            let size = ((rate as usize / 8).max(2048)).next_power_of_two();
            let fft = RealFftPlanner::<f32>::new().plan_fft_forward(size);
            Ok(Self {
                fft: fft.clone(),
                samples: vec![0.0; size],
                window: (0..size)
                    .map(|i| {
                        (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (size - 1) as f64).cos())
                            as f32
                    })
                    .collect(),
                input: vec![0.0; size],
                spectrum: fft.make_output_vec(),
                magnitudes: vec![0.0; size / 2 + 1],
                filled: 0,
                rate,
                stable: [None; 128],
                chroma: [0.0; 12],
                seconds: 0.0,
                chord_seconds: 0.0,
            })
        }

        pub(crate) fn push(&mut self, hop: &[f32]) -> Result<()> {
            let size = self.samples.len();
            assert!(hop.len() <= size);
            self.samples.copy_within(hop.len().., 0);
            self.samples[size - hop.len()..].copy_from_slice(hop);
            self.filled = (self.filled + hop.len()).min(size);
            let seconds = hop.len() as f64 / f64::from(self.rate);
            self.seconds += seconds;
            if self.filled < size {
                return Ok(());
            }
            for ((input, sample), window) in
                self.input.iter_mut().zip(&self.samples).zip(&self.window)
            {
                *input = sample * window;
            }
            self.fft
                .process(&mut self.input, &mut self.spectrum)
                .map_err(|e| Error::Invalid(format!("chroma FFT: {e}")))?;
            for (m, c) in self.magnitudes.iter_mut().zip(&self.spectrum) {
                *m = c.norm();
            }
            let magnitudes = &self.magnitudes;
            let max = magnitudes.iter().copied().fold(0.0f32, f32::max);
            let mut peaks = Vec::new();
            for i in 1..magnitudes.len() - 1 {
                let magnitude = magnitudes[i];
                if max <= f32::EPSILON
                    || magnitude < max * 0.1
                    || magnitude <= magnitudes[i - 1]
                    || magnitude <= magnitudes[i + 1]
                {
                    continue;
                }
                // Log-magnitude interpolation reduces pitch-bin bias without
                // snapping the estimated frequency to the expected musical key.
                let a = f64::from(magnitudes[i - 1].max(f32::MIN_POSITIVE)).ln();
                let b = f64::from(magnitude).ln();
                let c = f64::from(magnitudes[i + 1].max(f32::MIN_POSITIVE)).ln();
                let offset = (0.5 * (a - c) / (a - 2.0 * b + c)).clamp(-0.5, 0.5);
                let hz = (i as f64 + offset) * f64::from(self.rate) / size as f64;
                if (65.0..=4000.0).contains(&hz) {
                    peaks.push((hz, f64::from(magnitude)));
                }
            }
            let mut notes = [None; 128];
            for (index, &(hz, magnitude)) in peaks.iter().enumerate() {
                // A single rich note must not masquerade as a chord. Remove its
                // integer overtones before testing independent pitch-class support.
                if peaks[..index].iter().any(|&(lower, _)| {
                    let ratio = hz / lower;
                    (2.0..=8.0).contains(&ratio.round())
                        && (ratio / ratio.round() - 1.0).abs() < 0.015
                }) {
                    continue;
                }
                let midi = 69.0 + 12.0 * (hz / 440.0).log2();
                if (midi - midi.round()).abs() <= 0.35 {
                    let note = midi.round() as usize;
                    if note < notes.len() {
                        notes[note] = Some((midi, magnitude));
                    }
                }
            }
            let mut chroma = [0.0f64; 12];
            for (note, (now, stable)) in notes.iter().zip(&mut self.stable).enumerate() {
                match now {
                    Some((midi, magnitude)) => {
                        let (origin, elapsed) = match *stable {
                            Some((origin, elapsed)) if (*midi - origin).abs() <= 0.35 => {
                                (origin, elapsed + seconds)
                            }
                            _ => (*midi, 0.0),
                        };
                        *stable = Some((origin, elapsed));
                        if elapsed >= 0.075 {
                            chroma[note % 12] += magnitude;
                        }
                    }
                    None => *stable = None,
                }
            }
            // Three simultaneous independent pitch classes distinguish chords from
            // overlapping arpeggio notes and ordinary monophonic percussion tails.
            if chroma.iter().filter(|&&energy| energy > 0.0).count() >= 3 {
                let total: f64 = chroma.iter().sum();
                for (sum, energy) in self.chroma.iter_mut().zip(chroma) {
                    *sum += energy / total * seconds;
                }
                self.chord_seconds += seconds;
            }
            Ok(())
        }

        pub(crate) fn chroma(&self) -> Option<&[f64; 12]> {
            // Do not replace the established monophonic path for one isolated
            // accidental chord or a brief percussive burst.
            (self.chord_seconds >= 1.0 && self.chord_seconds >= self.seconds * 0.25)
                .then_some(&self.chroma)
        }
    }
}
