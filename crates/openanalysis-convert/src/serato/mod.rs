//! Serato adapter: cues, grids and the track colour live inside each audio file, the track
//! list in `_Serato_/database V2` and the crates in `_Serato_/Subcrates`.
//!
//! **Read** (`--from serato`, input is a `_Serato_` folder or the folder holding it): the
//! database gives the tracks, each audio file gives its cues, loops and grid, the crates
//! give the playlists. Nothing is written.
//!
//! **Write** (`--to serato`, output is the root of an empty drive or folder) never edits a
//! file of the user's: it copies each audio file under the output, adds the Serato items to
//! the copy, proves the copy is the same audio with the same other tags, and only then
//! renames it into place. The database and crates are written last. See [`write_library`].
//!
//! Anything with no core home goes in the track's `ext` under [`EXT_KEY`].

mod db;
mod files;
mod payload;

use crate::probe::{Ctx, FileInfo, HeaderCase};
use crate::rekordbox::{is_full_date, key_text, parse_key, parse_year, year_text};
use crate::{ids, Adapter, Note, ReadOutcome, WriteOutcome};
use db::DbTrack;
use files::Items;
use openanalysis::{
    Analysis, Audio, Collection, Cue, CueKind, Document, Generator, Grid, GridMarker, Identity,
    Key, Metadata, Source, Tempo, Track,
};
use payload::{BeatGrid, Markers2};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const EXT_KEY: &str = "dev.openanalysis.serato";

pub struct Serato;

const PARTIAL: &str = ".oa-partial";
/// Serato's default colours for a cue and a loop, used when the document has none.
const DEFAULT_CUE: [u8; 3] = [0xcc, 0x00, 0x00];
const DEFAULT_LOOP: [u8; 3] = [0x27, 0xaa, 0xe1];

// ---- timeline -------------------------------------------------------------------------

