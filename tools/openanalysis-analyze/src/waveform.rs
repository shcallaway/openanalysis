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

/// Points per second of the stored detail waveform (spec 1.1, section 10a).
pub const DETAIL_RATE: u32 = 150;
/// Bytes per point: `all`, `low`, `mid`, `high`.
pub const DETAIL_BANDS: usize = 4;

/// Number of points for `len` sample frames at `sample_rate`: `ceil(duration x 150)`.
pub fn detail_points(len: usize, sample_rate: u32) -> usize {
    let n = len as u64 * u64::from(DETAIL_RATE);
    n.div_ceil(u64::from(sample_rate.max(1))) as usize
}

fn byte(peak: f32) -> u8 {
    (peak.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The stored detail waveform of mono `samples`, on the decoder's clock: `points x 4` bytes,
/// interleaved point by point (`all`, `low`, `mid`, `high`), each the PEAK absolute amplitude of
/// that band inside the point on a linear 0..=255 scale. Band edges are about 200 Hz and 2 kHz
/// (one-pole filters). Sample frame `n` belongs to point `floor(n x 150 / sample_rate)`; a point
/// with no samples is 0.
pub fn compute_detail(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let sr = f64::from(sample_rate.max(1));
    let a_low = 1.0 - (-2.0 * std::f64::consts::PI * 200.0 / sr).exp() as f32;
    let a_mid = 1.0 - (-2.0 * std::f64::consts::PI * 2000.0 / sr).exp() as f32;
    let points = detail_points(samples.len(), sample_rate);
    let mut peaks = vec![[0f32; DETAIL_BANDS]; points];
    let (mut lp1, mut lp2) = (0f32, 0f32);
    let rate = u64::from(sample_rate.max(1));
    for (n, &s) in samples.iter().enumerate() {
        lp1 += a_low * (s - lp1);
        lp2 += a_mid * (s - lp2);
        let p = (n as u64 * u64::from(DETAIL_RATE) / rate) as usize;
        let Some(pk) = peaks.get_mut(p) else { break };
        let bands = [s.abs(), lp1.abs(), (lp2 - lp1).abs(), (s - lp2).abs()];
        for (m, b) in pk.iter_mut().zip(bands) {
            *m = m.max(b);
        }
    }
    peaks.iter().flatten().map(|&v| byte(v)).collect()
}

/// How many points `shift_secs` of the decoder's clock covers.
pub fn shift_points(shift_secs: f64) -> usize {
    (shift_secs.max(0.0) * f64::from(DETAIL_RATE)).round() as usize
}

/// The part of a detail waveform that belongs on the spec's `gapless-v1` timeline: point 0 of
/// the result starts `shift_secs` into the decoded audio (the decoder's clock runs that far
/// ahead), and the length is `ceil(duration_secs x 150)`, cut or padded with zeros.
pub fn on_spec_timeline(detail: &[u8], shift_secs: f64, duration_secs: f64) -> Vec<u8> {
    let skip = shift_points(shift_secs);
    let points = (duration_secs.max(0.0) * f64::from(DETAIL_RATE) - 1e-9).ceil() as usize;
    let mut out: Vec<u8> = detail
        .get((skip * DETAIL_BANDS).min(detail.len())..)
        .unwrap_or_default()
        .to_vec();
    out.resize(points * DETAIL_BANDS, 0);
    out
}
