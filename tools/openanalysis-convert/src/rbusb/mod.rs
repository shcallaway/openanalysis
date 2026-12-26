// Rust 1.98 added chunks_exact_to_as_chunks; unknown on older toolchains. The moved
// parsers keep their byte-exact form.
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]
//! Rekordbox USB adapter: the `PIONEER/` layout a CDJ or XDJ reads (`export.pdb`, the
//! `.DAT`/`.EXT`/`.2EX` analysis files, playlists and the audio files).
//!
//! **Write** (`--to rekordbox-usb <dir>`, the folder must be missing or empty, so nothing
//! can be overwritten): every audio file is copied under `Contents/`, the library goes to
//! `PIONEER/rekordbox/export.pdb` (plus the canonical `exportExt.pdb`), and every track gets
//! its ANLZ files under `PIONEER/USBANLZ/`. Translation only: the beat grid, cues and loops
//! are written as the document holds them, and nothing is detected and no audio is decoded.
//! Waveform sections are built from the track's stored detail waveform (spec section 10a,
//! when its `audio_sha256` matches the track's audio), or taken from the caller's bytes
//! ([`Ctx::waveform_override`], [`stick::StickTrack::waveforms`]), which win. With neither,
//! the stick has no waveforms and the loss report says so; see [`crate::waveform`] for what
//! packing approximates. The output is deterministic: the same document and audio give byte-identical files.
//!
//! **Read** (`--from rekordbox-usb <dir>`) turns a stick, whether made by this adapter or by
//! Rekordbox, into a document: metadata, key, tempo, beat grids, hot and memory cues, loops,
//! phrases and playlists. When the caller gives the reader a folder for waveform files
//! ([`Ctx::waveform_dir`], which `convert` sets for an `.oa.json` output), each track's PWV5
//! section (and the `.2EX` file's PWV7 3-band detail, when there is one) is stored as a detail
//! waveform there, as exact as the stick (5-bit height; the bands at 7 bits from PWV7, else
//! the 3-bit colour of PWV5).
//!
//! Mapping notes:
//! - Cues: pad slot 0-7 is hot cue A-H (the stick has eight); no slot is a memory cue.
//!   Fade and load roles have no home on a stick.
//! - Phrases are PSSI sections (UNVERIFIED on hardware). Labels map to the mid-mood
//!   vocabulary: `intro` 1, `verse` 2, `bridge` and `breakdown` 8, `chorus` and `drop` 9,
//!   `outro` 10, `build` 2. On read, mood 1 (high) uses Rekordbox's own names.
//! - Times are milliseconds on Rekordbox's clock, converted with the same offsets as the
//!   Rekordbox XML adapter (UNMEASURED, see `timing/REKORDBOX-TIMING.md`).

pub mod anlz;
pub mod error;
pub mod flac_seek;
pub mod health;
pub mod manifest;
pub mod pdb;
pub mod stick;

use crate::probe::{Ctx, FileInfo};
use crate::rekordbox::{
    build_grid, from_gapless, key_text, offset_samples, parse_date_added, parse_key, source,
    to_gapless, Row,
};
use crate::waveform;
use crate::{ids, Adapter, Note, ReadOutcome, WriteOutcome};
use anlz::{Beat, CUE_TYPE_LOOP, NO_LOOP};
use openanalysis::{
    Analysis, Audio, Collection, Cue, CueKind, Document, Generator, Identity, Key, Metadata,
    PhraseSegment, Phrases, Tempo, Track,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use stick::{PhraseAt, StickCue, StickPhrase, StickPlaylist, StickSpec, StickTrack};

pub struct RekordboxUsb;

const PDB_REL: &str = "PIONEER/rekordbox/export.pdb";
/// A stick has eight hot cue pads, A-H.
const PADS: u32 = 8;

fn label(t: &Track) -> String {
    let md = t.metadata.as_ref();
    let artist = md
        .and_then(|m| m.artists.as_ref())
        .map(|a| a.join(", "))
        .filter(|s| !s.is_empty());
    let title = md.and_then(|m| m.title.clone()).filter(|s| !s.is_empty());
    match (artist, title) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (None, Some(t)) => t,
        _ => t
            .identity
            .path_hints
            .as_ref()
            .and_then(|p| p.first().cloned())
            .unwrap_or_else(|| t.id.clone()),
    }
}

