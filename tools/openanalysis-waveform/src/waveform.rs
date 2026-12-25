//! Pioneer waveform variants (PWAV/PWV2/PWV3/PWV4/PWV5) computed from audio.

/// Pioneer waveform data computed from audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waveforms {
    /// 400 columns: height (0-31, low 5 bits) | whiteness (0-7) << 5.
    pub pwav: Vec<u8>,
    /// 100 columns: height 0-15 (low nibble, per golden evidence).
    pub pwv2: Vec<u8>,
    /// 150 columns/sec: same packing as PWAV.
    pub pwv3: Vec<u8>,
    /// 1200 columns x 6 bytes: whiteness x2 + 4 band energies.
    pub pwv4: Vec<u8>,
    /// 150 columns/sec x 2 bytes: RGB333 + height (see PWV5 packing).
    pub pwv5: Vec<u8>,
}

/// Per-column band analysis used for all waveform variants.
struct Column {
    peak: f32, // 0..1
    low: f32,  // 0..1 band energies
    mid: f32,
    high: f32,
}

/// Per-resolution accumulator state for [`multi_columns`]. Reproduces the
/// historical `columns()` semantics exactly (including the flush-on-boundary
/// behavior where the first sample of a new column lands in the previous
/// one), so fused output stays byte-identical to the old per-call version.
struct ColumnAccumulator {
    n: usize,
    out: Vec<Column>,
    acc: (f32, f32, f32, f32, usize), // peak, low, mid, high, count
    col_index: usize,
}

impl ColumnAccumulator {
    fn new(n: usize) -> Self {
        Self {
            n,
            out: Vec::with_capacity(n),
            acc: (0.0, 0.0, 0.0, 0.0, 0),
            col_index: 0,
        }
    }

    #[inline]
    fn push_sample(&mut self, i: usize, len: usize, abs_s: f32, low: f32, mid: f32, high: f32) {
        self.acc.0 = self.acc.0.max(abs_s);
        self.acc.1 += low * low;
        self.acc.2 += mid * mid;
        self.acc.3 += high * high;
        self.acc.4 += 1;
        let target_col = i * self.n / len;
        if target_col > self.col_index || i == len - 1 {
            let count = self.acc.4.max(1) as f32;
            self.out.push(Column {
                peak: self.acc.0,
                low: (self.acc.1 / count).sqrt(),
                mid: (self.acc.2 / count).sqrt(),
                high: (self.acc.3 / count).sqrt(),
            });
            self.acc = (0.0, 0.0, 0.0, 0.0, 0);
            self.col_index = target_col;
        }
    }

    fn finish(mut self) -> Vec<Column> {
        while self.out.len() < self.n {
            self.out.push(Column {
                peak: 0.0,
                low: 0.0,
                mid: 0.0,
                high: 0.0,
            });
        }
        self.out.truncate(self.n);
        self.out
    }
}

/// Split `samples` into columns at several resolutions in ONE pass, measuring
/// peak + 3-band energy with simple one-pole filters (cheap, good enough for
/// display waveforms). The filter state depends only on the sample stream —
/// never on the column count — so running every resolution off one filter
/// pass produces the same columns as separate passes, ~4x faster.
fn multi_columns(samples: &[f32], sample_rate: u32, resolutions: &[usize]) -> Vec<Vec<Column>> {
    let sr = f64::from(sample_rate);
    // one-pole coefficients for ~200 Hz and ~2 kHz corners
    let a_low = 1.0 - (-2.0 * std::f64::consts::PI * 200.0 / sr).exp() as f32;
    let a_mid = 1.0 - (-2.0 * std::f64::consts::PI * 2000.0 / sr).exp() as f32;
    let mut lp1 = 0.0f32; // low-pass ~200 Hz
    let mut lp2 = 0.0f32; // low-pass ~2 kHz

    let mut accs: Vec<ColumnAccumulator> = resolutions
        .iter()
        .map(|&n| ColumnAccumulator::new(n))
        .collect();
    let len = samples.len().max(1);
    for (i, &s) in samples.iter().enumerate() {
        lp1 += a_low * (s - lp1);
        lp2 += a_mid * (s - lp2);
        let low = lp1;
        let mid = lp2 - lp1;
        let high = s - lp2;
        let abs_s = s.abs();
        for acc in accs.iter_mut() {
            acc.push_sample(i, len, abs_s, low, mid, high);
        }
    }
    accs.into_iter().map(|a| a.finish()).collect()
}

fn scale(v: f32, max: u32) -> u32 {
    ((v.clamp(0.0, 1.0) * max as f32).round() as u32).min(max)
}

/// Whiteness heuristic: proportion of non-low energy, 0..=max.
fn whiteness(c: &Column, max: u32) -> u32 {
    let total = c.low + c.mid + c.high + 1e-9;
    scale((c.mid + c.high) / total, max)
}

/// Compute all Pioneer waveform variants. All four column resolutions come
/// from a single fused pass over the samples (see [`multi_columns`]).
pub fn compute_waveforms(samples: &[f32], sample_rate: u32) -> Waveforms {
    let duration = samples.len() as f64 / f64::from(sample_rate);
    let detail_cols = ((duration * 150.0).round() as usize).max(1);

    let mono_col = |c: &Column| -> u8 {
        let h = scale(c.peak, 31);
        let w = whiteness(c, 7);
        (h | (w << 5)) as u8
    };

    // multi_columns returns exactly one column set per requested
    // resolution, so the four pops (in reverse request order) cannot fail.
    let mut sets = multi_columns(samples, sample_rate, &[400, 100, detail_cols, 1200]);
    let cols1200 = sets.pop().unwrap();
    let detail = sets.pop().unwrap();
    let cols100 = sets.pop().unwrap();
    let cols400 = sets.pop().unwrap();

    let pwav: Vec<u8> = cols400.iter().map(mono_col).collect();
    let pwv2: Vec<u8> = cols100.iter().map(|c| scale(c.peak, 15) as u8).collect();
    let pwv3: Vec<u8> = detail.iter().map(mono_col).collect();

    let mut pwv4 = Vec::with_capacity(1200 * 6);
    for c in cols1200 {
        let w = scale((c.mid + c.high) / (c.low + c.mid + c.high + 1e-9), 127) as u8;
        pwv4.push(w);
        pwv4.push(w / 2);
        pwv4.push(scale(c.peak, 127) as u8); // bottom half energy
        pwv4.push(scale(c.low, 127) as u8);
        pwv4.push(scale(c.mid, 127) as u8);
        pwv4.push(scale(c.high, 127) as u8);
    }

    let mut pwv5 = Vec::with_capacity(detail.len() * 2);
    for c in &detail {
        let r = scale(c.low, 7);
        let g = scale(c.mid, 7);
        let b = scale(c.high, 7);
        let h = scale(c.peak, 31);
        let v: u16 = (r | (g << 3) | (b << 6) | (h << 9)) as u16;
        // rekordcrate round-trips these as raw LE bitfield bytes
        pwv5.extend_from_slice(&v.to_le_bytes());
    }

    Waveforms {
        pwav,
        pwv2,
        pwv3,
        pwv4,
        pwv5,
    }
}
