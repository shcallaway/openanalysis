//! The per-track parallel worker: copy audio, analyze (cache-aware), and
//! write the ANLZ pair for one track.

use std::path::Path;

use super::cues::build_cue_lists;
use super::paths::device_paths;
use super::StickTrack;
use crate::rbusb::anlz::{write_2ex, write_dat, write_ext, DatContent, Ex2Content, ExtContent};
use crate::rbusb::error::RbError;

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
    pub(super) ex2_sha256: Option<String>,
    /// The picture embedded in the audio, as the two JPEGs for the stick.
    pub(super) cover: Option<super::artwork::Cover>,
    /// The audio file's own bitrate, for tracks whose document says none.
    pub(super) bitrate_kbps: Option<u32>,
}

/// Copy (if needed) and write ANLZ for one track, from what the caller supplied.
pub(super) fn export_track(
    root: &Path,
    t: &StickTrack,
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

    // 2. the audio's length and rate come from the caller; nothing is decoded here.
    report("write");
    super::check_cancelled(cancelled)?;
    let sample_rate = t.sample_rate;
    let duration_secs = t.duration_secs;
    let (beats, beat_fractions): (Vec<_>, Vec<_>) = if t.beats.is_empty() {
        t.grid
            .as_ref()
            .map(|g| super::expand_beats_exact(g, t.offset_secs, duration_secs))
            .unwrap_or_default()
            .into_iter()
            .unzip()
    } else {
        (t.beats.clone(), Vec::new())
    };
    let has_grid = !beats.is_empty();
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
        beats: beats.clone(),
        waveforms: t
            .waveforms
            .as_ref()
            .map(|w| (w.pwav.clone(), w.pwv2.clone())),
        hot_cues: cue_lists.hot,
        memory_cues: cue_lists.memory,
    });
    let dat_sha256 = crate::rbusb::manifest::sha256_hex(&dat);
    super::check_cancelled(cancelled)?;
    std::fs::write(anlz_dir.join("ANLZ0000.DAT"), dat)
        .map_err(|e| RbError::Io(format!("write DAT: {e}")))?;
    let ext = write_ext(&ExtContent {
        path: rel_audio.clone(),
        waveforms: t
            .waveforms
            .as_ref()
            .map(|w| (w.pwv3.clone(), w.pwv4.clone(), w.pwv5.clone())),
        hot_cues: cue_lists.hot_ext,
        memory_cues: cue_lists.memory_ext,
        beats,
        beat_fractions,
        flac_seek: std::fs::read(&dest)
            .ok()
            .and_then(|data| crate::rbusb::flac_seek::seek_table(&data)),
        phrases: pssi_entries,
        phrases_end_beat,
    });
    let ext_sha256 = crate::rbusb::manifest::sha256_hex(&ext);
    super::check_cancelled(cancelled)?;
    std::fs::write(anlz_dir.join("ANLZ0000.EXT"), ext)
        .map_err(|e| RbError::Io(format!("write EXT: {e}")))?;
    let ex2_sha256 = match t.waveforms.as_ref().filter(|w| !w.pwv7.is_empty()) {
        Some(w) => {
            let ex2 = write_2ex(&Ex2Content {
                path: rel_audio.clone(),
                waveforms: (w.pwv6.clone(), w.pwv7.clone()),
            });
            let sha = crate::rbusb::manifest::sha256_hex(&ex2);
            super::check_cancelled(cancelled)?;
            std::fs::write(anlz_dir.join("ANLZ0000.2EX"), ex2)
                .map_err(|e| RbError::Io(format!("write 2EX: {e}")))?;
            Some(sha)
        }
        None => None,
    };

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
        ex2_sha256,
        cover: super::artwork::read_cover(&dest),
        bitrate_kbps: super::audio_info::read_bitrate(&dest),
    })
}
