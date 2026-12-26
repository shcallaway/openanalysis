//! Full-stick orchestration: copy audio, write ANLZ files and
//! export.pdb into a device root.
//!
//! This is the engine behind the `rekordbox-usb` adapter and behind apps that export to a
//! stick themselves. It is UI-free and translation-only: it writes what [`StickTrack`]
//! holds (beats, cues, phrases) and never detects anything.
//!
//! Semantics: **replaces the device library** (`PIONEER/rekordbox` and `PIONEER/USBANLZ` are
//! rebuilt from scratch); audio under `Contents/` is (over)written per track but never
//! bulk-deleted. The adapter only ever points it at a new, empty folder.
//!
//! This module keeps the public types and the [`export_stick`] orchestration; the phases
//! live in focused submodules: [`paths`] (on-stick naming + ANLZ-collision proofing),
//! [`cues`] (cue-list building), [`worker`] (the per-track copy/waveform/ANLZ worker),
//! [`assemble`] (PDB library assembly) and [`seal`] (the tamper manifest).

mod artwork;
mod assemble;
mod audio_copy;
mod audio_info;
mod audio_staging;
mod cues;
mod paths;
mod seal;
mod worker;

pub use paths::{dedupe_anlz_dirs, device_audio_path, sanitize_component, sanitize_fat_chars};

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use crate::rbusb::anlz::Beat;
use crate::rbusb::error::RbError;
use crate::rbusb::pdb::write::write_export_pdb;
use worker::WorkerOut;

/// One track to export.
#[derive(Debug, Clone)]
pub struct StickTrack {
    pub uuid: String,
    /// Absolute path of the source audio on the host.
    pub source_path: String,
    /// Filename to use on the stick (already pattern-formatted + sanitized).
    pub filename: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub key: String,
    pub year: u16,
    pub track_number: u32,
    pub disc_number: u16,
    pub comment: String,
    /// `YYYY-MM-DD`; `None` uses [`StickSpec::date_added`].
    pub date_added: Option<String>,
    pub bpm: Option<f64>,
    pub bitrate_kbps: Option<u32>,
    /// Content hash of the audio, an identity a caller can key its own data on.
    pub audio_sha256: Option<String>,
    /// Cue points and loops, on Rekordbox's clock.
    pub cues: Vec<StickCue>,
    /// The beat grid on the `gapless-v1` timeline; the writer expands it to one entry per
    /// beat once the audio's length is known. `None`: the track is written without a grid
    /// (unless [`StickTrack::beats`] is given).
    pub grid: Option<openanalysis::Grid>,
    /// The beats exactly as the file stores them, on Rekordbox's clock. For callers that
    /// already hold per-beat data (an analyzer, or a Rekordbox file being reproduced byte for
    /// byte). When not empty, it is used instead of `grid` and `offset_secs` does not apply
    /// to it.
    pub beats: Vec<Beat>,
    /// Seconds Rekordbox's clock runs ahead of `gapless-v1` for this file (the decoder
    /// offset). Added to every grid and phrase time. Cue times are already on Rekordbox's
    /// clock.
    pub offset_secs: f64,
    /// Phrase sections (written only when [`StickSpec::phrase_structure`] is set).
    pub phrases: Vec<StickPhrase>,
    /// Length of the audio in seconds, supplied by the caller (the writer decodes nothing).
    pub duration_secs: f64,
    /// Sample rate of the audio in Hz, supplied by the caller.
    pub sample_rate: u32,
    /// Waveform sections the caller already holds. `None` writes the track without
    /// waveform sections (the deck shows none).
    pub waveforms: Option<Waveforms>,
}

/// Where a phrase section starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PhraseAt {
    /// `gapless-v1` seconds; the writer finds the nearest beat.
    Time(f64),
    /// A 1-based beat number.
    Beat(u16),
}

/// One phrase section: where it starts and its PSSI kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StickPhrase {
    pub at: PhraseAt,
    pub kind: u16,
}

/// Seconds-to-milliseconds as Rekordbox stores times: whole ms, never negative.
pub fn to_ms(secs: f64) -> u32 {
    (secs * 1000.0)
        .round()
        .max(0.0)
        .min(f64::from(u32::MAX) - 1.0) as u32
}