// ---- phrase labels ----------------------------------------------------------------------

/// PSSI kind (mid-mood vocabulary) for a phrase label.
fn kind_of(label: &str) -> u16 {
    match label {
        "intro" => 1,
        "bridge" | "breakdown" => 8,
        "chorus" | "drop" => 9,
        "outro" => 10,
        _ => 2,
    }
}

/// Label for a PSSI kind. Mood 1 is Rekordbox's "high" vocabulary, 2 and 3 share one.
fn label_of(mood: u16, kind: u16) -> &'static str {
    match (mood, kind) {
        (_, 1) => "intro",
        (1, 2) => "build",
        (1, 3) => "breakdown",
        (1, 5) => "chorus",
        (1, 6) => "outro",
        (1, _) => "verse",
        (_, 8) => "bridge",
        (_, 9) => "chorus",
        (_, 10) => "outro",
        _ => "verse",
    }
}

// ---- write ------------------------------------------------------------------------------

const OS_JUNK: [&str; 8] = [
    ".DS_Store",
    ".Spotlight-V100",
    ".Trashes",
    ".fseventsd",
    ".TemporaryItems",
    "System Volume Information",
    "$RECYCLE.BIN",
    ".VolumeIcon.icns",
];

fn check_empty(output: &Path) -> Result<(), String> {
    if !output.exists() {
        return fs::create_dir_all(output).map_err(|e| format!("{}: {e}", output.display()));
    }
    let rd = fs::read_dir(output).map_err(|e| format!("{}: {e}", output.display()))?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !OS_JUNK.contains(&n.as_str()) {
            return Err(format!(
                "{} is not empty (found {n:?}): the Rekordbox USB writer only writes to a new or \
                 empty folder, so it can never overwrite a library. Erase it or pick another",
                output.display()
            ));
        }
    }
    Ok(())
}

fn ms(secs: f64) -> u32 {
    stick::to_ms(secs)
}

