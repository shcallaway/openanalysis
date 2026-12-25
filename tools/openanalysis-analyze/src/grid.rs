//! Beatgrid solving: tempo resolution (unfold + refine), beat phase, and
//! downbeat voting. See [`detect_grid`].

use crate::dsp::{energy_envelope, lowband_envelope, AnalysisConfig, HOP};

/// A static beatgrid: first-beat anchor + constant tempo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    /// First beat time in seconds.
    pub anchor_secs: f64,
    /// Beats per minute.
    pub bpm: f64,
    /// Beats in a bar (currently three or four).
    pub beats_per_bar: usize,
    /// Offset of the first downbeat relative to the anchor beat.
    pub downbeat_offset: usize,
    /// Harmonic-sum autocorrelation of the chosen tempo (see
    /// [`tempo_candidates`]) — the grid's confidence evidence. Manual
    /// override grids carry 1.0.
    pub score: f64,
}

/// Below this [`Grid::score`] a solved grid is presented as "weak" —
/// drifting or beatless material where the static grid may be wrong.
/// Calibrated on the reference D&B library (real chosen tempos scored
/// 0.11–0.19; junk candidates 0.04–0.10).
pub const GRID_SCORE_WEAK: f64 = 0.08;

/// Unfold ratios covering the octave errors BPM detectors make on fast
/// genres. This library's aubio values against genuinely ~174-BPM D&B:
/// 88 = 1/2, 118 = 2/3 (unfolds at 3/2), 138.6 = 4/5 (unfolds at 5/4) —
/// grids built at those tempos put beat markers off the real downbeats on
/// the deck (reported from a live RX3 session, 2026-08-06). Downward
/// ratios let an inflated hint recover — required after a bad resolution
/// has been written back to the library (a ~119 house track whose hint
/// became 178.67 gets home via 2/3).
pub(crate) const UNFOLD_RATIOS: [f64; 9] =
    [1.0, 2.0, 1.5, 4.0 / 3.0, 1.25, 0.5, 2.0 / 3.0, 0.75, 0.8];

/// A candidate is viable when its harmonic-sum score reaches this fraction
/// of the best candidate's; among viable candidates the fastest wins (see
/// the selection rationale in [`resolve_tempo`]). Subharmonics of the true
/// tempo all tie near the top — they are the same pulse counted slower —
/// so the tie breaks upward, while a genuinely slow track shows nothing at
/// its doubled period and never gets doubled.
pub(crate) const UNFOLD_VIABLE: f64 = 0.85;

/// Pearson autocorrelation of `v` at integer `lag` (hops), maximized over
/// lag±1 to absorb envelope quantization. Mean-subtracted: a non-negative
/// novelty curve carries a large DC floor that would let every candidate
/// lag correlate at noise-parity with the true period.
fn norm_autocorr(v: &[f32], lag: usize) -> f64 {
    let mut best = 0.0f64;
    for l in lag.saturating_sub(1)..=lag + 1 {
        if l == 0 || l >= v.len() {
            continue;
        }
        let n = v.len() - l;
        let (mut s0, mut s1) = (0.0f64, 0.0f64);
        for i in 0..n {
            s0 += f64::from(v[i]);
            s1 += f64::from(v[i + l]);
        }
        let (m0, m1) = (s0 / n as f64, s1 / n as f64);
        let (mut dot, mut e0, mut e1) = (0.0f64, 0.0f64, 0.0f64);
        for i in 0..n {
            let a = f64::from(v[i]) - m0;
            let b = f64::from(v[i + l]) - m1;
            dot += a * b;
            e0 += a * a;
            e1 += b * b;
        }
        let denom = (e0 * e1).sqrt();
        if denom > 0.0 {
            best = best.max(dot / denom);
        }
    }
    best
}

/// Score every unfold candidate of `bpm_hint` by harmonic-sum
/// autocorrelation: the mean of the normalized autocorrelation at 1-4×
/// the candidate's beat period. A true tempo (and its subharmonics)
/// resonates at every multiple; a 3/2 or 4/3 junk ratio only hits the
/// multiples it shares with the true period and scores ~half. Single-lag
/// autocorrelation was too noisy on real music — junk ratios reached
/// noise-level parity with the truth. Public for tuning/diagnosis (the
/// `tuning` feature surfaces it in docs); [`detect_grid`] applies the
/// selection rule.
#[doc(hidden)]
pub fn tempo_candidates(
    novelty: &[f32],
    hop_secs: f64,
    bpm_hint: f64,
    cfg: &AnalysisConfig,
) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for &ratio in &cfg.unfold_ratios {
        let cand = bpm_hint * ratio;
        if !(40.0..=250.0).contains(&cand) {
            continue;
        }
        let lag = 60.0 / cand / hop_secs;
        let score = (1..=4)
            .map(|k| norm_autocorr(novelty, (lag * k as f64).round() as usize))
            .sum::<f64>()
            / 4.0;
        out.push((cand, score));
    }
    out
}