/// How far Serato's clock runs from `gapless-v1` for a file, in milliseconds (Serato
/// position = spec position minus this).
///
/// UNMEASURED. These are Mixxx's `guessTimingOffsetMillis` numbers, which apply to MP3
/// only and are relative to CoreAudio, whose clock equals `gapless-v1` on every vector:
/// 12, 40 or 60 ms depending on the MP3 case Mixxx's `mp3guessenc` finds. The probe only
/// tells two MP3 cases apart, so the mapping here is a guess: a trusted LAME header is
/// Mixxx's case A (12 ms) and everything else its cases C and D (60 ms); case B (40 ms) is
/// never chosen. Every other container is 0. The Serato timing session in
/// `vectors/SERATO-TIMING.md` replaces all of it.
pub fn offset_ms(container: &str, case: HeaderCase) -> f64 {
    match (container, case) {
        ("mp3", HeaderCase::Mp3TrustedLame) => 12.0,
        ("mp3", _) => 60.0,
        _ => 0.0,
    }
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn to_gapless(serato_secs: f64, off: f64) -> f64 {
    round6(serato_secs - off / 1000.0)
}

fn from_gapless(spec_secs: f64, off: f64) -> f64 {
    spec_secs + off / 1000.0
}

fn ms_of(secs: f64) -> u32 {
    (secs * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32
}

fn source(version: &Option<String>) -> Source {
    Source {
        method: "import".into(),
        app: Some("serato".into()),
        app_version: version.clone(),
        at: None,
    }
}

// ---- dates ----------------------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - (m <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

fn date_from_epoch(secs: u32) -> String {
    let (y, m, d) = civil_from_days(secs as i64 / 86_400);
    format!("{y:04}-{m:02}-{d:02}T00:00:00Z")
}

fn epoch_from_date(s: &str) -> Option<u32> {
    let d = s.get(..10).filter(|d| is_full_date(d))?;
    let days = days_from_civil(
        d[..4].parse().ok()?,
        d[5..7].parse().ok()?,
        d[8..].parse().ok()?,
    );
    u32::try_from(days * 86_400).ok()
}

// ---- read -----------------------------------------------------------------------------

fn serato_dir(input: &Path) -> Result<PathBuf, String> {
    let dir = if input.file_name().is_some_and(|n| n == "_Serato_") {
        input.to_path_buf()
    } else {
        input.join("_Serato_")
    };
    if dir.join("database V2").is_file() {
        Ok(dir)
    } else {
        Err(format!(
            "{}: no _Serato_/database V2 here (pass the _Serato_ folder or the folder holding it)",
            input.display()
        ))
    }
}

fn block(ext: &Option<Map<String, Value>>) -> Option<&Map<String, Value>> {
    ext.as_ref()?.get(EXT_KEY)?.as_object()
}

fn bpm_text(b: f64) -> String {
    format!("{b:.2}")
}

struct Built {
    track: Track,
}

fn read_track(
    t: &DbTrack,
    root: &Path,
    ctx: &mut Ctx,
    issues: &mut Vec<Note>,
) -> Result<Built, Note> {
    let label = t
        .get("tsng")
        .map(String::from)
        .unwrap_or_else(|| t.path.clone());
    let skip = |why: String| Note {
        what: label.clone(),
        why,
    };
    let rooted = root.join(&t.path);
    let abs = Path::new("/").join(&t.path);
    let candidate = if rooted.is_file() || !abs.is_file() {
        rooted
    } else {
        abs
    };
    let info = ctx.info(&candidate).map_err(skip)?;
    let mut note = |why: String| {
        issues.push(Note {
            what: label.clone(),
            why,
        })
    };

    let items = if files::writable(info.container) {
        files::read_items(&info.path, info.container)
            .map_err(|e| skip(format!("unreadable tags: {e}")))?
    } else {
        Items::default()
    };
    let off = offset_ms(info.container, info.case);
    let version = items.analysis.as_deref().and_then(payload::parse_analysis);
    let src = source(&version);

    let mut m2 = Markers2::default();
    match (&items.markers2, &items.markers_) {
        (Some(raw), _) => match payload::parse_markers2(raw) {
            Ok(m) => m2 = m,
            Err(e) => note(format!("Serato Markers2 unreadable, cues dropped: {e}")),
        },
        (None, Some(raw)) => match payload::parse_markers_(raw) {
            Ok(m) => m2 = m,
            Err(e) => note(format!("Serato Markers_ unreadable, cues dropped: {e}")),
        },
        _ => {}
    }

    let mut cues: Vec<Cue> = Vec::new();
    let mut pads = HashSet::new();
    for c in &m2.cues {
        if c.index >= 8 || !pads.insert(c.index) {
            note(format!(
                "cue on pad {}: dropped (8 pads, one cue each)",
                c.index
            ));
            continue;
        }
        cues.push(Cue {
            kind: CueKind::Cue,
            time: to_gapless(c.ms as f64 / 1000.0, off).max(0.0),
            end: None,
            slot: Some(c.index as u32),
            role: None,
            name: (!c.name.is_empty()).then(|| c.name.clone()),
            color: Some(payload::hex(c.rgb)),
            source: Some(src.clone()),
            ext: None,
        });
    }
    for l in &m2.loops {
        if l.end <= l.start {
            note(format!("loop {} ends before it starts: dropped", l.index));
            continue;
        }
        let mut b = Map::new();
        b.insert("loop_index".into(), l.index.into());
        b.insert("locked".into(), l.locked.into());
        cues.push(Cue {
            kind: CueKind::Loop,
            time: to_gapless(l.start as f64 / 1000.0, off).max(0.0),
            end: Some(to_gapless(l.end as f64 / 1000.0, off).max(0.0)),
            slot: None,
            role: None,
            name: (!l.name.is_empty()).then(|| l.name.clone()),
            color: Some(payload::hex(l.rgb)),
            source: Some(src.clone()),
            ext: Some(Map::from_iter([(EXT_KEY.to_string(), Value::Object(b))])),
        });
    }
    cues.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.slot.cmp(&b.slot)));

    let grid = match items.beatgrid.as_deref().map(payload::parse_beatgrid) {
        Some(Ok(g)) => build_grid(&g, off, m2.bpm_lock, &src, &mut |s| note(s)),
        Some(Err(e)) => {
            note(format!("Serato BeatGrid unreadable, grid dropped: {e}"));
            None
        }
        None => None,
    };

    let mut raw = Map::new();
    let key = t.get("tkey").and_then(|k| {
        let parsed = parse_key(k);
        if parsed.as_deref().and_then(key_text).as_deref() != Some(k) {
            raw.insert("key".into(), k.into());
        }
        parsed
    });
    let year = t.get("tyer").and_then(|y| {
        let p = parse_year(y);
        if p.as_ref().and_then(year_text).as_deref() != Some(y) {
            raw.insert("year".into(), y.into());
        }
        p
    });
    let derived = grid
        .as_ref()
        .and_then(|g| openanalysis::grid::display_bpm(g, None))
        .map(bpm_text);
    let tempo = match (&grid, t.get("tbpm")) {
        (None, Some(s)) => match s.trim().parse::<f64>() {
            Ok(b) if (20.0..=999.0).contains(&b) => {
                if bpm_text(b) != s {
                    raw.insert("bpm".into(), s.into());
                }
                Some(Tempo {
                    bpm: b,
                    source: Some(src.clone()),
                })
            }
            _ => {
                raw.insert("bpm".into(), s.into());
                note(format!("tempo {s:?} is not 20-999: kept in ext only"));
                None
            }
        },
        (Some(_), Some(s)) => {
            if derived.as_deref() != Some(s) {
                raw.insert("bpm".into(), s.into());
            }
            None
        }
        _ => None,
    };

    let md = Metadata {
        title: t.get("tsng").map(String::from),
        artists: t.get("tart").map(|s| vec![s.to_string()]),
        album: t.get("talb").map(String::from),
        genres: t.get("tgen").map(|s| vec![s.to_string()]),
        label: t.get("tlbl").map(String::from),
        comment: t.get("tcom").map(String::from),
        year: year.as_ref().and_then(|y| y.0),
        release_date: year.and_then(|y| y.1),
        date_added: t.num("uadd").filter(|v| *v > 0).map(date_from_epoch),
        ..Default::default()
    };

    let mut b = Map::new();
    if let Some(c) = m2.color {
        b.insert("color".into(), payload::hex(c).into());
    }
    if let Some((bpm, gain, db)) = items.autotags.as_deref().and_then(payload::parse_autotags) {
        b.insert(
            "autotags".into(),
            serde_json::json!({"bpm": bpm, "autogain": gain, "gain": db}),
        );
    }
    if !m2.other.is_empty() {
        let list: Vec<Value> = m2
            .other
            .iter()
            .map(|(k, d)| serde_json::json!({"type": k, "data": payload::b64_encode(d)}))
            .collect();
        b.insert("markers2_other".into(), list.into());
    }
    if let Some(g) = t.get("tgrp") {
        b.insert("grouping".into(), g.into());
    }
    if !raw.is_empty() {
        b.insert("raw".into(), Value::Object(raw));
    }
    let has_analysis = grid.is_some() || tempo.is_some() || key.is_some();
    let track = Track {
        id: ids::new_id(),
        updated: None,
        identity: Identity {
            audio_sha256: info.audio_sha256.clone(),
            file_sha256: info.file_sha256.clone(),
            size_bytes: Some(info.size_bytes),
            chromaprint: None,
            isrc: None,
            musicbrainz_recording_id: None,
            path_hints: Some(vec![info.path.to_string_lossy().into_owned()]),
        },
        audio: Some(Audio {
            container: Some(info.container.into()),
            sample_rate: None,
            channels: None,
            duration: None,
            timeline: "gapless-v1".into(),
        }),
        metadata: Some(md),
        analysis: has_analysis.then(|| Analysis {
            grid,
            tempo,
            key: key.map(|k| Key {
                value: k,
                source: Some(src.clone()),
            }),
            ..Default::default()
        }),
        cues: (!cues.is_empty()).then_some(cues),
        ext: (!b.is_empty()).then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(b))])),
    };
    Ok(Built { track })
}