/// One track of the document as the stick writer wants it, or why it cannot be written.
fn prepare(
    t: &Track,
    ctx: &mut Ctx,
    approx: &mut Vec<Note>,
) -> Result<(StickTrack, FileInfo), Note> {
    let what = label(t);
    let skip = |why: String| Note {
        what: what.clone(),
        why,
    };
    let path = t
        .identity
        .path_hints
        .as_ref()
        .and_then(|p| p.first())
        .ok_or_else(|| skip("no audio path in identity.path_hints".into()))?;
    let info = ctx.info(Path::new(path)).map_err(skip)?;
    let rate = t
        .audio
        .as_ref()
        .and_then(|a| a.sample_rate)
        .or(info.sample_rate)
        .unwrap_or(44100);
    let duration_secs = t.audio.as_ref().and_then(|a| a.duration).ok_or_else(|| {
        skip("no audio.duration in the document: the writer decodes no audio to measure it".into())
    })?;
    let offset_secs = f64::from(offset_samples(info.case)) / f64::from(rate);
    let md = t.metadata.clone().unwrap_or_default();
    let an = t.analysis.as_ref();
    let waveforms = if let Some(w) = ctx.waveform_override.get(&t.id) {
        Some(w.clone())
    } else {
        match waveform::read_stored(ctx.doc_dir.as_deref(), t) {
            Ok(Some(bytes)) => {
                approx.push(Note {
                    what: what.clone(),
                    why: "waveform sections packed from the stored detail waveform: heights \
                          5 bits, colours 3 bits per band, whiteness from the band peaks"
                        .into(),
                });
                Some(waveform::pack(&bytes))
            }
            Ok(None) => {
                approx.push(Note {
                    what: what.clone(),
                    why: "no waveform stored or supplied: written without waveforms, the deck shows none"
                        .into(),
                });
                None
            }
            Err(why) => {
                approx.push(Note {
                    what: what.clone(),
                    why: format!("{why}; written without waveforms, the deck shows none"),
                });
                None
            }
        }
    };
    let mut note = |why: &str| {
        approx.push(Note {
            what: what.clone(),
            why: why.to_string(),
        })
    };

    let mut cues = Vec::new();
    for c in t.cues.iter().flatten() {
        let hot_slot = match c.slot {
            Some(s) if s < PADS => Some(s + 1),
            Some(s) => {
                note(&format!(
                    "cue on pad {s}: a stick has {PADS} hot cue pads, dropped"
                ));
                continue;
            }
            None => None,
        };
        if hot_slot.is_none() && c.role.is_some() {
            note("fade or load cue: a stick has no place for it, dropped");
            continue;
        }
        let loop_end_ms = match (c.kind, c.end) {
            (CueKind::Loop, Some(e)) => Some(ms(from_gapless(e, info.case, rate))),
            _ => None,
        };
        cues.push(StickCue {
            hot_slot,
            position_ms: ms(from_gapless(c.time, info.case, rate)),
            loop_end_ms,
            name: c.name.clone().unwrap_or_default(),
            color: c.color.clone(),
        });
    }

    let grid = an.and_then(|a| a.grid.clone());
    if let Some(g) = &grid {
        let meters = std::iter::once(g.beats_per_bar.unwrap_or(4))
            .chain(g.markers.iter().filter_map(|m| m.beats_per_bar));
        if meters.into_iter().any(|m| m > 4) {
            note("bars of more than four beats: beat numbers fold to 1-4");
        }
    }
    let phrases = an
        .and_then(|a| a.phrases.as_ref())
        .map(|p| {
            p.segments
                .iter()
                .map(|s| StickPhrase {
                    at: PhraseAt::Time(s.time),
                    kind: kind_of(&s.label),
                })
                .collect()
        })
        .unwrap_or_default();
    let bpm = an
        .and_then(|a| a.tempo.as_ref())
        .map(|t| t.bpm)
        .or_else(|| {
            grid.as_ref()
                .and_then(|g| openanalysis::grid::display_bpm(g, None))
        });
    let first = |v: &Option<Vec<String>>| v.as_ref().map(|v| v.join(", ")).unwrap_or_default();
    let file_name = info
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "track".into());
    Ok((
        StickTrack {
            uuid: t.id.clone(),
            source_path: info.path.to_string_lossy().into_owned(),
            filename: file_name.clone(),
            title: md
                .title
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| file_name.clone()),
            artist: first(&md.artists),
            album: md.album.clone().unwrap_or_default(),
            genre: first(&md.genres),
            key: an
                .and_then(|a| a.key.as_ref())
                .and_then(|k| key_text(&k.value))
                .unwrap_or_default(),
            year: md.year.and_then(|y| u16::try_from(y).ok()).unwrap_or(0),
            track_number: md.track_number.unwrap_or(0),
            disc_number: md
                .disc_number
                .and_then(|d| u16::try_from(d).ok())
                .unwrap_or(0),
            comment: md.comment.clone().unwrap_or_default(),
            date_added: md
                .date_added
                .as_deref()
                .and_then(|d| d.get(..10))
                .map(String::from),
            bpm,
            bitrate_kbps: None,
            audio_sha256: info.audio_sha256.clone(),
            cues,
            grid,
            beats: Vec::new(),
            offset_secs,
            phrases,
            duration_secs,
            sample_rate: rate,
            waveforms,
        },
        info,
    ))
}

/// Collections as the flat, parent-indexed list the stick writer takes.
fn playlists(
    cs: &[Collection],
    parent: Option<usize>,
    known: &HashSet<&str>,
    out: &mut Vec<StickPlaylist>,
) {
    for c in cs {
        match c {
            Collection::Folder { name, children, .. } => {
                out.push(StickPlaylist {
                    name: name.clone(),
                    parent,
                    is_folder: true,
                    track_uuids: Vec::new(),
                });
                let me = out.len() - 1;
                playlists(children, Some(me), known, out);
            }
            Collection::Playlist { name, tracks, .. } => out.push(StickPlaylist {
                name: name.clone(),
                parent,
                is_folder: false,
                track_uuids: tracks
                    .iter()
                    .filter(|t| known.contains(t.as_str()))
                    .cloned()
                    .collect(),
            }),
            _ => {}
        }
    }
}

