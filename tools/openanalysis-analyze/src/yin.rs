//! A small port of the YIN fundamental-frequency estimator (de Cheveigné and Kawahara,
//! 2002, "YIN, a fundamental frequency estimator for speech and music"): the difference
//! function, its cumulative mean normalisation, an absolute threshold and parabolic
//! interpolation. The difference function is computed through an FFT.

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// Window length the difference function sums over; also the longest lag.
const WINDOW: usize = 1024;
/// Absolute threshold on the normalised difference (the paper's recommended 0.1 to 0.15).
const THRESHOLD: f32 = 0.15;

pub(crate) struct Yin {
    sample_rate: f32,
    fft_len: usize,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    a: Vec<f32>,
    b: Vec<f32>,
    spec_a: Vec<Complex<f32>>,
    spec_b: Vec<Complex<f32>>,
    corr: Vec<f32>,
    d: Vec<f32>,
}

impl Yin {
    pub(crate) fn new(sample_rate: u32) -> Self {
        let fft_len = 4 * WINDOW;
        let mut planner = RealFftPlanner::<f32>::new();
        let forward = planner.plan_fft_forward(fft_len);
        let inverse = planner.plan_fft_inverse(fft_len);
        Self {
            sample_rate: sample_rate as f32,
            fft_len,
            a: forward.make_input_vec(),
            b: forward.make_input_vec(),
            spec_a: forward.make_output_vec(),
            spec_b: forward.make_output_vec(),
            corr: inverse.make_output_vec(),
            d: vec![0.0; WINDOW],
            forward,
            inverse,
        }
    }

    /// Pitch of a frame of `2 * WINDOW` samples: `(hz, confidence)`, confidence being one
    /// minus the normalised difference at the chosen lag. `None` for silence.
    pub(crate) fn process(&mut self, frame: &[f32]) -> Option<(f32, f32)> {
        assert_eq!(frame.len(), 2 * WINDOW);
        let energy = |s: &[f32]| s.iter().map(|x| f64::from(*x) * f64::from(*x)).sum::<f64>();
        let e0 = energy(&frame[..WINDOW]);
        if e0 <= 1e-12 {
            return None;
        }
        self.a.fill(0.0);
        self.b.fill(0.0);
        self.a[..WINDOW].copy_from_slice(&frame[..WINDOW]);
        self.b[..2 * WINDOW].copy_from_slice(frame);
        self.forward.process(&mut self.a, &mut self.spec_a).ok()?;
        self.forward.process(&mut self.b, &mut self.spec_b).ok()?;
        for (x, y) in self.spec_a.iter_mut().zip(&self.spec_b) {
            *x = x.conj() * y;
        }
        self.inverse
            .process(&mut self.spec_a, &mut self.corr)
            .ok()?;
        let scale = 1.0 / self.fft_len as f32;
        // Running energy of frame[tau .. tau + WINDOW].
        let mut e_tau = e0;
        self.d[0] = 0.0;
        for tau in 1..WINDOW {
            let out = f64::from(frame[tau - 1]);
            let inn = f64::from(frame[tau - 1 + WINDOW]);
            e_tau += inn * inn - out * out;
            let r = f64::from(self.corr[tau] * scale);
            self.d[tau] = (e0 + e_tau - 2.0 * r).max(0.0) as f32;
        }
        // Cumulative mean normalised difference.
        let mut cmnd = vec![1.0f32; WINDOW];
        let mut running = 0.0f32;
        for tau in 1..WINDOW {
            running += self.d[tau];
            cmnd[tau] = if running > 0.0 {
                self.d[tau] * tau as f32 / running
            } else {
                1.0
            };
        }
        let tau_min = ((self.sample_rate / 4000.0) as usize).max(2);
        let mut pick = None;
        let mut tau = tau_min;
        while tau < WINDOW - 1 {
            if cmnd[tau] < THRESHOLD {
                while tau + 1 < WINDOW - 1 && cmnd[tau + 1] < cmnd[tau] {
                    tau += 1;
                }
                pick = Some(tau);
                break;
            }
            tau += 1;
        }
        let tau =
            pick.or_else(|| (tau_min..WINDOW - 1).min_by(|&x, &y| cmnd[x].total_cmp(&cmnd[y])))?;
        let (y0, y1, y2) = (cmnd[tau - 1], cmnd[tau], cmnd[tau + 1]);
        let denom = y0 - 2.0 * y1 + y2;
        let shift = if denom.abs() > f32::EPSILON {
            (0.5 * (y0 - y2) / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let lag = tau as f32 + shift;
        Some((self.sample_rate / lag, (1.0 - y1).clamp(0.0, 1.0)))
    }
}

/// Samples per analysis frame.
pub(crate) const FRAME: usize = 2 * WINDOW;
