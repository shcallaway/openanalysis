//! Reference reading of a beat grid (spec section 5): every beat it implies, and the
//! display BPM. Readers that need per-beat data (a USB export, a waveform overlay) expand
//! the markers this way; two grids that expand to the same beats are the same grid.

use crate::model::Grid;

/// One beat on the track's timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beat {
    /// Seconds on the `gapless-v1` timeline.
    pub time: f64,
    /// Position in its bar, 1-based (1 = downbeat).
    pub bar_beat: u32,
    /// Beats in the bar this beat belongs to.
    pub beats_per_bar: u32,
}

/// Default meter when neither the grid nor a marker sets one.
const DEFAULT_BEATS_PER_BAR: u32 = 4;

fn bar_pos(start: u32, offset: i64, per_bar: u32) -> u32 {
    let per = i64::from(per_bar.max(1));
    ((i64::from(start.max(1)) - 1 + offset).rem_euclid(per) + 1) as u32
}

/// Seconds per beat of segment `i` (from marker `i` to the next, or the final `bpm`).
fn period(grid: &Grid, i: usize) -> Option<f64> {
    let m = grid.markers.get(i)?;
    match (grid.markers.get(i + 1), m.beats_to_next, m.bpm) {
        (Some(next), Some(n), _) if n > 0 => Some((next.time - m.time) / f64::from(n)),
        (None, _, Some(bpm)) if bpm > 0.0 => Some(60.0 / bpm),
        _ => None,
    }
}

/// Every beat in `[0, end)`, in time order. A grid that breaks the structural rules
/// (see `validate_str`) yields the beats up to the first broken marker.
pub fn beats(grid: &Grid, end: f64) -> Vec<Beat> {
    let mut out = Vec::new();
    let Some(first) = grid.markers.first() else {
        return out;
    };
    let mut per_bar = first
        .beats_per_bar
        .or(grid.beats_per_bar)
        .unwrap_or(DEFAULT_BEATS_PER_BAR);
    // Before the first marker: the first segment's tempo, extended backwards.
    if let Some(p) = period(grid, 0) {
        let start = first.bar_beat.unwrap_or(1);
        let mut back = Vec::new();
        let mut j = 1i64;
        loop {
            let t = first.time - j as f64 * p;
            if t < 0.0 {
                break;
            }
            if t < end {
                back.push(Beat {
                    time: t,
                    bar_beat: bar_pos(start, -j, per_bar),
                    beats_per_bar: per_bar,
                });
            }
            j += 1;
        }
        out.extend(back.into_iter().rev());
    }
    for (i, m) in grid.markers.iter().enumerate() {
        if let Some(b) = m.beats_per_bar {
            per_bar = b;
        }
        let Some(p) = period(grid, i) else {
            break;
        };
        let start = m.bar_beat.unwrap_or(1);
        let last = i + 1 == grid.markers.len();
        let count = if last {
            None
        } else {
            m.beats_to_next.map(i64::from)
        };
        let mut j = 0i64;
        loop {
            if count.is_some_and(|n| j >= n) {
                break;
            }
            let t = m.time + j as f64 * p;
            if t >= end {
                break;
            }
            out.push(Beat {
                time: t,
                bar_beat: bar_pos(start, j, per_bar),
                beats_per_bar: per_bar,
            });
            j += 1;
        }
    }
    out
}

/// Display BPM (spec section 5): the tempo of the segment covering the most time within
/// `[0, duration]`, ties going to the earliest segment. The first segment reaches back to
/// 0 and the final one runs to `duration`; with no duration the final segment counts as
/// zero length unless it is the only one.
pub fn display_bpm(grid: &Grid, duration: Option<f64>) -> Option<f64> {
    let n = grid.markers.len();
    let mut best: Option<(f64, f64)> = None; // (covered seconds, bpm)
    for i in 0..n {
        let p = period(grid, i)?;
        let from = if i == 0 { 0.0 } else { grid.markers[i].time };
        let to = match grid.markers.get(i + 1) {
            Some(next) => next.time,
            None => duration.unwrap_or(grid.markers[i].time),
        };
        let covered = (to - from).max(0.0);
        let bpm = 60.0 / p;
        if best.is_none_or(|(c, _)| covered > c) {
            best = Some((covered, bpm));
        }
    }
    best.map(|(_, bpm)| bpm)
}