fn build_grid(
    g: &BeatGrid,
    off: f64,
    lock: Option<bool>,
    src: &Source,
    note: &mut dyn FnMut(String),
) -> Option<Grid> {
    let (lp, lbpm) = g.last?;
    if !(20.0..=999.0).contains(&(lbpm as f64)) {
        note(format!("grid dropped: tempo {lbpm} is outside 20-999"));
        return None;
    }
    let mut markers: Vec<GridMarker> = Vec::new();
    for (p, b) in &g.inner {
        markers.push(GridMarker {
            time: to_gapless(*p as f64, off),
            beats_to_next: Some((*b).max(1)),
            bpm: None,
            bar_beat: None,
            beats_per_bar: None,
        });
    }
    markers.push(GridMarker {
        time: to_gapless(lp as f64, off),
        beats_to_next: None,
        bpm: Some(round6(lbpm as f64)),
        bar_beat: None,
        beats_per_bar: None,
    });
    if markers.windows(2).any(|w| w[1].time <= w[0].time) {
        note("grid dropped: markers are not in increasing order".into());
        return None;
    }
    // Before t = 0 (spec section 4): move the first marker forward by whole beats.
    while markers[0].time < 0.0 {
        let next = markers.get(1).map(|m| m.time);
        let m0 = &mut markers[0];
        let step = match (m0.beats_to_next, next) {
            (Some(b), Some(t1)) => (t1 - m0.time) / b as f64,
            _ => 60.0 / m0.bpm.unwrap_or(120.0),
        };
        m0.time = round6(m0.time + step);
        if let Some(b) = m0.beats_to_next.as_mut() {
            *b -= 1;
            if *b == 0 {
                markers.remove(0);
            }
        }
    }
    Some(Grid {
        markers,
        beats_per_bar: None,
        locked: lock,
        source: Some(src.clone()),
    })
}