fn write_stick(doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
    check_empty(output)?;
    let root = fs::canonicalize(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let mut skipped = Vec::new();
    let mut approximated = Vec::new();
    let mut prepared: Vec<(usize, StickTrack, FileInfo)> = Vec::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        match prepare(t, ctx, &mut approximated) {
            Ok((st, info)) => {
                if Path::new(&st.source_path).starts_with(&root) {
                    skipped.push(Note {
                        what: label(t),
                        why: format!(
                            "{} is inside the output folder: refusing to write over the source",
                            st.source_path
                        ),
                    });
                } else {
                    prepared.push((i, st, info));
                }
            }
            Err(n) => skipped.push(n),
        }
    }
    // Two tracks that land on the same stick path would overwrite each other's audio.
    // FAT ignores case, so compare without it.
    let mut taken: HashSet<String> = HashSet::new();
    for (_, st, _) in &mut prepared {
        let key = |st: &StickTrack| stick::device_audio_path(st).to_lowercase();
        if !taken.insert(key(st)) {
            let (stem, ext) = match st.filename.rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (st.filename.clone(), String::new()),
            };
            let tag: String = st.uuid.chars().filter(|c| *c != '-').take(8).collect();
            st.filename = format!("{stem} [{tag}]{ext}");
            taken.insert(key(st));
        }
    }
    let mut tracks: Vec<StickTrack> = prepared.iter().map(|(_, st, _)| st.clone()).collect();
    stick::dedupe_anlz_dirs(&mut tracks);

    let known: HashSet<&str> = tracks.iter().map(|t| t.uuid.as_str()).collect();
    let mut lists = Vec::new();
    playlists(
        doc.collections.as_deref().unwrap_or(&[]),
        None,
        &known,
        &mut lists,
    );
    // Deterministic: the date comes from the data, never the clock.
    let date_added = doc
        .tracks
        .iter()
        .filter_map(|t| t.metadata.as_ref()?.date_added.as_deref())
        .filter_map(|d| d.get(..10))
        .max()
        .map(String::from)
        .or_else(|| {
            doc.created
                .as_deref()
                .and_then(|c| c.get(..10))
                .map(String::from)
        })
        .unwrap_or_else(|| "1970-01-01".into());
    let spec = StickSpec {
        device_root: root.to_string_lossy().into_owned(),
        playlists: lists,
        tracks: tracks.clone(),
        date_added,
        exported_at: Some(0),
        phrase_structure: true,
    };
    let manifest = stick::export_stick(&spec, |_| {}).map_err(|e| e.to_string())?;
    let failed: HashMap<&str, &str> = manifest
        .errors
        .iter()
        .map(|e| (e.uuid.as_str(), e.message.as_str()))
        .collect();
    let mut written = Vec::new();
    for ((i, _, info), st) in prepared.iter().zip(&tracks) {
        if let Some(why) = failed.get(st.uuid.as_str()) {
            skipped.push(Note {
                what: label(&doc.tracks[*i]),
                why: (*why).to_string(),
            });
            continue;
        }
        // The copy is byte-identical: reading the stick back needs no second hash.
        let dest = root.join(&stick::device_audio_path(st)[1..]);
        ctx.prime(
            &dest,
            FileInfo {
                path: dest.clone(),
                ..info.clone()
            },
        );
        written.push(*i);
    }
    Ok(WriteOutcome {
        written,
        skipped,
        approximated,
    })
}

// ---- read -------------------------------------------------------------------------------

fn text(d: &pdb::DString) -> Option<String> {
    let s = d.text.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn name_map<'a>(rows: impl Iterator<Item = (u32, &'a pdb::DString)>) -> HashMap<u32, String> {
    rows.filter_map(|(id, n)| Some((id, text(n)?))).collect()
}

