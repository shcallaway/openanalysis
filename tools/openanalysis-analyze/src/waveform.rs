//! The spec 1.0 preview waveform (`analysis.waveform`): 1024 bins of low/mid/high peaks.

/// Bins in the preview waveform.
pub const BINS: usize = 1024;

/// Peak absolute amplitude per bin in three bands (one-pole splits near 200 Hz and
/// 2 kHz), as linear bytes, interleaved bin by bin: `BINS * 3` bytes.
pub fn preview(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let sr = f64::from(sample_rate);
    let a_low = 1.0 - (-2.0 * std::f64::consts::PI * 200.0 / sr).exp() as f32;
    let a_mid = 1.0 - (-2.0 * std::f64::consts::PI * 2000.0 / sr).exp() as f32;
    let (mut lp1, mut lp2) = (0.0f32, 0.0f32);
    let mut peaks = vec![[0.0f32; 3]; BINS];
    let len = samples.len().max(1);
    for (i, &s) in samples.iter().enumerate() {
        lp1 += a_low * (s - lp1);
        lp2 += a_mid * (s - lp2);
        let bands = [lp1, lp2 - lp1, s - lp2];
        let bin = (i * BINS / len).min(BINS - 1);
        for (peak, band) in peaks[bin].iter_mut().zip(bands) {
            *peak = peak.max(band.abs());
        }
    }
    peaks
        .iter()
        .flatten()
        .map(|p| (p.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect()
}
