//! Cue-list construction: [`StickCue`]s from the document into the
//! classic (`PCOB`) and extended (`PCO2`) lists in golden file order.

use super::StickCue;
use crate::rbusb::anlz::{Cue, CueList, ExtendedCue, CUE_TYPE_LOOP, CUE_TYPE_POINT, NO_LOOP};

/// Rekordbox's default hot-cue RGB in golden exports.
const DEFAULT_HOT_CUE_RGB: (u8, u8, u8) = (0xff, 0x00, 0x17);

fn parse_rgb(color: Option<&str>) -> (u8, u8, u8) {
    let Some(hex) = color.and_then(|c| c.strip_prefix('#')) else {
        return DEFAULT_HOT_CUE_RGB;
    };
    if hex.len() != 6 || !hex.is_ascii() {
        return DEFAULT_HOT_CUE_RGB;
    }
    match (
        u8::from_str_radix(&hex[0..2], 16),
        u8::from_str_radix(&hex[2..4], 16),
        u8::from_str_radix(&hex[4..6], 16),
    ) {
        (Ok(r), Ok(g), Ok(b)) => (r, g, b),
        _ => DEFAULT_HOT_CUE_RGB,
    }
}

/// Beat-loop fraction for the PCP2 entry: loop length in beats at the
/// track's BPM when it rounds cleanly, else (0, 0).
fn loop_fraction(c: &StickCue, bpm: Option<f64>) -> (u16, u16) {
    let (Some(end), Some(bpm)) = (c.loop_end_ms, bpm) else {
        return (0, 0);
    };
    if bpm <= 0.0 || end <= c.position_ms {
        return (0, 0);
    }
    let beats = (end - c.position_ms) as f64 * bpm / 60_000.0;
    let rounded = beats.round();
    if (1.0..=512.0).contains(&rounded) && (beats - rounded).abs() / rounded < 0.05 {
        (rounded as u16, 1)
    } else {
        (0, 0)
    }
}

/// Convert a track's cues into the classic + extended lists in golden file
/// order: hot and memory lists split apart, each sorted by descending time;
/// memory entries chain (prev, next) indices while hot entries leave both
/// at 0xffff.
pub(super) fn build_cue_lists(cues: &[StickCue], bpm: Option<f64>) -> CueList {
    let mut hot: Vec<&StickCue> = cues.iter().filter(|c| c.hot_slot.is_some()).collect();
    let mut memory: Vec<&StickCue> = cues.iter().filter(|c| c.hot_slot.is_none()).collect();
    hot.sort_by_key(|c| std::cmp::Reverse(c.position_ms));
    memory.sort_by_key(|c| std::cmp::Reverse(c.position_ms));

    let classic = |c: &StickCue, order: (u16, u16)| Cue {
        hot_cue: c.hot_slot.unwrap_or(0),
        status: 0,
        order_first: order.0,
        order_last: order.1,
        cue_type: if c.loop_end_ms.is_some() {
            CUE_TYPE_LOOP
        } else {
            CUE_TYPE_POINT
        },
        time_ms: c.position_ms,
        loop_time_ms: c.loop_end_ms.unwrap_or(NO_LOOP),
    };
    let extended = |c: &StickCue| {
        let mut e = ExtendedCue::new(
            c.hot_slot.unwrap_or(0),
            if c.loop_end_ms.is_some() {
                CUE_TYPE_LOOP
            } else {
                CUE_TYPE_POINT
            },
            c.position_ms,
            c.loop_end_ms.unwrap_or(NO_LOOP),
        );
        e.comment = c.name.clone();
        if c.hot_slot.is_some() {
            e.hot_cue_color_rgb = parse_rgb(c.color.as_deref());
        }
        let (num, denom) = loop_fraction(c, bpm);
        e.loop_numerator = num;
        e.loop_denominator = denom;
        e
    };

    let chain = |i: usize, len: usize| -> (u16, u16) {
        let prev = if i == 0 { 0xffff } else { (i - 1) as u16 };
        let next = if i + 1 == len { 0xffff } else { (i + 1) as u16 };
        (prev, next)
    };

    CueList {
        hot: hot.iter().map(|c| classic(c, (0xffff, 0xffff))).collect(),
        memory: memory
            .iter()
            .enumerate()
            .map(|(i, c)| classic(c, chain(i, memory.len())))
            .collect(),
        hot_ext: hot.iter().map(|c| extended(c)).collect(),
        memory_ext: memory.iter().map(|c| extended(c)).collect(),
    }
}

/// Proof harnesses (`cargo kani -p openanalysis-convert`, specs/requirements/parsers.md).
#[cfg(kani)]
mod proofs {
    use super::*;

    /// PRS-7: any 7-byte UTF-8 color string parses or falls back.
    #[kani::proof]
    #[kani::unwind(10)]
    fn parse_rgb_never_panics() {
        let bytes: [u8; 7] = kani::any();
        let Ok(color) = std::str::from_utf8(&bytes) else {
            return;
        };
        let _ = parse_rgb(Some(color));
        let _ = parse_rgb(None);
    }
}