fn sections(path: &Path) -> Option<Vec<anlz::Section>> {
    anlz::split_sections(&fs::read(path).ok()?).ok()
}

fn rgb_text(c: (u8, u8, u8)) -> Option<String> {
    (c != (0, 0, 0)).then(|| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2))
}

/// The grid rows of `beats`: a new row wherever the tempo changes or the bar count breaks.
fn grid_rows(beats: &[Beat]) -> Vec<Row> {
    let meter = if beats.iter().map(|b| b.beat_number).max() == Some(3) {
        3
    } else {
        4
    };
    let mut rows = Vec::new();
    let mut prev: Option<&Beat> = None;
    for b in beats {
        let continues =
            prev.is_some_and(|p| p.tempo == b.tempo && b.beat_number == p.beat_number % meter + 1);
        if !continues {
            rows.push(Row {
                inizio: f64::from(b.time_ms) / 1000.0,
                bpm: f64::from(b.tempo) / 100.0,
                meter: Some(u32::from(meter)),
                beat: u32::from(b.beat_number.max(1)),
            });
        }
        prev = Some(b);
    }
    rows
}

/// A cue as the file holds it: pad (0 = memory), type, time, loop end, name, colour.
type RawCue = (u32, u8, u32, u32, String, (u8, u8, u8));

struct Anlz {
    /// PWV5 entries (2 bytes per point), when the `.EXT` file has them.
    pwv5: Option<Vec<u8>>,
    /// PWV7 entries (3 bytes per point), when the `.2EX` file has them.
    pwv7: Option<Vec<u8>>,
    beats: Vec<Beat>,
    cues: Vec<RawCue>,
    phrases: Option<anlz::ParsedPssi>,
}

fn read_anlz(dat: &Path, ext: &Path, ex2: &Path, issues: &mut Vec<String>) -> Anlz {
    let mut out = Anlz {
        pwv5: None,
        pwv7: None,
        beats: Vec::new(),
        cues: Vec::new(),
        phrases: None,
    };
    let dat_sections = sections(dat);
    let ext_sections = sections(ext);
    if dat_sections.is_none() {
        issues.push(format!(
            "{} is missing or unreadable: no grid, no cues",
            dat.display()
        ));
    }
    for (magic, sec) in dat_sections.iter().flatten() {
        if magic == b"PQTZ" {
            match anlz::parse_pqtz(sec) {
                Ok(b) => out.beats = b,
                Err(e) => issues.push(format!("beat grid: {e}")),
            }
        }
    }
    // Extended cues (names, colours) when the EXT file has them, else the classic lists.
    let mut extended = false;
    for (magic, sec) in ext_sections.iter().flatten() {
        match magic {
            b"PCO2" => match anlz::parse_pco2(sec) {
                Ok((_, list)) => {
                    extended = true;
                    out.cues.extend(list.into_iter().map(|c| {
                        (
                            c.hot_cue,
                            c.cue_type,
                            c.time_ms,
                            c.loop_time_ms,
                            c.comment,
                            if c.hot_cue > 0 {
                                c.hot_cue_color_rgb
                            } else {
                                (0, 0, 0)
                            },
                        )
                    }));
                }
                Err(e) => issues.push(format!("extended cues: {e}")),
            },
            b"PWV5" => out.pwv5 = anlz::section_data(sec).map(<[u8]>::to_vec),
            b"PSSI" => match anlz::parse_pssi(sec) {
                Ok(p) => out.phrases = Some(p),
                Err(e) => issues.push(format!("phrases: {e}")),
            },
            _ => {}
        }
    }
    // The `.2EX` file is optional (older Rekordbox sticks have none).
    for (magic, sec) in sections(ex2).iter().flatten() {
        if magic == b"PWV7" {
            out.pwv7 = anlz::section_data(sec).map(<[u8]>::to_vec);
        }
    }
    if !extended {
        for (magic, sec) in dat_sections.iter().flatten() {
            if magic == b"PCOB" {
                match anlz::parse_pcob(sec) {
                    Ok((_, list)) => out.cues.extend(list.into_iter().map(|c| {
                        (
                            c.hot_cue,
                            c.cue_type,
                            c.time_ms,
                            c.loop_time_ms,
                            String::new(),
                            (0, 0, 0),
                        )
                    })),
                    Err(e) => issues.push(format!("cues: {e}")),
                }
            }
        }
    }
    out
}