/// Pick the beat-level tempo among the unfold candidates (see
/// [`UNFOLD_VIABLE`] for the reasoning). Returns (bpm, that tempo's
/// harmonic-sum score).
fn resolve_tempo(
    novelty: &[f32],
    hop_secs: f64,
    bpm_hint: f64,
    cfg: &AnalysisConfig,
) -> (f64, f64) {
    let cands = tempo_candidates(novelty, hop_secs, bpm_hint, cfg);
    let best = cands.iter().fold(
        (bpm_hint, 0.0f64),
        |m, &(c, s)| if s > m.1 { (c, s) } else { m },
    );
    if best.1 <= 0.0 {
        return (bpm_hint, 0.0);
    }
    // Fastest viable candidate wins. The downward ratios matter here even
    // when they can't be the answer: deep subharmonics of the true tempo
    // score highest of all (every one of their harmonic lags is a true
    // multiple), which RAISES the viability bar and squeezes junk ratios
    // out (measured: a ~134 house track scores 67 at 0.392, 134 at 0.359,
    // and 3/2-junk 178.7 at 0.238 — under the bar). Two rejected designs,
    // both measured worse on real music: picking the best scorer outright
    // loses to noise winners in flat tables (110.9 edging true 177.4 by
    // 0.001), and restricting to integer multiples of the best scorer
    // strands the choice on junk anchors (best = 66.6 → fastest multiple
    // 133.2, true 177.6 unreachable).
    // Seed with zero, not the hint: the viable set always contains the
    // best scorer, and seeding with the hint silently blocked every
    // downward resolution (an inflated 178.67 hint could never come back
    // to the true 134 no matter the scores).
    // The viable set contains the best scorer only while `unfold_viable`
    // <= 1; a config value above 1 empties the filter and leaked bpm 0.0,
    // whose infinite period saturated the phase-search step count into a
    // hard spin (found 2026-08-21 via a grid_eval sabotage run). Fall back
    // to the best scorer instead of propagating zero.
    let picked = cands
        .iter()
        .filter(|&&(_, s)| s >= best.1 * cfg.unfold_viable)
        .fold(
            (0.0, 0.0),
            |acc, &(c, s)| if c > acc.0 { (c, s) } else { acc },
        );
    if picked.0 > 0.0 {
        picked
    } else {
        best
    }
}

/// Mean Pearson autocorrelation at every multiple of the beat period
/// inside a FIXED absolute lag window (1-4 s) — comparable across tempo
/// levels, unlike the per-level score in [`tempo_candidates`] (which decays
/// with level: sharper peaks at longer lags). Used ONLY by the near-miss
/// hint guard in [`detect_grid`]: level-fair scores separate junk ratios
/// from true tempos cleanly, but always prefer the bar over the beat, so
/// they cannot drive level selection.
fn level_fair_score(novelty: &[f32], hop_secs: f64, bpm: f64) -> f64 {
    let period = 60.0 / bpm;
    let k0 = ((1.0 / period).ceil() as usize).max(1);
    let k1 = ((4.0 / period).floor() as usize).max(k0);
    let mut sum = 0.0;
    for k in k0..=k1 {
        sum += norm_autocorr(novelty, (k as f64 * period / hop_secs).round() as usize);
    }
    sum / (k1 - k0 + 1) as f64
}

/// Refine the tempo around `bpm0` by maximizing the phase-comb score over
/// the whole track: a tempo error accumulates phase drift across hundreds
/// of beats, so the comb mean peaks sharply at the true tempo. Matters
/// because the unfolded library BPM inherits the detector's fractional
/// error doubled (aubio's 89.19 → 178.39 for a track produced at exactly
/// 175) — grids that lock at the drop and drift audibly a phrase later.
/// Coarse-to-fine: ±8% at 0.05% steps, then ±0.1% at 0.005% around the
/// winner.
fn refine_tempo(novelty: &[f32], hop_secs: f64, duration: f64, bpm0: f64) -> f64 {
    // Score only the middle of the track: beatless intros/outros (liquid
    // D&B piano openings) contribute novelty that correlates at unrelated
    // tempos and drags the comb off the produced value.
    let lo = (novelty.len() as f64 * 0.2) as usize;
    let hi = (novelty.len() as f64 * 0.8) as usize;
    let mid = &novelty[lo..hi.max(lo + 1)];
    let mid_dur = duration * 0.6;
    let mut best_bpm = bpm0;
    let mut best_score = phase_search(mid, hop_secs, mid_dur, 60.0 / bpm0).1;
    // The end-to-end 22.05 kHz fixtures expose hints ~6% above the pulse.
    // Leave room to recover those estimates instead of pinning the grid to
    // the edge of a ±5% search (127.02 -> 120.55 instead of 120).
    for (span, step) in [(0.08, 0.0005), (0.001, 0.00005)] {
        let center = best_bpm;
        let n = (span / step) as i64;
        for i in -n..=n {
            let cand = center * (1.0 + i as f64 * step);
            if cand == best_bpm || !(40.0..=250.0).contains(&cand) {
                continue;
            }
            let (_, score) = phase_search(mid, hop_secs, mid_dur, 60.0 / cand);
            if score > best_score {
                best_score = score;
                best_bpm = cand;
            }
        }
    }
    // Snap refinement jitter onto the produced value: electronic tracks are
    // authored at integer (or half) BPM, and the comb lands within ~0.01 of
    // it. Anything further away is left as measured.
    let snapped = (best_bpm * 2.0).round() / 2.0;
    if (best_bpm - snapped).abs() <= 0.02 {
        best_bpm = snapped;
    }
    best_bpm
}

/// Mean novelty at `phase + k*period`, maximized over phase at 1 ms
/// resolution. Returns (best_phase, mean novelty at that phase).
fn phase_search(novelty: &[f32], hop_secs: f64, duration: f64, period: f64) -> (f64, f64) {
    // A non-finite or non-positive period never happens for a valid BPM,
    // but if one leaks in it either saturates `steps` (inf) or stalls the
    // comb walk (0) — both hard spins. Refuse rather than loop.
    if !period.is_finite() || period <= 0.0 {
        return (0.0, f64::MIN);
    }
    let value_at = |t: f64| -> f64 {
        let i = (t / hop_secs) as usize;
        novelty.get(i).copied().unwrap_or(0.0).into()
    };
    let mean_at = |phase: f64| -> f64 {
        let mut score = 0.0;
        let mut n = 0u32;
        let mut t = phase;
        while t < duration {
            score += value_at(t);
            n += 1;
            t += period;
        }
        if n > 0 {
            score / f64::from(n)
        } else {
            f64::MIN
        }
    };
    let mut best_phase = 0.0f64;
    let mut best_score = f64::MIN;
    let steps = (period * 1000.0) as usize;
    for s in 0..steps.max(1) {
        let phase = s as f64 / 1000.0;
        let score = mean_at(phase);
        if score > best_score {
            best_score = score;
            best_phase = phase;
        }
    }
    (best_phase, best_score)
}