/// The grid as one [`Beat`] per beat in `[0, duration)`, on Rekordbox's clock. Each beat
/// carries the tempo of the segment it starts (centi-BPM); the last beat keeps the tempo
/// of the one before. Bars of more than four beats are folded to 1-4 (the file has no
/// room for more).
pub fn expand_beats(grid: &openanalysis::Grid, offset_secs: f64, duration_secs: f64) -> Vec<Beat> {
    expand_beats_exact(grid, offset_secs, duration_secs)
        .into_iter()
        .map(|(b, _)| b)
        .collect()
}

/// [`expand_beats`] with each beat's part below the millisecond, in thousandths of a ms
/// (Rekordbox stores a beat's time as whole milliseconds, rounded down, plus that part in
/// `PQT2`).
pub fn expand_beats_exact(
    grid: &openanalysis::Grid,
    offset_secs: f64,
    duration_secs: f64,
) -> Vec<(Beat, u16)> {
    let raw = openanalysis::grid::beats(grid, duration_secs);
    let centi = |dt: f64| -> u16 { (6000.0 / dt).round().clamp(1.0, f64::from(u16::MAX)) as u16 };
    let mut out: Vec<(Beat, u16)> = Vec::with_capacity(raw.len());
    for (i, b) in raw.iter().enumerate() {
        let tempo = match raw.get(i + 1) {
            Some(n) if n.time > b.time => centi(n.time - b.time),
            _ => out.last().map_or(12_000, |p| p.0.tempo),
        };
        // Whole ms rounded down (a hair of slack so 41.9999999 does not lose a ms), and the
        // rest in thousandths.
        let ms = ((b.time + offset_secs) * 1000.0).max(0.0) + 1e-6;
        let whole = ms.floor().min(f64::from(u32::MAX) - 1.0);
        let thousandths = (((ms - whole) * 1000.0).floor() as u16).min(999);
        out.push((
            Beat {
                beat_number: ((b.bar_beat.max(1) - 1) % 4 + 1) as u16,
                tempo,
                time_ms: whole as u32,
            },
            thousandths,
        ));
    }
    out
}

/// One cue point or loop on a track.
#[derive(Debug, Clone)]
pub struct StickCue {
    /// 1-based hot cue slot (1 = A); `None` for memory cues.
    pub hot_slot: Option<u32>,
    pub position_ms: u32,
    /// Loop end; `None` for point cues.
    pub loop_end_ms: Option<u32>,
    pub name: String,
    /// Hot-cue color as `#rrggbb`; `None` uses the Rekordbox default red.
    pub color: Option<String>,
}