fn read_track(
    root: &Path,
    row: &pdb::TrackRow,
    names: &Names,
    ctx: &mut Ctx,
    issues: &mut Vec<Note>,
) -> Result<Track, Note> {
    let title = text(&row.title);
    let what = title
        .clone()
        .or_else(|| text(&row.filename))
        .unwrap_or_else(|| format!("track {}", row.id));
    let skip = |why: String| Note {
        what: what.clone(),
        why,
    };
    let rel = row.file_path.text.trim_start_matches('/');
    if rel.is_empty() {
        return Err(skip("no audio path in the database".into()));
    }
    let audio_path = root.join(rel);
    let info = ctx.info(&audio_path).map_err(skip)?;
    let rate = if row.sample_rate > 0 {
        row.sample_rate
    } else {
        44100
    };

    let analyze = text(&row.analyze_path)
        .map(|p| root.join(p.trim_start_matches('/')))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| {
            root.join(&anlz::anlz_rel_dir_for(&row.file_path.text)[1..])
                .join("ANLZ0000.DAT")
        });
    let ext_path = analyze.with_extension("EXT");
    let mut problems = Vec::new();
    let ex2_path = analyze.with_extension("2EX");
    let a = read_anlz(&analyze, &ext_path, &ex2_path, &mut problems);
    for p in problems {
        issues.push(Note {
            what: what.clone(),
            why: p,
        });
    }

    let app = None;
    let secs = |ms: u32| to_gapless(f64::from(ms) / 1000.0, info.case, rate);
    let mut rows = grid_rows(&a.beats);
    let mut grid_issues = Vec::new();
    let grid = if rows.is_empty() {
        None
    } else {
        build_grid(&mut rows, info.case, rate, &app, &mut grid_issues)
    };
    for g in grid_issues {
        issues.push(Note {
            what: what.clone(),
            why: g,
        });
    }
    let tempo =
        (grid.is_none() && row.tempo > 0 && (2000..=99_900).contains(&row.tempo)).then(|| {
            let mut v = Tempo::new(f64::from(row.tempo) / 100.0);
            v.source = Some(source(&app));
            v
        });
    let key = names
        .keys
        .get(&row.key_id)
        .and_then(|k| parse_key(k))
        .map(|k| {
            let mut v = Key::new(k);
            v.source = Some(source(&app));
            v
        });

    let phrases = a.phrases.as_ref().and_then(|(mood, _, _, entries)| {
        let mut segs: Vec<PhraseSegment> = Vec::new();
        for (_, beat, kind) in entries {
            let Some(b) = a.beats.get(usize::from(*beat).wrapping_sub(1)) else {
                continue;
            };
            let time = secs(b.time_ms).max(0.0);
            if segs.last().is_none_or(|s| s.time < time) {
                segs.push(PhraseSegment::new(time, label_of(*mood, *kind).into()));
            }
        }
        (!segs.is_empty()).then(|| {
            let mut v = Phrases::new(segs);
            v.source = Some(source(&app));
            v
        })
    });

    let mut cues: Vec<Cue> = Vec::new();
    let mut slots = HashSet::new();
    let mut sorted = a.cues.clone();
    sorted.sort_by_key(|c| (c.2, c.0));
    for (hot, cue_type, time_ms, loop_ms, name, rgb) in sorted {
        let is_loop = cue_type == CUE_TYPE_LOOP && loop_ms != NO_LOOP;
        let time = secs(time_ms).max(0.0);
        let end = is_loop.then(|| secs(loop_ms));
        if end.is_some_and(|e| e <= time) {
            issues.push(Note {
                what: what.clone(),
                why: "loop that ends before it starts: dropped".into(),
            });
            continue;
        }
        let slot = (hot > 0).then(|| hot - 1);
        if let Some(s) = slot {
            if !slots.insert(s) {
                issues.push(Note {
                    what: what.clone(),
                    why: format!("second cue on pad {s}: dropped"),
                });
                continue;
            }
        }
        cues.push({
            let mut v = Cue::new(if is_loop { CueKind::Loop } else { CueKind::Cue }, time);
            v.end = end;
            v.slot = slot;
            v.name = (!name.is_empty()).then_some(name);
            v.color = rgb_text(rgb);
            v.source = Some(source(&app));
            v
        });
    }

    let md = {
        let mut v = Metadata::default();
        v.title = title;
        v.artists = names.artists.get(&row.artist_id).map(|a| vec![a.clone()]);
        v.album = names.albums.get(&row.album_id).cloned();
        v.genres = names.genres.get(&row.genre_id).map(|g| vec![g.clone()]);
        v.year = (row.year > 0).then_some(u32::from(row.year));
        v.track_number = (row.track_number > 0).then_some(row.track_number);
        v.disc_number = (row.disc_number > 0).then_some(u32::from(row.disc_number));
        v.comment = text(&row.comment);
        v.date_added = parse_date_added(&row.date_added.text);
        v.play_count = (row.play_count > 0).then_some(u64::from(row.play_count));
        v
    };
    let waveform_detail = match (&ctx.waveform_dir, &info.audio_sha256, &a.pwv5) {
        (Some(dir), Some(audio_sha), Some(pwv5)) if pwv5.len() >= 2 => {
            let bytes = waveform::unpack_detail(pwv5, a.pwv7.as_deref());
            let file_name = audio_path
                .file_name()
                .map_or_else(|| "audio".into(), |n| n.to_string_lossy().into_owned());
            match waveform::store(dir, &file_name, &bytes) {
                Ok(path) => Some(waveform::block(
                    path,
                    &bytes,
                    audio_sha.clone(),
                    source(&app),
                )),
                Err(e) => {
                    issues.push(Note {
                        what: what.clone(),
                        why: format!("waveform not stored: {e}"),
                    });
                    None
                }
            }
        }
        _ => None,
    };
    let has_analysis = grid.is_some()
        || tempo.is_some()
        || key.is_some()
        || phrases.is_some()
        || waveform_detail.is_some();
    Ok({
        let mut v = Track::new(ids::new_id(), {
            let mut v = Identity::default();
            v.audio_sha256 = info.audio_sha256.clone();
            v.file_sha256 = info.file_sha256.clone();
            v.size_bytes = Some(info.size_bytes);
            v.path_hints = Some(vec![audio_path.to_string_lossy().into_owned()]);
            v
        });
        v.audio = Some({
            let mut v = Audio::new("gapless-v1".into());
            v.container = Some(info.container.into());
            v.sample_rate = Some(rate);
            v
        });
        v.metadata = Some(md);
        v.analysis = has_analysis.then(|| {
            let mut v = Analysis::default();
            v.grid = grid;
            v.tempo = tempo;
            v.key = key;
            v.phrases = phrases;
            v.waveform_detail = waveform_detail;
            v
        });
        v.cues = (!cues.is_empty()).then_some(cues);
        v
    })
}