/// [`phase_search`] restricted to ±¼ period around `center`: used to
/// re-anchor the grid on a drop edge, where the neighborhood is known and
/// the comb only supplies the fine alignment.
fn phase_search_near(
    novelty: &[f32],
    hop_secs: f64,
    duration: f64,
    period: f64,
    center: f64,
) -> (f64, f64) {
    let value_at = |t: f64| -> f64 {
        let i = (t / hop_secs) as usize;
        novelty.get(i).copied().unwrap_or(0.0).into()
    };
    let mean_at = |phase: f64| -> f64 {
        let mut score = 0.0;
        let mut n = 0u32;
        let mut t = phase;
        while t < duration {
            score += value_at(t);
            n += 1;
            t += period;
        }
        if n > 0 {
            score / f64::from(n)
        } else {
            f64::MIN
        }
    };
    let half_range = 0.25 * period;
    let steps = (2.0 * half_range * 1000.0) as usize;
    let mut best_phase = center.rem_euclid(period);
    let mut best_score = f64::MIN;
    for s in 0..=steps.max(1) {
        let phase = (center - half_range + s as f64 / 1000.0).rem_euclid(period);
        let score = mean_at(phase);
        if score > best_score {
            best_score = score;
            best_phase = phase;
        }
    }
    (best_phase, best_score)
}

/// Resolve + refine the tempo from the BPM hint, including the near-miss
/// hint guard. The ratio pipeline assumes the hint is right or wrong by a
/// clean musical ratio; a detector value that is merely CLOSE (aubio's
/// 137.45 for a 134 track) makes every candidate junk, and refinement then
/// polishes the wrong pick. Refining the hint itself recovers the true
/// tempo in that case — adopt it when it is NOT harmonically related to
/// the winner (same family means the level decision already went through
/// the proven rule; level-fair scores must not re-litigate it, they always
/// prefer the bar) and it beats the winner on the level-fair metric, where
/// junk-vs-true separates cleanly. Returns (bpm, harmonic-sum score).
fn solve_tempo(
    novelty: &[f32],
    hop_secs: f64,
    duration: f64,
    hint: f64,
    cfg: &AnalysisConfig,
) -> (f64, f64) {
    // Compare harmonic candidates after correcting ordinary detector error.
    // Scoring the raw hint first can make every candidate miss the pulses:
    // 91.9 instead of 87 then incorrectly wins over a real 174 BPM pulse.
    let hint_refined = refine_tempo(novelty, hop_secs, duration, hint);
    let (bpm, score) = resolve_tempo(novelty, hop_secs, hint_refined, cfg);
    let bpm = refine_tempo(novelty, hop_secs, duration, bpm);
    let r = if bpm > hint_refined {
        bpm / hint_refined
    } else {
        hint_refined / bpm
    };
    let family = [1.0, 2.0, 3.0, 4.0]
        .iter()
        .any(|&k| (r / k - 1.0).abs() < 0.02);
    if !family
        && level_fair_score(novelty, hop_secs, hint_refined)
            > level_fair_score(novelty, hop_secs, bpm)
    {
        let lag = 60.0 / hint_refined / hop_secs;
        let s = (1..=4)
            .map(|k| norm_autocorr(novelty, (lag * k as f64).round() as usize))
            .sum::<f64>()
            / 4.0;
        (hint_refined, s)
    } else {
        (bpm, score)
    }
}

/// Strong, different local pulse estimates are evidence against a static
/// grid, even when the whole-track autocorrelation has a plausible peak.
/// Restrict both searches to the same tempo level; this is not a meter or
/// half/double-time classifier. Weak local estimates cannot establish drift.
fn has_tempo_drift(novelty: &[f32], hop_secs: f64, duration: f64, bpm: f64) -> bool {
    if duration < 12.0 {
        return false;
    }
    let middle = novelty.len() / 2;
    let first = &novelty[..middle];
    let last = &novelty[middle..];
    let first_bpm = refine_tempo(first, hop_secs, first.len() as f64 * hop_secs, bpm);
    let last_bpm = refine_tempo(last, hop_secs, last.len() as f64 * hop_secs, bpm);
    let first_score = level_fair_score(first, hop_secs, first_bpm);
    let last_score = level_fair_score(last, hop_secs, last_bpm);
    (first_bpm - last_bpm).abs() / bpm > 0.01 && first_score > 0.15 && last_score > 0.15
}

/// Per-beat evidence is the max over a small window around the beat:
/// transients occupy one or two envelope bins, and point-sampling turns
/// the comb into a per-phase lottery (measured on synthetic kicks: a
/// non-downbeat phase drew 3.5x the novelty of the accented one).
fn window_max(v: &[f32], t: f64, hop_secs: f64) -> f64 {
    let i0 = ((t - 0.01).max(0.0) / hop_secs) as usize;
    let i1 = ((t + 0.06) / hop_secs) as usize;
    (i0..=i1)
        .map(|i| v.get(i).copied().unwrap_or(0.0) as f64)
        .fold(0.0, f64::max)
}