/// Crate files become a tree: `A%%B.crate` is B inside A.
#[derive(Default)]
struct Node {
    tracks: Option<Vec<String>>,
    children: BTreeMap<String, Node>,
}

fn to_collections(name: &str, n: Node) -> Collection {
    let id = ids::new_id();
    let own = n.tracks;
    if n.children.is_empty() {
        return Collection::Playlist {
            id,
            name: name.to_string(),
            tracks: own.unwrap_or_default(),
            ext: None,
        };
    }
    let mut children = Vec::new();
    if let Some(tracks) = own {
        children.push(Collection::Playlist {
            id: ids::new_id(),
            name: name.to_string(),
            tracks,
            ext: None,
        });
    }
    for (k, v) in n.children {
        children.push(to_collections(&k, v));
    }
    Collection::Folder {
        id,
        name: name.to_string(),
        children,
        ext: None,
    }
}

impl Adapter for Serato {
    fn name(&self) -> &'static str {
        "serato"
    }

    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
        let dir = serato_dir(input)?;
        let root = dir.parent().unwrap_or(Path::new("/")).to_path_buf();
        let bytes = fs::read(dir.join("database V2")).map_err(|e| format!("database V2: {e}"))?;
        let rows = db::parse_database(&bytes).map_err(|e| format!("database V2: {e}"))?;
        let mut tracks = Vec::new();
        let mut skipped = Vec::new();
        let mut issues = Vec::new();
        let mut by_path: HashMap<String, String> = HashMap::new();
        for row in &rows {
            match read_track(row, &root, ctx, &mut issues) {
                Ok(b) => {
                    by_path.insert(row.path.clone(), b.track.id.clone());
                    tracks.push(b.track);
                }
                Err(n) => skipped.push(n),
            }
        }

        let mut top = Node::default();
        let mut dropped = 0;
        let sub = dir.join("Subcrates");
        let mut names: Vec<String> = fs::read_dir(&sub)
            .map(|rd| {
                rd.filter_map(|e| e.ok()?.file_name().into_string().ok())
                    .filter(|n| n.ends_with(".crate") && !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort_by_key(|n| n.to_lowercase());
        for file in names {
            let bytes = fs::read(sub.join(&file)).map_err(|e| format!("{file}: {e}"))?;
            let paths = match db::parse_crate(&bytes) {
                Ok(p) => p,
                Err(e) => {
                    issues.push(Note {
                        what: format!("crate {file}"),
                        why: format!("unreadable, left out: {e}"),
                    });
                    continue;
                }
            };
            let mut ids = Vec::new();
            for p in paths {
                match by_path.get(&p) {
                    Some(id) => ids.push(id.clone()),
                    None => dropped += 1,
                }
            }
            let stem = file.trim_end_matches(".crate");
            let mut node = &mut top;
            for part in stem.split("%%") {
                node = node.children.entry(part.to_string()).or_default();
            }
            node.tracks = Some(ids);
        }
        if dropped > 0 {
            issues.push(Note {
                what: "crates".into(),
                why: format!("{dropped} entries point at skipped tracks: dropped"),
            });
        }
        if let Ok(rd) = fs::read_dir(dir.join("Smart Crates")) {
            for e in rd.flatten() {
                issues.push(Note {
                    what: format!("smart crate {}", e.file_name().to_string_lossy()),
                    why: "smart crates are saved searches, not track lists: skipped".into(),
                });
            }
        }
        let collections: Vec<Collection> = top
            .children
            .into_iter()
            .map(|(k, v)| to_collections(&k, v))
            .collect();
        let doc = Document {
            schema: None,
            format: "openanalysis".into(),
            version: "1.0".into(),
            generator: Some(Generator {
                name: "openanalysis-convert".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            created: None,
            tags: None,
            tracks,
            collections: (!collections.is_empty()).then_some(collections),
            ext: None,
        };
        Ok(ReadOutcome {
            doc,
            total: rows.len(),
            skipped,
            issues,
        })
    }

    fn write(&self, doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
        write_library(doc, output, ctx)
    }
}

// ---- write ----------------------------------------------------------------------------

/// What the document says about one track, as Serato items.
fn items_for(t: &Track, container: &str, case: HeaderCase) -> Items {
    let off = offset_ms(container, case);
    let tb = block(&t.ext);
    let mut m = Markers2::default();
    let mut free: Vec<u8> = (0..8).collect();
    let all = t.cues.as_deref().unwrap_or(&[]);
    // Cues with a pad keep it; the rest take the free pads in time order.
    let mut taken = HashSet::new();
    let mut slotted: Vec<(u8, &Cue)> = Vec::new();
    let mut loose: Vec<&Cue> = Vec::new();
    let mut sorted: Vec<&Cue> = all.iter().filter(|c| c.kind == CueKind::Cue).collect();
    sorted.sort_by(|a, b| a.time.total_cmp(&b.time));
    for c in sorted {
        match c.slot.filter(|s| *s < 8 && taken.insert(*s)) {
            Some(s) => slotted.push((s as u8, c)),
            None => loose.push(c),
        }
    }
    free.retain(|p| !taken.contains(&(*p as u32)));
    for (c, pad) in loose.into_iter().zip(free) {
        slotted.push((pad, c));
    }
    slotted.sort_by_key(|(p, _)| *p);
    for (pad, c) in slotted {
        m.cues.push(payload::Cue {
            index: pad,
            ms: ms_of(from_gapless(c.time, off)),
            rgb: c
                .color
                .as_deref()
                .and_then(payload::unhex)
                .unwrap_or(DEFAULT_CUE),
            name: c.name.clone().unwrap_or_default(),
        });
    }
    let mut used_idx = HashSet::new();
    let mut loops: Vec<(Option<u8>, &Cue)> = Vec::new();
    for c in all
        .iter()
        .filter(|c| c.kind == CueKind::Loop && c.end.is_some())
    {
        let idx = c
            .ext
            .as_ref()
            .and_then(|e| e.get(EXT_KEY))
            .and_then(|b| b.get("loop_index"))
            .and_then(Value::as_u64)
            .filter(|i| *i < payload::MARKERS_LOOPS as u64 && used_idx.insert(*i))
            .map(|i| i as u8);
        loops.push((idx, c));
    }
    let mut next = 0u8;
    for (idx, c) in loops {
        let index = match idx {
            Some(i) => i,
            None => {
                while used_idx.contains(&(next as u64)) {
                    next += 1;
                }
                used_idx.insert(next as u64);
                next
            }
        };
        if index as usize >= payload::MARKERS_LOOPS {
            continue;
        }
        let locked = c
            .ext
            .as_ref()
            .and_then(|e| e.get(EXT_KEY))
            .and_then(|b| b.get("locked"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        m.loops.push(payload::Loop {
            index,
            start: ms_of(from_gapless(c.time, off)),
            end: ms_of(from_gapless(c.end.unwrap_or(c.time), off)),
            rgb: c
                .color
                .as_deref()
                .and_then(payload::unhex)
                .unwrap_or(DEFAULT_LOOP),
            locked,
            name: c.name.clone().unwrap_or_default(),
        });
    }
    m.loops.sort_by_key(|l| l.index);
    m.color = tb
        .and_then(|b| b.get("color"))
        .and_then(Value::as_str)
        .and_then(payload::unhex);
    let grid = t.analysis.as_ref().and_then(|a| a.grid.as_ref());
    m.bpm_lock = grid.and_then(|g| g.locked);
    if let Some(list) = tb
        .and_then(|b| b.get("markers2_other"))
        .and_then(Value::as_array)
    {
        for e in list {
            let kind = e.get("type").and_then(Value::as_str);
            let data = e
                .get("data")
                .and_then(Value::as_str)
                .and_then(|d| payload::b64_decode(d).ok());
            if let (Some(k), Some(d)) = (kind, data) {
                m.other.push((k.to_string(), d));
            }
        }
    }
    let has_m2 = !(m.cues.is_empty()
        && m.loops.is_empty()
        && m.color.is_none()
        && m.bpm_lock.is_none()
        && m.other.is_empty());
    let has_m_ = !(m.cues.is_empty() && m.loops.is_empty() && m.color.is_none());
    let beatgrid = grid.and_then(|g| {
        let (last, rest) = g.markers.split_last()?;
        let mut inner = Vec::new();
        for mk in rest {
            inner.push((
                from_gapless(mk.time, off) as f32,
                mk.beats_to_next.unwrap_or(1),
            ));
        }
        Some(payload::encode_beatgrid(&BeatGrid {
            inner,
            last: Some((from_gapless(last.time, off) as f32, last.bpm? as f32)),
        }))
    });
    Items {
        markers2: has_m2.then(|| payload::encode_markers2(&m)),
        markers_: has_m_.then(|| payload::encode_markers_(&m)),
        beatgrid,
        autotags: None,
        analysis: None,
    }
}

/// The managed items a container can actually hold (FLAC has no `Markers_`).
fn holdable(container: &str, mut it: Items) -> Items {
    if container == "flac" {
        it.markers_ = None;
    }
    it
}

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
                "{} is not empty (found {n:?}): the Serato writer only writes to an empty folder or drive root, \
                 so it can never overwrite anything. Erase it or pick another",
                output.display()
            ));
        }
    }
    Ok(())
}