struct Names {
    artists: HashMap<u32, String>,
    albums: HashMap<u32, String>,
    genres: HashMap<u32, String>,
    keys: HashMap<u32, String>,
}

fn collections(
    lib: &pdb::ExportLibrary,
    by_pdb_id: &HashMap<u32, String>,
    dropped: &mut usize,
) -> Vec<Collection> {
    let mut children: BTreeMap<u32, Vec<&pdb::PlaylistTreeRow>> = BTreeMap::new();
    for r in &lib.playlist_tree {
        children.entry(r.parent_id).or_default().push(r);
    }
    for v in children.values_mut() {
        v.sort_by_key(|r| (r.sort_order, r.id));
    }
    let mut entries: BTreeMap<u32, Vec<&pdb::PlaylistEntryRow>> = BTreeMap::new();
    for e in &lib.playlist_entries {
        entries.entry(e.playlist_id).or_default().push(e);
    }
    for v in entries.values_mut() {
        v.sort_by_key(|e| e.entry_index);
    }
    #[allow(clippy::too_many_arguments)]
    fn walk(
        parent: u32,
        depth: usize,
        children: &BTreeMap<u32, Vec<&pdb::PlaylistTreeRow>>,
        entries: &BTreeMap<u32, Vec<&pdb::PlaylistEntryRow>>,
        by_pdb_id: &HashMap<u32, String>,
        dropped: &mut usize,
    ) -> Vec<Collection> {
        // A damaged tree must not recurse forever.
        if depth > 32 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for r in children.get(&parent).into_iter().flatten() {
            let name = r.name.text.clone();
            if r.is_folder {
                out.push(Collection::folder(
                    ids::new_id(),
                    name,
                    walk(r.id, depth + 1, children, entries, by_pdb_id, dropped),
                ));
            } else {
                let mut tracks = Vec::new();
                for e in entries.get(&r.id).into_iter().flatten() {
                    match by_pdb_id.get(&e.track_id) {
                        Some(id) => tracks.push(id.clone()),
                        None => *dropped += 1,
                    }
                }
                out.push(Collection::playlist(ids::new_id(), name, tracks));
            }
        }
        out
    }
    walk(0, 0, &children, &entries, by_pdb_id, dropped)
}