/// Mean of [`window_max`] over the comb `start + k*step` across the track.
fn comb_mean(v: &[f32], start: f64, step: f64, duration: f64, hop_secs: f64) -> f64 {
    let mut sum = 0.0;
    let mut n = 0u32;
    let mut t = start;
    while t < duration {
        sum += window_max(v, t, hop_secs);
        n += 1;
        t += step;
    }
    if n > 0 {
        sum / f64::from(n)
    } else {
        0.0
    }
}

/// Detect an accented three-beat cycle without interpreting ordinary uniform
/// kicks as meter evidence. Compare variance explained by the three/four phase
/// means; require a strong, stable triple pattern in both halves of the track.
/// Four remains the fallback when the audio cannot distinguish the meters.
fn detect_meter(low: &[f32], phase: f64, period: f64, duration: f64, hop_secs: f64) -> usize {
    let n = ((duration - phase).max(0.0) / period).floor() as usize;
    let accents: Vec<f64> = (0..n)
        .map(|k| window_max(low, phase + k as f64 * period, hop_secs))
        .collect();
    let triple = |values: &[f64]| {
        // At least six complete triple bars per half, so a single fill or
        // isolated accent cannot establish a track-wide meter.
        if values.len() < 18 {
            return false;
        }
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        let total = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
        if total <= f64::EPSILON {
            return false;
        }
        let explained = |meter: usize| {
            let mut sums = vec![0.0; meter];
            let mut counts = vec![0usize; meter];
            for (k, &x) in values.iter().enumerate() {
                sums[k % meter] += x;
                counts[k % meter] += 1;
            }
            let means: Vec<f64> = sums
                .iter()
                .zip(&counts)
                .map(|(s, &n)| s / n as f64)
                .collect();
            let score = means
                .iter()
                .zip(&counts)
                .map(|(x, &n)| n as f64 * (x - mean).powi(2))
                .sum::<f64>()
                / total;
            let mut sorted = means;
            sorted.sort_by(f64::total_cmp);
            (
                score,
                sorted[meter - 1] / sorted[meter - 2].max(f64::EPSILON),
            )
        };
        let (three, contrast) = explained(3);
        let (four, _) = explained(4);
        three >= 0.5 && three >= four + 0.2 && contrast >= 1.5
    };
    let middle = accents.len() / 2;
    if triple(&accents[..middle]) && triple(&accents[middle..]) {
        3
    } else {
        4
    }
}

/// Drop-anchored phase correction. The full-band comb locks onto
/// whichever onset family is densest, and on syncopated material that
/// can be the WRONG family — a garage track's grid sat between every
/// audible beat while the comb was perfectly happy (its top-400 onsets
/// were phase-uniform: nothing to lock to), and two D&B grids in the
/// library measured 0.55/0.72 beats off their own drops (live report +
/// sweep, 2026-08-07; kick-comb ratios were tried as the discriminator
/// first and could not separate broken grids from offbeat-bass tracks).
/// The drop is ground truth: the largest mid-track energy step-up lands
/// on a beat, essentially always, and a grid whose lines miss the drop
/// is wrong for a DJ no matter what the comb prefers. The entry doesn't
/// qualify (before-window must carry real energy) — tracks can open on
/// an offbeat pickup, and the same garage track does.
/// Returns the (possibly re-anchored) beat phase.
#[allow(clippy::too_many_arguments)]
fn drop_anchor_correction(
    env: &[f32],
    low: &[f32],
    novelty: &[f32],
    hop_secs: f64,
    duration: f64,
    period: f64,
    mut best_phase: f64,
) -> f64 {
    let hops_per_beat = period / hop_secs;
    let win = (4.0 * hops_per_beat).round() as usize;
    if env.len() > 2 * win + 2 {
        let mut pre = vec![0.0f64; env.len() + 1];
        for (i, &e) in env.iter().enumerate() {
            pre[i + 1] = pre[i] + f64::from(e);
        }
        let total_mean = pre[env.len()] / env.len() as f64;
        let floor = total_mean * 0.05 + f64::EPSILON;
        let mut best_ratio = 2.0; // decisiveness floor
        let mut best_i = None;
        let step = ((hops_per_beat / 4.0) as usize).max(1);
        let mut i = win;
        while i + win <= env.len() {
            let before = (pre[i] - pre[i - win]) / win as f64;
            let after = (pre[i + win] - pre[i]) / win as f64;
            if before >= 0.1 * total_mean {
                let r = (after + floor) / (before + floor);
                if r > best_ratio {
                    best_ratio = r;
                    best_i = Some(i);
                }
            }
            i += step;
        }
        if let Some(bi) = best_i {
            // The attack of the drop's first hit: LOW-BAND flux peak
            // within a beat of the step boundary. Full-band novelty
            // caught snare-roll hits near D&B drops and mis-measured a
            // quarter of the library's (correct) grids as off; the
            // bass entering IS the drop, so the kick attack is the
            // reliable edge.
            let low_flux: Vec<f32> = std::iter::once(0.0)
                .chain(low.windows(2).map(|w| (w[1] - w[0]).max(0.0)))
                .collect();
            let lo = bi.saturating_sub((hops_per_beat * 0.5) as usize);
            let hi = (bi + hops_per_beat as usize).min(low_flux.len().saturating_sub(1));
            let edge = (lo..=hi)
                .max_by(|&a, &b| low_flux[a].total_cmp(&low_flux[b]))
                .unwrap_or(bi);
            let target = (edge as f64 * hop_secs).rem_euclid(period);
            let mut dist = (best_phase - target).abs();
            dist = dist.min(period - dist);
            let corrected = if dist > 0.2 * period {
                phase_search_near(novelty, hop_secs, duration, period, target).0
            } else {
                best_phase
            };
            // Veto: the corrected phase must carry DECISIVELY more
            // kick energy than the original — beats have kicks on
            // them. A noisy edge near a correct grid re-anchors ONTO
            // an off-kick phase and fails this; a genuine family
            // mislock (grid on the hats, kicks halfway between)
            // passes with room to spare (the confirmed-broken garage
            // track measures 1.48x). Two rejected gates, both measured
            // on the 324-track sweep: the full-band comb score vetoed
            // that same broken track (its hat family out-combs its
            // kick family 1.55x), and a plain >= let through eleven
            // kick-neutral coin flips plus one regression whose old
            // phase carried 20% more kick.
            let kick_new = comb_mean(low, corrected, period, duration, hop_secs);
            let kick_old = comb_mean(low, best_phase, period, duration, hop_secs);
            let accept = kick_new >= 1.10 * kick_old;
            if dist > 0.2 * period && accept {
                best_phase = corrected;
            }
        }
    }
    best_phase
}