fn common_dir(paths: &[PathBuf]) -> PathBuf {
    let mut it = paths.iter().filter_map(|p| p.parent());
    let Some(first) = it.next() else {
        return PathBuf::new();
    };
    let mut common: Vec<_> = first.components().collect();
    for p in it {
        let c: Vec<_> = p.components().collect();
        let n = common.iter().zip(&c).take_while(|(a, b)| a == b).count();
        common.truncate(n);
    }
    common.iter().collect()
}

fn rel_string(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn name_of(t: &Track) -> String {
    t.metadata
        .as_ref()
        .and_then(|m| m.title.clone())
        .or_else(|| {
            t.identity
                .path_hints
                .as_ref()
                .and_then(|p| p.first().cloned())
        })
        .unwrap_or_else(|| t.id.clone())
}

fn sync_file(p: &Path) -> Result<(), String> {
    fs::File::open(p)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// Writes `bytes` to `path` through a temp name, then renames.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_file_name(format!(
        "{}{PARTIAL}",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    sync_file(&tmp)?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Copies one file, adds the Serato items to the copy, checks the copy and renames it into
/// place. Any failure removes the temp file and returns why.
///
/// An ID3v2.3 tag is first written as 2.3. If lofty cannot keep every other frame as it was
/// that way (a 2.4-only frame such as TDRC), the copy is made again with a 2.4 tag, which
/// keeps them all; the number of those is in `UPGRADED`.
fn copy_one(src: &FileInfo, dest: &Path, items: &Items) -> Result<(), String> {
    match copy_attempt(src, dest, items, true) {
        Err(e) if e.starts_with(TAGS_CHANGED) && matches!(src.container, "mp3" | "aiff") => {
            let r = copy_attempt(src, dest, items, false);
            if r.is_ok() {
                UPGRADED.fetch_add(1, Ordering::Relaxed);
            }
            r
        }
        r => r,
    }
}

const TAGS_CHANGED: &str = "a tag item other than Serato's changed";
static UPGRADED: AtomicUsize = AtomicUsize::new(0);

fn copy_attempt(
    src: &FileInfo,
    dest: &Path,
    items: &Items,
    keep_version: bool,
) -> Result<(), String> {
    let tmp = dest.with_file_name(format!(
        "{}{PARTIAL}",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    let r = (|| {
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::copy(&src.path, &tmp).map_err(|e| format!("copy to {}: {e}", tmp.display()))?;
        files::write_items(&tmp, src.container, items, keep_version)?;
        // (a) the copy is the same audio.
        let want = src
            .audio_sha256
            .as_deref()
            .ok_or("source has no audio hash")?;
        let got = openanalysis::hash::audio_sha256(&tmp).map_err(|e| e.to_string())?;
        if got != want {
            return Err(format!("audio_sha256 of the copy differs: {got} vs {want}"));
        }
        // (b) every tag item that is not one of the managed Serato items is unchanged.
        let (fa, fb) = (
            files::fingerprint(&src.path, src.container)?,
            files::fingerprint(&tmp, src.container)?,
        );
        if fa != fb {
            return Err(format!(
                "{TAGS_CHANGED} ({})",
                files::describe_diff(&fa, &fb)
            ));
        }
        // (c) reading the Serato items back gives what was meant to be written.
        let back = files::read_items(&tmp, src.container)?;
        let had = files::read_items(&src.path, src.container)?;
        let want_items = holdable(src.container, items.clone());
        if back.managed() != want_items.managed() {
            return Err("the Serato items read back differ from the ones written".into());
        }
        // Items the writer does not manage stay as the source had them.
        if back.autotags != had.autotags || back.analysis != had.analysis {
            return Err("an unmanaged Serato item changed".into());
        }
        sync_file(&tmp)?;
        fs::rename(&tmp, dest).map_err(|e| format!("rename to {}: {e}", dest.display()))
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn crate_file_name(parts: &[String]) -> String {
    let clean = |s: &String| s.replace(['/', ':'], "-");
    let joined: Vec<String> = parts.iter().map(clean).collect();
    format!("{}.crate", joined.join("%%"))
}

fn crates_of(
    cs: &[Collection],
    prefix: &[String],
    paths: &HashMap<&str, &str>,
    out: &mut Vec<(Vec<String>, Vec<String>)>,
) {
    for c in cs {
        match c {
            Collection::Playlist { name, tracks, .. } => {
                let mut p = prefix.to_vec();
                p.push(name.clone());
                let list = tracks
                    .iter()
                    .filter_map(|t| paths.get(t.as_str()).map(|s| s.to_string()))
                    .collect();
                out.push((p, list));
            }
            Collection::Folder { name, children, .. } => {
                let mut p = prefix.to_vec();
                p.push(name.clone());
                // A playlist named like its folder is the folder's own crate.
                let (own, rest): (Vec<&Collection>, Vec<&Collection>) = children
                    .iter()
                    .partition(|c| matches!(c, Collection::Playlist { name: n, .. } if n == name));
                for o in own {
                    if let Collection::Playlist { tracks, .. } = o {
                        let list = tracks
                            .iter()
                            .filter_map(|t| paths.get(t.as_str()).map(|s| s.to_string()))
                            .collect();
                        out.push((p.clone(), list));
                    }
                }
                let rest: Vec<Collection> = rest.into_iter().cloned().collect();
                crates_of(&rest, &p, paths, out);
            }
        }
    }
}

/// Copies-only write. `output` must be missing or empty (apart from what the OS adds).
///
/// 1. Every audio file is copied to `output`, under its own folder structure, to a
///    `.oa-partial` name; the Serato items are added to the copy; the copy is checked (same
///    `audio_sha256`, same other tags, the items read back as written); then it is renamed.
///    A file that fails is deleted, listed, and makes the run exit 1.
/// 2. After every audio file, `_Serato_/database V2` and the crates, each through a temp
///    name and a rename. A crash before that leaves no `_Serato_` folder.
///
/// The source is only ever opened for reading.
fn write_library(doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
    check_empty(output)?;
    let out_abs = fs::canonicalize(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let mut skipped = Vec::new();
    let mut plan: Vec<(usize, FileInfo)> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let skip = |why: String| Note {
            what: name_of(t),
            why,
        };
        let Some(p) = t.identity.path_hints.as_ref().and_then(|p| p.first()) else {
            skipped.push(skip("no audio path in identity.path_hints".into()));
            continue;
        };
        let info = match ctx.info(Path::new(p)) {
            Ok(i) => i,
            Err(why) => {
                skipped.push(skip(why));
                continue;
            }
        };
        if !files::writable(info.container) {
            skipped.push(skip(format!(
                "{} files are not written (Serato's data for them is undocumented or unverified)",
                info.container
            )));
            continue;
        }
        if info.audio_sha256.is_none() {
            skipped.push(skip("no audio hash for this file".into()));
            continue;
        }
        if let (Some(want), Some(got)) = (&t.identity.audio_sha256, &info.audio_sha256) {
            if want != got {
                skipped.push(skip(
                    "the audio file changed since the document was made".into(),
                ));
                continue;
            }
        }
        if fs::canonicalize(&info.path).is_ok_and(|c| c.starts_with(&out_abs)) {
            return Err(format!(
                "{} is inside the output folder: refusing to write over the source",
                info.path.display()
            ));
        }
        if !seen.insert(info.path.clone()) {
            skipped.push(skip("same file as an earlier track".into()));
            continue;
        }
        plan.push((i, info));
    }
    let srcs: Vec<PathBuf> = plan.iter().map(|(_, i)| i.path.clone()).collect();
    let base = common_dir(&srcs);

    let mut written = Vec::new();
    let mut rows: Vec<DbTrack> = Vec::new();
    let mut failures: Vec<Note> = Vec::new();
    let mut db_paths: HashMap<&str, String> = HashMap::new();
    for (i, info) in &plan {
        let t = &doc.tracks[*i];
        let rel = info
            .path
            .strip_prefix(&base)
            .map_err(|_| format!("{}: not under {}", info.path.display(), base.display()))?;
        let dest = output.join(rel);
        let items = items_for(t, info.container, info.case);
        match copy_one(info, &dest, &items) {
            Ok(()) => {
                let mut copy = info.clone();
                copy.path = dest;
                copy.size_bytes = fs::metadata(&copy.path).map_or(info.size_bytes, |m| m.len());
                let rel_s = rel_string(rel);
                rows.push(db_row(t, &copy, &rel_s));
                ctx.prime(&copy.path.clone(), copy);
                db_paths.insert(t.id.as_str(), rel_s);
                written.push(*i);
            }
            Err(why) => failures.push(Note {
                what: name_of(t),
                why,
            }),
        }
    }

    // Crates and the database, last.
    let sdir = output.join("_Serato_");
    let sub = sdir.join("Subcrates");
    fs::create_dir_all(&sub).map_err(|e| format!("{}: {e}", sub.display()))?;
    let mut crates = Vec::new();
    let paths: HashMap<&str, &str> = db_paths.iter().map(|(k, v)| (*k, v.as_str())).collect();
    crates_of(
        doc.collections.as_deref().unwrap_or(&[]),
        &[],
        &paths,
        &mut crates,
    );
    let mut used = HashSet::new();
    for (parts, list) in crates {
        let mut name = crate_file_name(&parts);
        let mut n = 2;
        while !used.insert(name.to_lowercase()) {
            name = crate_file_name(&[format!("{} {n}", parts.join(" - "))]);
            n += 1;
        }
        let refs: Vec<&str> = list.iter().map(String::as_str).collect();
        write_atomic(&sub.join(name), &db::write_crate(&refs))?;
    }
    write_atomic(&sdir.join("database V2"), &db::write_database(&rows))?;

    let up = UPGRADED.swap(0, Ordering::Relaxed);
    if up > 0 {
        eprintln!(
            "serato: {up} MP3/AIFF copies got an ID3v2.4 tag (the original is ID3v2.3 with 2.4-only frames that 2.3 cannot hold unchanged)"
        );
    }
    if !failures.is_empty() {
        let mut msg = format!(
            "{} of {} files failed the copy check and were not written (the other {} were):\n",
            failures.len(),
            plan.len(),
            written.len()
        );
        for f in failures.iter().take(10) {
            msg.push_str(&format!("  {}: {}\n", f.what, f.why));
        }
        return Err(msg);
    }
    Ok(WriteOutcome {
        written,
        skipped,
        approximated: Vec::new(),
    })
}

fn db_row(t: &Track, info: &FileInfo, rel: &str) -> DbTrack {
    let md = t.metadata.clone().unwrap_or_default();
    let tb = block(&t.ext);
    let raw = |k: &str| {
        tb.and_then(|b| b.get("raw"))
            .and_then(|r| r.get(k))
            .and_then(Value::as_str)
            .map(String::from)
    };
    let mut text: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            text.push((k.to_string(), v));
        }
    };
    let ttyp = match info.container {
        "aiff" => "aif",
        "mp4" => "m4a",
        c => c,
    };
    put("ttyp", Some(ttyp.to_string()));
    put("tsng", md.title.clone());
    put("tart", md.artists.as_ref().map(|a| a.join(", ")));
    put("talb", md.album.clone());
    put("tgen", md.genres.as_ref().map(|a| a.join(", ")));
    let grid_bpm = t
        .analysis
        .as_ref()
        .and_then(|a| a.grid.as_ref())
        .and_then(|g| openanalysis::grid::display_bpm(g, None));
    let bpm = raw("bpm").or_else(|| {
        grid_bpm
            .or(t
                .analysis
                .as_ref()
                .and_then(|a| a.tempo.as_ref())
                .map(|t| t.bpm))
            .map(bpm_text)
    });
    put("tbpm", bpm);
    put(
        "tkey",
        raw("key").or_else(|| {
            t.analysis
                .as_ref()
                .and_then(|a| a.key.as_ref())
                .and_then(|k| key_text(&k.value))
        }),
    );
    put("tcom", md.comment.clone());
    put(
        "tgrp",
        tb.and_then(|b| b.get("grouping"))
            .and_then(Value::as_str)
            .map(String::from),
    );
    put("tlbl", md.label.clone());
    put(
        "tyer",
        raw("year").or_else(|| year_text(&(md.year, md.release_date.clone()))),
    );
    let mut num = Vec::new();
    if let Some(s) = md.date_added.as_deref().and_then(epoch_from_date) {
        num.push(("uadd".to_string(), s));
    }
    num.push((
        "ufsb".to_string(),
        info.size_bytes.min(u32::MAX as u64) as u32,
    ));
    DbTrack {
        path: rel.to_string(),
        text,
        num,
    }
}
