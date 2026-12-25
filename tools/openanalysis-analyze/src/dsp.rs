//! Shared envelopes and the tunable constants of grid solving.

use crate::grid;

/// Hop size for the onset-energy envelope (samples).
pub(crate) const HOP: usize = 512;

/// RMS energy envelope with hop [`HOP`].
pub(crate) fn energy_envelope(samples: &[f32]) -> Vec<f32> {
    samples
        .chunks(HOP)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect()
}

/// Low-band (~150 Hz one-pole low-pass) RMS envelope: kick-drum energy. Used for
/// downbeat detection: full-band energy crowns whichever beat is loudest, and in D&B that
/// is routinely the snare on beat 3; kicks live in the bass, snares mostly don't.
pub(crate) fn lowband_envelope(samples: &[f32], sample_rate: u32) -> Vec<f32> {
    let a = (-2.0 * std::f64::consts::PI * 150.0 / f64::from(sample_rate)).exp() as f32;
    let mut y = 0.0f32;
    let filtered: Vec<f32> = samples
        .iter()
        .map(|&x| {
            y = (1.0 - a) * x + a * y;
            y
        })
        .collect();
    energy_envelope(&filtered)
}

/// The tunable constants of grid solving, gathered so a tuning run can vary them without
/// recompiling. `Default` is the shipped behaviour; the command line never exposes it
/// (output depends on the audio alone).
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisConfig {
    /// Tempo unfold candidates as ratios of the tempo hint.
    pub unfold_ratios: Vec<f64>,
    /// Viability bar for unfold candidates, as a fraction of the best candidate's
    /// harmonic-sum score.
    pub unfold_viable: f64,
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            unfold_ratios: grid::UNFOLD_RATIOS.to_vec(),
            unfold_viable: grid::UNFOLD_VIABLE,
        }
    }
}