/// Downbeat vote: three pieces of evidence, each insufficient alone.
/// - Kick energy (low-band mean per beat phase): decisive on D&B, where
///   the kick owns beat 1 and the snare owns beat 3 — but a four-way tie
///   on four-on-the-floor house, where every beat has a kick.
/// - Phrase change (full-band onset novelty per beat phase): loops
///   restart and new elements enter on the 1, which marks the downbeat
///   even when the kick pattern is uniform.
/// - The drop (below): the largest sustained energy step-up in a dance
///   track lands on a downbeat, essentially always. Cast only when
///   decisive (2x step), so uniform material never hears from it.
///
/// Terms are normalized across the bar's phases and kick gets the casting
/// vote (a 16-beat max-over-bars phrase term was tried first — too few
/// samples per bar, and its noise outvoted a clear kick accent).
/// Returns the downbeat offset (0-3).
#[allow(clippy::too_many_arguments)]
fn vote_downbeat(
    env: &[f32],
    low: &[f32],
    novelty: &[f32],
    hop_secs: f64,
    duration: f64,
    period: f64,
    best_phase: f64,
    meter: usize,
) -> usize {
    let mut kick = vec![0.0f64; meter];
    let mut phrase = vec![0.0f64; meter];
    for d in 0..meter {
        let start = best_phase + d as f64 * period;
        kick[d] = comb_mean(low, start, meter as f64 * period, duration, hop_secs);
        phrase[d] = comb_mean(novelty, start, meter as f64 * period, duration, hop_secs);
    }
    let (kick_sum, phrase_sum) = (kick.iter().sum::<f64>(), phrase.iter().sum::<f64>());
    // Drop alignment: compare mean full-band energy over the 4 beats after
    // each beat vs the 4 before; the beat with the largest decisive
    // step-up (>= 2x) is a downbeat with near-certainty. Uniform material
    // never clears the floor, so this vote is silent unless a real drop
    // (or the mix entering after an intro) exists.
    let env_mean = |t0: f64, t1: f64| -> f64 {
        let i0 = (t0.max(0.0) / hop_secs) as usize;
        let i1 = ((t1 / hop_secs) as usize).min(env.len());
        if i1 <= i0 {
            return 0.0;
        }
        env[i0..i1].iter().map(|&x| f64::from(x)).sum::<f64>() / (i1 - i0) as f64
    };
    let eps = env_mean(0.0, duration) * 0.05 + f64::EPSILON;
    let mut drop_phase: Option<usize> = None;
    {
        let mut best_ratio = 2.0f64; // decisiveness floor
                                     // From beat 0: the strongest step-up of all is the track ENTERING —
                                     // DJ-oriented tracks are cut on the bar, so the first beat out of
                                     // (near-)silence is a 1. Scanning from beat 4 made that cue
                                     // unvotable, and a four-on-the-floor track that opens cold on the
                                     // 1 kept its downbeats on beat 3 (live report, 2026-08-07). The
                                     // before-window clamps to the file start, so an empty or silent
                                     // lead-in produces the decisive ratio it should.
        let mut k = 0usize;
        loop {
            let t = best_phase + k as f64 * period;
            if t + meter as f64 * period > duration {
                break;
            }
            let before = env_mean(t - meter as f64 * period, t);
            let after = env_mean(t, t + meter as f64 * period);
            let ratio = (after + eps) / (before + eps);
            if ratio > best_ratio {
                best_ratio = ratio;
                drop_phase = Some(k % meter);
            }
            k += 1;
        }
    }

    // Entry prior: a track that OPENS on a beat usually opens on the 1 —
    // DJ tracks are cut on the bar. Fires only when the first bar's beats
    // already carry at least half the track's average energy (a hot open),
    // so beatless intros never mis-trigger it. It is a PRIOR, not evidence:
    // tracks can open on a pickup (a garage track opened two beats before
    // its 1 — live report, 2026-08-07), so it only arbitrates when the kick
    // pattern is ambiguous; see the casting rule below.
    let hot_open =
        env_mean(best_phase, best_phase + meter as f64 * period) >= 0.5 * env_mean(0.0, duration);

    // Casting rule: when one rotation owns the low band decisively (at
    // least twice the runner-up's kick energy), the kicks ARE the downbeat
    // and no prior may overrule them. The flat-weight priors once outvoted
    // an 80%-of-the-mass kick landslide (0.80 vs 0.02 normalized) on a
    // garage track that opens on a two-beat pickup: drop +0.5 and hot-open
    // +0.75 both backed the entry, and the red lines sat two beats early
    // (live report, 2026-08-07). Priors only arbitrate ambiguous kick
    // patterns — four-on-the-floor, where every beat carries a kick and the
    // rotations tie near 0.25 each.
    let kick_top = (0..meter)
        .max_by(|&a, &b| kick[a].total_cmp(&kick[b]))
        .unwrap_or(0);
    let kick_runner_up = (0..meter)
        .filter(|&d| d != kick_top)
        .map(|d| kick[d])
        .fold(0.0, f64::max);
    let kick_decisive = kick[kick_top] >= 2.0 * kick_runner_up && kick[kick_top] > 0.0;
    let mut best_db = kick_top;
    if !kick_decisive {
        let mut best_db_score = f64::MIN;
        for d in 0..meter {
            let s = if kick_sum > 0.0 {
                kick[d] / kick_sum
            } else {
                0.0
            } + if phrase_sum > 0.0 {
                0.5 * phrase[d] / phrase_sum
            } else {
                0.0
            } + if drop_phase == Some(d) { 0.5 } else { 0.0 }
                + if hot_open && d == 0 { 0.75 } else { 0.0 };
            if s > best_db_score {
                best_db_score = s;
                best_db = d;
            }
        }
    }
    best_db
}