/// Pioneer waveform sections exactly as they are written into the ANLZ files. The caller
/// computes them (this crate decodes no audio and computes no analysis); the writer only
/// frames them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waveforms {
    /// 400 columns: height (0-31, low 5 bits) | whiteness (0-7) << 5.
    pub pwav: Vec<u8>,
    /// 100 columns: height 0-15 (low nibble).
    pub pwv2: Vec<u8>,
    /// 150 columns/sec: same packing as PWAV.
    pub pwv3: Vec<u8>,
    /// 1200 columns x 6 bytes: height-like bytes 0-2, then the low, mid and high band (a fit to
    /// Rekordbox's values; see `waveform::pwv4_column`).
    pub pwv4: Vec<u8>,
    /// 150 columns/sec x 2 bytes, one big-endian word: red, green, blue (3 bits each, bits
    /// 15-7), height (5 bits, bits 6-2).
    pub pwv5: Vec<u8>,
    /// 1200 columns x 3 bytes: low, mid, high band (0-127), the `.2EX` colour-free preview.
    /// Empty writes no `.2EX` file.
    pub pwv6: Vec<u8>,
    /// 150 columns/sec x 3 bytes: low, mid, high band (0-127), the CDJ-3000 3-band detail.
    /// Empty writes no `.2EX` file.
    pub pwv7: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct StickPlaylist {
    pub name: String,
    /// Index into [`StickSpec::playlists`] of the folder this one sits in; `None` at the
    /// top level. A folder always comes before its children.
    pub parent: Option<usize>,
    /// A folder holds other entries and no tracks.
    pub is_folder: bool,
    /// Track UUIDs in playlist order.
    pub track_uuids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct StickSpec {
    /// Mounted volume root, e.g. `/Volumes/GOLDEN`.
    pub device_root: String,
    pub playlists: Vec<StickPlaylist>,
    pub tracks: Vec<StickTrack>,
    /// `YYYY-MM-DD`, stamped as each track's date-added.
    pub date_added: String,
    /// Unix seconds recorded in the tamper manifest as the export time. `None` uses the
    /// clock; the converter passes a fixed value so that its output is reproducible.
    pub exported_at: Option<u64>,
    /// Write PSSI phrase-structure sections into the EXT ANLZ files. UNVERIFIED on
    /// hardware: whether a CDJ or XDJ renders phrase bars from them is untested.
    pub phrase_structure: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub total: usize,
    pub done: usize,
    pub current: Option<String>,
    pub phase: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickError {
    pub uuid: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickManifest {
    pub exported: usize,
    pub with_grid: usize,
    /// Tracks renamed on the stick to break ANLZ-directory hash collisions
    /// (see [`dedupe_anlz_dirs`]).
    pub renamed_for_anlz: usize,
    pub errors: Vec<StickError>,
}

/// Export everything to the device. Progress is reported per track phase. Per-track work
/// (copy, ANLZ write) runs in parallel across CPU cores; PDB assembly stays sequential in
/// track order so IDs and interned lookup rows are deterministic.
pub fn export_stick(
    spec: &StickSpec,
    on_progress: impl FnMut(Progress),
) -> Result<StickManifest, RbError> {
    export_stick_cancellable(spec, &|| false, on_progress)
}

/// Cancellation is checked before destructive work, within streamed audio IO,
/// between worker phases, and before database/seal publication. The old device
/// library is not rolled back once rebuilding has started; interrupted output
/// is deliberately left unsealed and must be retried before ejecting.
pub fn export_stick_cancellable(
    spec: &StickSpec,
    cancelled: &(dyn Fn() -> bool + Sync),
    mut on_progress: impl FnMut(Progress),
) -> Result<StickManifest, RbError> {
    check_cancelled(cancelled)?;
    let root = Path::new(&spec.device_root);
    if !root.is_dir() {
        return Err(RbError::Invalid(format!(
            "device root {} is not a directory",
            spec.device_root
        )));
    }

    // Fresh device library (audio in Contents/ is left in place). Any old
    // manifest goes first — a crash mid-export must not leave a seal that
    // vouches for the previous library.
    check_cancelled(cancelled)?;
    let pioneer = root.join("PIONEER");
    std::fs::create_dir_all(&pioneer).map_err(|e| RbError::Io(format!("create PIONEER: {e}")))?;
    // A missing seal also describes a valid legacy/rekordbox export. This
    // explicit marker keeps interrupted output distinguishable from one.
    let incomplete = root.join(crate::rbusb::manifest::INCOMPLETE_REL);
    std::fs::write(&incomplete, b"{\"version\":1,\"state\":\"incomplete\"}\n")
        .map_err(|e| RbError::Io(format!("mark export incomplete: {e}")))?;
    if pioneer.exists() {
        crate::rbusb::manifest::remove_manifest(root)?;
        // A stale pre-rename marker would make the finished export read as broken.
        for rel in crate::rbusb::manifest::LEGACY_INCOMPLETE_RELS {
            let _ = std::fs::remove_file(root.join(rel));
        }
    }
    for sub in ["rekordbox", "USBANLZ"] {
        let dir = pioneer.join(sub);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| RbError::Io(format!("clear {}: {e}", dir.display())))?;
        }
        std::fs::create_dir_all(&dir)
            .map_err(|e| RbError::Io(format!("create {}: {e}", dir.display())))?;
    }

    // Collision-proof the ANLZ directories before any worker runs (see
    // dedupe_anlz_dirs) — the working copy's filenames are what every
    // downstream consumer (audio copy, PPTH, PDB rows) sees.
    let mut tracks = spec.tracks.clone();
    let renamed_for_anlz = dedupe_anlz_dirs(&mut tracks);
    let tracks = &tracks;

    let total = tracks.len();
    let completed = AtomicUsize::new(0);

    // Parallel worker phase. Workers report progress through a channel that
    // the calling thread drains, so `on_progress` can stay FnMut.
    let (tx, rx) = std::sync::mpsc::channel::<Progress>();
    let results: Vec<Result<WorkerOut, RbError>> = std::thread::scope(|s| {
        let completed = &completed;
        let handle = s.spawn(move || {
            tracks
                .par_iter()
                .map_with(tx, |tx, t| {
                    let out =
                        worker::export_track(root, t, spec.phrase_structure, cancelled, |phase| {
                            let _ = tx.send(Progress {
                                total,
                                done: completed.load(Ordering::Relaxed),
                                current: Some(t.filename.clone()),
                                phase: phase.into(),
                            });
                        });
                    completed.fetch_add(1, Ordering::Relaxed);
                    out
                })
                .collect()
        });
        for p in rx {
            on_progress(p);
        }
        // A worker panic is a writer bug (workers turn every runtime
        // failure into an Err) — propagate it rather than seal a
        // half-written library.
        handle.join().expect("export worker panicked")
    });
    check_cancelled(cancelled)?;
    // A failed worker must not produce a sealed, apparently healthy subset of
    // the requested device library. Keep the error and leave output unsealed.
    if results.iter().any(|r| matches!(r, Err(RbError::Cancelled))) {
        return Err(RbError::Cancelled);
    }
    if let Some(error) = results.iter().find_map(|r| r.as_ref().err()) {
        return Err(RbError::Io(format!("incomplete device export: {error}")));
    }

    // Sequential assembly: interner IDs depend on first-encounter order, so
    // this must walk tracks in spec order to keep the PDB deterministic.
    let assemble::Assembled {
        lib,
        anlz_sha256,
        artwork,
        with_grid,
        errors,
    } = assemble::assemble_library(spec, tracks, results);
    for (rel, bytes) in &artwork {
        let path = root.join(rel);
        // Every artwork path sits in PIONEER/Artwork/<bucket>/, so it has a parent.
        std::fs::create_dir_all(path.parent().unwrap())
            .map_err(|e| RbError::Io(format!("mkdir artwork: {e}")))?;
        std::fs::write(&path, bytes).map_err(|e| RbError::Io(format!("write artwork: {e}")))?;
    }

    // 5. database
    on_progress(Progress {
        total,
        done: total,
        current: None,
        phase: "database".into(),
    });
    check_cancelled(cancelled)?;
    let pdb = write_export_pdb(&lib);
    std::fs::write(pioneer.join("rekordbox/export.pdb"), &pdb)
        .map_err(|e| RbError::Io(format!("write export.pdb: {e}")))?;
    std::fs::write(
        pioneer.join("rekordbox/exportExt.pdb"),
        crate::rbusb::pdb::EXPORT_EXT_PDB,
    )
    .map_err(|e| RbError::Io(format!("write exportExt.pdb: {e}")))?;

    // 6. tamper seal — written after the library, so its presence certifies a
    // complete export and its hashes certify nothing touched the library
    // since.
    check_cancelled(cancelled)?;
    seal::write_seal(root, &lib, &pdb, anlz_sha256, spec.exported_at)?;
    check_cancelled(cancelled)?;
    std::fs::remove_file(incomplete).map_err(|e| RbError::Io(format!("complete export: {e}")))?;

    // 7. sweep macOS AppleDouble litter (._* sidecars appear alongside every
    // file macOS writes to FAT volumes; Pioneer players can mis-handle them).
    // Runs after the seal so the manifest's own ._ sidecar is caught too —
    // ._ files aren't sealed, so the sweep can't invalidate the manifest.
    // Best-effort — a sweep failure shouldn't fail an otherwise good export.
    let _ = crate::rbusb::health::clean_appledouble(root);

    Ok(StickManifest {
        exported: lib.tracks.len(),
        with_grid,
        renamed_for_anlz,
        errors,
    })
}

pub(super) fn check_cancelled(cancelled: &(dyn Fn() -> bool + Sync)) -> Result<(), RbError> {
    if cancelled() {
        Err(RbError::Cancelled)
    } else {
        Ok(())
    }
}
