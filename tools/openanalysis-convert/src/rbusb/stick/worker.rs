//! The per-track parallel worker: copy audio, analyze (cache-aware), and
//! write the ANLZ pair for one track.

use std::path::Path;

use super::cues::build_cue_lists;
use super::paths::device_paths;
use super::{AudioCache, AudioFacts, StickTrack};
use crate::rbusb::anlz::{write_dat, write_ext, DatContent, ExtContent};
use crate::rbusb::error::RbError;
use openanalysis_waveform::{compute_waveforms, decode::decode_file, Waveforms};

/// Per-track output of the parallel worker phase; everything the sequential
/// PDB-assembly pass needs.
pub(super) struct WorkerOut {
    pub(super) file_size: u32,
    pub(super) sample_rate: u32,
    pub(super) duration: f64,
    pub(super) has_grid: bool,
    /// Centi-BPM of the solved grid — the tempo the deck should display.
    /// May differ from the library BPM when the analyzer unfolded an
    /// octave-folded value (D&B stored at 88 plays at 176).
    pub(super) grid_tempo: Option<u16>,
    pub(super) rel_audio: String,
    pub(super) anlz_rel_dir: String,
    pub(super) filename: String,
    pub(super) dat_sha256: String,
    pub(super) ext_sha256: String,
}

/// Copy (if needed), analyze (cache-aware), and write ANLZ for one track.
pub(super) fn export_track(
    root: &Path,
    t: &StickTrack,
    cache: Option<&AudioCache<'_>>,
    phrase_structure: bool,
    cancelled: &(dyn Fn() -> bool + Sync),
    mut report: impl FnMut(&str),
) -> Result<WorkerOut, RbError> {
    let (filename, rel_audio) = device_paths(t);

    super::check_cancelled(cancelled)?;
    // 1. Reuse only byte-identical audio. Same-size partial copies, external
    // damage, and equal-length tag edits must all be repaired on retry.
    report("copy");
    let dest = root.join(&rel_audio[1..]);
    // rel_audio is always "/Contents/<artist>/<album>/<file>", so the joined
    // destination has a parent by construction.
    std::fs::create_dir_all(dest.parent().unwrap())
        .map_err(|e| RbError::Io(format!("mkdir: {e}")))?;
    let file_size = super::audio_copy::copy_verified(
        Path::new(&t.source_path),
        &dest,
        &root.join("Contents"),
        cancelled,
    )?;

    // 2. audio facts: a valid cache entry skips decoding entirely.
    report("analyze");
    super::check_cancelled(cancelled)?;
    let facts: AudioFacts = match cache.and_then(|c| (c.get)(t)) {
        Some(a) => a,
        None => {
            let audio = decode_file(Path::new(&t.source_path))
                .map_err(|e| RbError::Decode(e.to_string()))?;
            let a = AudioFacts {
                sample_rate: audio.sample_rate,
                duration_secs: audio.duration_secs(),
                waveforms: compute_waveforms(&audio.samples, audio.sample_rate),
            };
            if let Some(c) = cache {
                (c.put)(t, &a);
            }
            a
        }
    };
    super::check_cancelled(cancelled)?;
    let AudioFacts {
        sample_rate,
        duration_secs,
        waveforms,
    } = facts;
    let beats = if t.beats.is_empty() {
        t.grid
            .as_ref()
            .map(|g| super::expand_beats(g, t.offset_secs, duration_secs))
            .unwrap_or_default()
    } else {
        t.beats.clone()
    };
    let has_grid = !beats.is_empty();
    let Waveforms {
        pwav,
        pwv2,
        pwv3,
        pwv4,
        pwv5,
    } = waveforms;

    // 3. write ANLZ — at the hash-derived location the player computes from
    // the audio path (it ignores the PDB's analyze_path entirely).
    let anlz_rel_dir = crate::rbusb::anlz::anlz_rel_dir_for(&rel_audio);
    let anlz_dir = root.join(&anlz_rel_dir[1..]);
    std::fs::create_dir_all(&anlz_dir).map_err(|e| RbError::Io(format!("mkdir anlz: {e}")))?;
    // Beat-based math uses the solved grid tempo, not the library BPM —
    // they differ when the analyzer unfolded an octave-folded value.
    let grid_tempo = beats.first().map(|b| b.tempo);
    let effective_bpm = grid_tempo.map(|c| f64::from(c) / 100.0).or(t.bpm);
    // Phrase structure on the deck (PSSI, UNVERIFIED on hardware): the caller gives the
    // sections as 1-based beats with a mid-mood kind (1 intro / 2 verse / 9 chorus /
    // 10 outro).
    let (pssi_entries, phrases_end_beat) = if phrase_structure && has_grid && !t.phrases.is_empty()
    {
        let mut entries: Vec<crate::rbusb::anlz::PhraseEntry> = Vec::new();
        for p in &t.phrases {
            let beat = match p.at {
                super::PhraseAt::Beat(b) => b,
                super::PhraseAt::Time(secs) => {
                    // The beat the section starts on: the nearest grid beat.
                    let at = super::to_ms(secs + t.offset_secs);
                    let i = beats
                        .partition_point(|b| b.time_ms < at)
                        .min(beats.len() - 1);
                    let i = if i > 0
                        && at - beats[i - 1].time_ms < beats[i].time_ms.saturating_sub(at)
                    {
                        i - 1
                    } else {
                        i
                    };
                    (i + 1).min(usize::from(u16::MAX)) as u16
                }
            };
            if entries.last().is_none_or(|e| e.beat < beat) {
                entries.push(crate::rbusb::anlz::PhraseEntry { beat, kind: p.kind });
            }
        }
        (entries, beats.len().min(usize::from(u16::MAX)) as u16)
    } else {
        (Vec::new(), 0)
    };
    let cue_lists = build_cue_lists(&t.cues, effective_bpm);
    let dat = write_dat(&DatContent {
        path: rel_audio.clone(),
        vbr: vec![0u32; 401],
        beats,
        pwav,
        pwv2,
        hot_cues: cue_lists.hot,
        memory_cues: cue_lists.memory,
    });
    let dat_sha256 = crate::rbusb::manifest::sha256_hex(&dat);
    super::check_cancelled(cancelled)?;
    std::fs::write(anlz_dir.join("ANLZ0000.DAT"), dat)
        .map_err(|e| RbError::Io(format!("write DAT: {e}")))?;
    let ext = write_ext(&ExtContent {
        path: rel_audio.clone(),
        pwv3,
        pwv4,
        pwv5,
        hot_cues: cue_lists.hot_ext,
        memory_cues: cue_lists.memory_ext,
        phrases: pssi_entries,
        phrases_end_beat,
    });
    let ext_sha256 = crate::rbusb::manifest::sha256_hex(&ext);
    super::check_cancelled(cancelled)?;
    std::fs::write(anlz_dir.join("ANLZ0000.EXT"), ext)
        .map_err(|e| RbError::Io(format!("write EXT: {e}")))?;

    Ok(WorkerOut {
        file_size,
        sample_rate,
        duration: duration_secs,
        has_grid,
        grid_tempo,
        rel_audio,
        anlz_rel_dir,
        filename,
        dat_sha256,
        ext_sha256,
    })
}