/// The coarse envelope locates a pulse family, but its 512-sample bins cannot
/// establish a precise slope on short tracks. Fit the nearby attacks at 2 ms
/// resolution, only when a dense, regular onset train supports that lattice.
/// Unsupported sparse or drifting material keeps the coarse solution rather
/// than having unrelated peaks forced into a confidently straight grid.
fn refine_onset_lattice(samples: &[f32], sr: u32, bpm: f64, phase: f64) -> (f64, f64) {
    if let Some(fitted) = fit_onset_lattice(samples, sr, bpm, phase) {
        return fitted;
    }
    // Sustained chord tones can beat against one another in a full-band RMS
    // envelope and hide otherwise regular, quiet drum attacks. Isolate the
    // same bass region used for downbeat evidence, with a steeper roll-off.
    // Forward/backward filtering removes phase delay; this is offline analysis,
    // not the playback signal. A fallback must pass the identical density,
    // span, residual and maximum-tempo-change guards as the full-band fit.
    let bass = zero_phase_bass(samples, sr);
    fit_onset_lattice(&bass, sr, bpm, phase)
        .or_else(|| refine_accented_subdivision(&bass, sr, bpm, phase))
        .unwrap_or((bpm, phase))
}

fn zero_phase_bass(samples: &[f32], sr: u32) -> Vec<f32> {
    let a = (-std::f64::consts::TAU * 150.0 / f64::from(sr)).exp();
    let mut bass = samples.to_vec();
    for reverse in [false, true] {
        if reverse {
            bass.reverse();
        }
        let mut state = [0.0; 4];
        for value in &mut bass {
            let mut filtered = f64::from(*value);
            for y in &mut state {
                *y = (1.0 - a) * filtered + a * *y;
                filtered = *y;
            }
            *value = filtered as f32;
        }
    }
    bass.reverse();
    bass
}

fn fine_onset_flux(samples: &[f32], sr: u32) -> (Vec<f64>, f64, f64) {
    let hop = ((f64::from(sr) * 0.002).round() as usize).max(1);
    let dt = hop as f64 / f64::from(sr);
    // Overlapping 10 ms windows suppress carrier-cycle fluctuations without
    // giving up the 2 ms attack timing resolution.
    let window = hop * 5;
    let env: Vec<f64> = (0..samples.len())
        .step_by(hop)
        .map(|start| {
            let c = &samples[start..(start + window).min(samples.len())];
            (c.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / c.len() as f64).sqrt()
        })
        .collect();
    let flux: Vec<f64> = std::iter::once(0.0)
        .chain(env.windows(2).map(|w| (w[1] - w[0]).max(0.0)))
        .collect();
    let center = (window - hop) as f64 / f64::from(sr) / 2.0;
    (flux, dt, center)
}

/// Recover a misplaced beat phase only when a unique, repeated four-beat accent
/// agrees in both halves. Syncopated anticipations can win the ordinary beat
/// comb even though the accented bar start and every second beat are regular.
/// This is a guarded phase repair, not a new tempo-level or meter classifier.
fn refine_accented_subdivision(
    samples: &[f32],
    sr: u32,
    bpm: f64,
    phase: f64,
) -> Option<(f64, f64)> {
    let period = 60.0 / bpm;
    let bar = 4.0 * period;
    let duration = samples.len() as f64 / f64::from(sr);
    if duration < 8.0 * bar {
        return None;
    }
    let (flux, dt, center) = fine_onset_flux(samples, sr);
    let distance = |a: f64, b: f64, cycle: f64| {
        let d = (a - b).rem_euclid(cycle);
        d.min(cycle - d)
    };
    let dominant_phase = |lo: f64, hi: f64| -> Option<f64> {
        let scores: Vec<(f64, f64)> = (0..(bar / dt).ceil() as usize)
            .map(|step| {
                let phase = step as f64 * dt;
                let mut time = phase;
                let (mut sum, mut count) = (0.0, 0);
                while time < hi {
                    if time >= lo {
                        sum += flux.get((time / dt) as usize).copied().unwrap_or(0.0);
                        count += 1;
                    }
                    time += bar;
                }
                (
                    phase,
                    if count >= 4 {
                        sum / f64::from(count)
                    } else {
                        0.0
                    },
                )
            })
            .collect();
        let &(best, score) = scores.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
        let alternative = scores
            .iter()
            .filter(|&&(candidate, _)| distance(candidate, best, bar) > 0.15 * period)
            .map(|&(_, score)| score)
            .fold(0.0, f64::max);
        (score > f64::EPSILON && score >= 1.5 * alternative).then_some(best)
    };
    let best = dominant_phase(0.0, duration)?;
    let first = dominant_phase(0.0, duration / 2.0)?;
    let last = dominant_phase(duration / 2.0, duration)?;
    if distance(first, last, bar) > 0.04 * period
        || distance(best, first, bar) > 0.04 * period
        || distance(best, last, bar) > 0.04 * period
        || distance(best + center, phase, period) <= 0.15 * period
    {
        return None;
    }
    // Verify a dense sequence of alternate beats using the same fine-fit
    // guards. Restore the already-resolved tempo level afterwards; merely
    // finding a strong bar accent cannot establish a usable timing lattice.
    let (half_bpm, anchor) = fit_onset_lattice(
        samples,
        sr,
        bpm / 2.0,
        (best + center).rem_euclid(2.0 * period),
    )?;
    Some((half_bpm * 2.0, anchor.rem_euclid(30.0 / half_bpm)))
}