fn read_stick(input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
    let pdb_path = input.join(PDB_REL);
    let data = fs::read(&pdb_path).map_err(|e| {
        format!(
            "{}: {e} (not a Rekordbox USB layout: expected {PDB_REL} under the folder)",
            pdb_path.display()
        )
    })?;
    let lib =
        pdb::read::read_export_pdb(&data).map_err(|e| format!("{}: {e}", pdb_path.display()))?;
    let names = Names {
        artists: name_map(lib.artists.iter().map(|r| (r.id, &r.name))),
        albums: name_map(lib.albums.iter().map(|r| (r.id, &r.name))),
        genres: name_map(lib.genres.iter().map(|r| (r.id, &r.name))),
        keys: name_map(lib.keys.iter().map(|r| (r.id, &r.name))),
    };
    let mut tracks = Vec::new();
    let mut skipped = Vec::new();
    let mut issues = Vec::new();
    let mut by_pdb_id: HashMap<u32, String> = HashMap::new();
    for row in &lib.tracks {
        match read_track(input, row, &names, ctx, &mut issues) {
            Ok(t) => {
                by_pdb_id.insert(row.id, t.id.clone());
                tracks.push(t);
            }
            Err(n) => skipped.push(n),
        }
    }
    let mut dropped = 0;
    let cols = collections(&lib, &by_pdb_id, &mut dropped);
    if dropped > 0 {
        issues.push(Note {
            what: "playlists".into(),
            why: format!("{dropped} entries point at skipped tracks: dropped"),
        });
    }
    let has_waveforms = tracks.iter().any(|t| {
        t.analysis
            .as_ref()
            .is_some_and(|a| a.waveform_detail.is_some())
    });
    let doc = {
        let mut v = Document::new(
            "openanalysis".into(),
            if has_waveforms { "1.1" } else { "1.0" }.into(),
            tracks,
        );
        v.generator = Some({
            let mut v = Generator::new("openanalysis-convert".into());
            v.version = Some(env!("CARGO_PKG_VERSION").into());
            v
        });
        v.collections = (!cols.is_empty()).then_some(cols);
        v
    };
    Ok(ReadOutcome {
        doc,
        total: lib.tracks.len(),
        skipped,
        issues,
    })
}

impl Adapter for RekordboxUsb {
    fn name(&self) -> &'static str {
        "rekordbox-usb"
    }

    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
        read_stick(input, ctx)
    }

    fn write(&self, doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
        write_stick(doc, output, ctx)
    }
}