fn fit_onset_lattice(samples: &[f32], sr: u32, bpm: f64, phase: f64) -> Option<(f64, f64)> {
    let (flux, dt, center) = fine_onset_flux(samples, sr);
    let peak = flux.iter().copied().fold(0.0, f64::max);
    if peak <= f64::EPSILON {
        return None;
    }
    let period = 60.0 / bpm;
    let duration = samples.len() as f64 / f64::from(sr);
    let mut points = Vec::new();
    let mut count = 0;
    let mut k = 0;
    while phase + k as f64 * period < duration - period {
        let time = phase + k as f64 * period;
        let radius = (0.12 * period).min(0.06);
        let lo = ((time - radius).max(0.0) / dt) as usize;
        let hi = (((time + radius) / dt) as usize).min(flux.len() - 1);
        if let Some(i) = (lo..=hi).max_by(|&a, &b| flux[a].total_cmp(&flux[b])) {
            if flux[i] >= peak * 0.1 && i > 0 && i + 1 < flux.len() {
                let (a, b, c) = (flux[i - 1], flux[i], flux[i + 1]);
                let denom = a - 2.0 * b + c;
                let offset = if denom < 0.0 {
                    (0.5 * (a - c) / denom).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                // The RMS window looks ahead; timestamp its center, not its
                // first sample, accounting for the difference between hops.
                points.push((k as f64, (i as f64 + offset) * dt + center));
            }
        }
        count += 1;
        k += 1;
    }
    // A beatless intro/outro is not missing evidence *inside* a drum section.
    // Require dense support across the observed span, and at least half the
    // track, rather than rejecting a regular section after a long tonal pad.
    // Sparse internal attacks and short rhythmic islands still keep the coarse
    // solution; the residual check below continues to reject tempo drift.
    let span = points
        .first()
        .zip(points.last())
        .map_or(0.0, |(first, last)| last.0 - first.0 + 1.0);
    if points.len() < 12 || span < count as f64 * 0.5 || (points.len() as f64) < span * 0.75 {
        return None;
    }
    let fit = |points: &[(f64, f64)]| {
        let n = points.len() as f64;
        let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
        let my = points.iter().map(|p| p.1).sum::<f64>() / n;
        let slope = points
            .iter()
            .map(|&(x, y)| (x - mx) * (y - my))
            .sum::<f64>()
            / points.iter().map(|&(x, _)| (x - mx).powi(2)).sum::<f64>();
        let intercept = my - slope * mx;
        let residual = (points
            .iter()
            .map(|&(x, y)| (y - intercept - slope * x).powi(2))
            .sum::<f64>()
            / n)
            .sqrt();
        (slope, intercept, residual)
    };
    let (mut slope, mut intercept, mut residual) = fit(&points);
    if residual > 0.008 {
        // Smooth polyphonic pads produce carrier beating in the RMS envelope,
        // not drum attacks. A minority of those peaks must not prevent the
        // following long, regular drum section from refining its tempo.
        // Seed from median multi-beat slopes; keep only tightly aligned attacks
        // and still require dense support spanning at least half the track.
        let median = |mut values: Vec<f64>| {
            values.sort_by(f64::total_cmp);
            let mid = values.len() / 2;
            (values[mid] + values[(values.len() - 1) / 2]) / 2.0
        };
        let seed_slope = median(
            points
                .windows(9)
                .map(|w| (w[8].1 - w[0].1) / (w[8].0 - w[0].0))
                .collect(),
        );
        let seed_intercept = median(points.iter().map(|&(x, y)| y - seed_slope * x).collect());
        points.retain(|&(x, y)| (y - seed_intercept - seed_slope * x).abs() <= 0.008);
        let span = points
            .first()
            .zip(points.last())
            .map_or(0.0, |(first, last)| last.0 - first.0 + 1.0);
        if points.len() < 12 || span < count as f64 * 0.5 || (points.len() as f64) < span * 0.75 {
            return None;
        }
        (slope, intercept, residual) = fit(&points);
    }
    if !slope.is_finite() || (slope / period - 1.0).abs() > 0.02 || residual > 0.008 {
        return None;
    }
    // Small negative attack-estimation errors at a cold start must not drop
    // the very first beat by wrapping it to almost one period into the file.
    let anchor = if (-0.010..0.0).contains(&intercept) {
        0.0
    } else {
        intercept.rem_euclid(slope)
    };
    Some((60.0 / slope, anchor))
}

/// Solve for the static beatgrid given the library BPM.
///
/// Tempo: the library BPM is a hint, not gospel — BPM detectors routinely
/// report a fraction of the true tactus on fast genres, so the tempo is
/// resolved among unfold candidates by harmonic-sum autocorrelation (see
/// [`tempo_candidates`] / [`UNFOLD_VIABLE`]).
/// Phase: maximizes onset novelty (positive energy flux) at beat positions,
/// re-anchored on the track's biggest drop when the comb misses it.
/// Downbeat: the beat phase (mod 4) with the highest average energy.
pub fn detect_grid(
    samples: &[f32],
    sample_rate: u32,
    bpm: f64,
    cfg: &AnalysisConfig,
) -> Option<Grid> {
    if samples.is_empty() || sample_rate == 0 || !(40.0..=250.0).contains(&bpm) {
        return None;
    }
    let env = energy_envelope(samples);
    let novelty = novelty_curve(samples)?;
    let hop_secs = HOP as f64 / f64::from(sample_rate);
    let duration = samples.len() as f64 / f64::from(sample_rate);

    let hint = bpm;
    let (bpm, score) = solve_tempo(&novelty, hop_secs, duration, hint, cfg);
    if has_tempo_drift(&novelty, hop_secs, duration, bpm) {
        return None;
    }
    let period = 60.0 / bpm;
    let (best_phase, _) = phase_search(&novelty, hop_secs, duration, period);

    let (bpm, best_phase) = refine_onset_lattice(samples, sample_rate, bpm, best_phase);
    let period = 60.0 / bpm;

    let low = lowband_envelope(samples, sample_rate);
    let best_phase =
        drop_anchor_correction(&env, &low, &novelty, hop_secs, duration, period, best_phase);
    let beats_per_bar = detect_meter(&low, best_phase, period, duration, hop_secs);
    let best_db = vote_downbeat(
        &env,
        &low,
        &novelty,
        hop_secs,
        duration,
        period,
        best_phase,
        beats_per_bar,
    );

    Some(Grid {
        anchor_secs: best_phase,
        bpm,
        downbeat_offset: best_db,
        beats_per_bar,
        score,
    })
}

/// Position of beat `k` inside its bar, 1..=meter: beat 0 is
/// `downbeat_offset` beats before a downbeat. A meter of 0 counts as 1.
fn beat_number(k: usize, meter: usize, downbeat_offset: usize) -> u16 {
    let meter = meter.max(1);
    let (beat, offset) = (k % meter, downbeat_offset % meter);
    // Both terms are below meter; subtract the way round that cannot
    // underflow or overflow, whatever the meter.
    let position = if beat >= offset {
        beat - offset
    } else {
        meter - (offset - beat)
    };
    position as u16 + 1
}

impl Grid {
    /// Position of beat `k` (counted from the anchor) inside its bar, 1..=beats_per_bar.
    pub fn beat_in_bar(&self, k: usize) -> u16 {
        beat_number(k, self.beats_per_bar, self.downbeat_offset)
    }
}

/// Onset novelty (positive energy flux) of a mono signal, one value per [`HOP`].
fn novelty_curve(samples: &[f32]) -> Option<Vec<f32>> {
    let env = energy_envelope(samples);
    if env.len() < 8 {
        return None;
    }
    Some(
        std::iter::once(0.0)
            .chain(env.windows(2).map(|w| (w[1] - w[0]).max(0.0)))
            .collect(),
    )
}

/// A first tempo estimate from the audio alone: the tempo between 60 and 200 BPM (0.5 BPM
/// steps) whose first four beat-period multiples correlate best in the onset novelty
/// curve. Like any detector's number it can be a musical multiple or fraction of the
/// felt tempo; [`detect_grid`] unfolds and refines it. This replaces the external BPM
/// detector Hypnosis used (GPL): the output depends on the audio only.
/// Where dance music mostly sits, and how far (in octaves) a tempo may stray before the hint
/// prefers a neighbouring octave. Autocorrelation alone cannot tell 85 from 170 BPM; measured on
/// his library (`QUALITY.md`), this prior picks the octave Rekordbox picks far more often.
const HINT_PRIOR_CENTER_BPM: f64 = 150.0;
const HINT_PRIOR_SIGMA_OCTAVES: f64 = 0.45;

fn hint_prior(bpm: f64) -> f64 {
    let octaves = (bpm / HINT_PRIOR_CENTER_BPM).log2() / HINT_PRIOR_SIGMA_OCTAVES;
    (-0.5 * octaves * octaves).exp()
}

pub fn estimate_tempo_hint(samples: &[f32], sample_rate: u32) -> Option<f64> {
    if samples.is_empty() || sample_rate == 0 {
        return None;
    }
    let novelty = novelty_curve(samples)?;
    let hop_secs = HOP as f64 / f64::from(sample_rate);
    let mut best = (0.0f64, 0.0f64);
    for step in 0..=280 {
        let bpm = 60.0 + f64::from(step) * 0.5;
        let lag = 60.0 / bpm / hop_secs;
        let score = (1..=4)
            .map(|k| norm_autocorr(&novelty, (lag * f64::from(k)).round() as usize))
            .sum::<f64>()
            / 4.0;
        let score = score * hint_prior(bpm);
        if score > best.1 {
            best = (bpm, score);
        }
    }
    (best.1 > 0.0).then_some(best.0)
}

/// The tempo of a track with no usable constant grid (drifting or irregular): the hint
/// resolved and refined the same way [`detect_grid`] does, without phase or downbeat.
pub fn estimate_tempo(
    samples: &[f32],
    sample_rate: u32,
    hint: f64,
    cfg: &AnalysisConfig,
) -> Option<f64> {
    if samples.is_empty() || sample_rate == 0 || !(40.0..=250.0).contains(&hint) {
        return None;
    }
    let novelty = novelty_curve(samples)?;
    let hop_secs = HOP as f64 / f64::from(sample_rate);
    let duration = samples.len() as f64 / f64::from(sample_rate);
    let (bpm, _) = solve_tempo(&novelty, hop_secs, duration, hint, cfg);
    (bpm.is_finite() && bpm > 0.0).then_some(bpm)
}
