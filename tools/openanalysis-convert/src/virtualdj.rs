//! VirtualDJ adapter (`database.xml`, plus the playlists in a VirtualDJ folder).
//!
//! Mapping: `Song/Tags` and `Song/Infos` to `metadata`, `Scan Bpm` (seconds per beat) and
//! `Scan Phase` (a beat position) to a one-marker grid, `Poi` `cue` and `loop` to cues and
//! loops (a loop's `Size` is in beats), `Scan Key` or `Tags Key` to the key. Playlists live in
//! `MyLists/*.vdjfolder` files next to `database.xml`, so a folder input reads them and a
//! folder output writes them; a plain `database.xml` file carries no playlists.
//!
//! What has no core home goes in the track's `ext` under [`EXT_KEY`]: the file path as
//! VirtualDJ stored it (`track_id`), the attributes this adapter does not map (`song`, `tags`,
//! `infos`, `scan`), `Poi` elements of other types (`pois`: automix points, remix, extra
//! beat grid anchors), other child elements (`others`) and the original text of values it
//! rewrites (`raw`, keyed `Tags.Year` and so on), so a VirtualDJ round trip keeps them.
//!
//! VirtualDJ rejects a `database.xml` written with LF line endings as corrupt (measured by
//! Surco, see `tools/openanalysis-convert/timing/RESULTS.md`), so every file this adapter writes uses CRLF, except the
//! `order` files, which VirtualDJ writes with LF.

use crate::probe::{Ctx, FileInfo, HeaderCase};
use crate::rekordbox::{
    esc, key_text, pair_text, parse_key, parse_pair, parse_year, pick, round, xml_char_ok,
    year_text, Attrs,
};
use crate::{ids, Adapter, Note, ReadOutcome, WriteOutcome};
use openanalysis::{
    Analysis, Audio, Collection, Cue, CueKind, Document, Generator, Grid, GridMarker, Identity,
    Key, Metadata, Source, Tempo, Track,
};
use roxmltree::Node;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const EXT_KEY: &str = "dev.openanalysis.virtualdj";

pub struct VirtualDj;

const NL: &str = "\r\n";

// ---- timeline -------------------------------------------------------------------------

/// VirtualDJ seconds to `gapless-v1` seconds.
///
/// UNMEASURED. Surco's published measurements (https://github.com/surco-app/surco,
/// `docs/virtualdj-medidas.md`) found VirtualDJ's positions on the same clock for MP3, FLAC,
/// WAV, AIFF and AAC/M4A files, so this is the identity. Nobody has checked it against
/// the OpenAnalysis click vectors yet (`tools/openanalysis-convert/timing/VIRTUALDJ-TIMING.md`).
pub fn to_gapless(vdj: f64, _case: HeaderCase, _rate: u32) -> f64 {
    round(vdj, 6)
}

/// `gapless-v1` seconds to VirtualDJ seconds. UNMEASURED, see [`to_gapless`].
pub fn from_gapless(spec: f64, _case: HeaderCase, _rate: u32) -> f64 {
    spec
}

// ---- value parsers and canonical spellings --------------------------------------------

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// `Scan Bpm` is seconds per beat; the result is beats per minute (20-999).
fn parse_period(s: &str) -> Option<f64> {
    num(s)
        .filter(|p| *p > 0.0)
        .map(|p| 60.0 / p)
        .filter(|b| (20.0..=999.0).contains(b))
}

fn period_text(bpm: &f64) -> Option<String> {
    // Twelve decimals, never fewer than six: a single tempo comes back exactly.
    let s = format!("{:.12}", 60.0 / bpm);
    let t = s.trim_end_matches('0');
    let keep = t.find('.').map_or(t.len(), |d| d + 7);
    Some(if t.len() < keep {
        s[..keep].to_string()
    } else {
        t.to_string()
    })
}

/// The first beat at or after 0 of the grid through `anchor` (a beat position, any beat).
fn first_beat(anchor: f64, period: f64) -> f64 {
    let t = round(anchor - (anchor / period).floor() * period, 6);
    if t >= period {
        0.0
    } else {
        t
    }
}

fn parse_stars(s: &str) -> Option<Option<u8>> {
    let v: u8 = s.trim().parse().ok().filter(|v| *v <= 5)?;
    Some((v > 0).then_some(v))
}

fn stars_text(r: &Option<u8>) -> Option<String> {
    r.map(|v| v.to_string())
}

/// `Color` is `0xAARRGGBB` as a decimal number (VirtualDJ writes alpha `FF`).
fn parse_argb(s: &str) -> Option<String> {
    let n: u32 = s.trim().parse().ok()?;
    Some(format!("#{:06x}", n & 0x00FF_FFFF))
}

fn argb_text(c: &str) -> Option<String> {
    let v = u32::from_str_radix(c.trim_start_matches('#'), 16).ok()?;
    Some((0xFF00_0000 | v).to_string())
}

fn unix_text(secs: &str) -> Option<String> {
    ids::unix_of(secs).map(|v| v.to_string())
}

fn parse_unix(s: &str) -> Option<String> {
    s.trim()
        .parse::<i64>()
        .ok()
        .filter(|v| *v > 0)
        .map(ids::rfc3339)
}

/// A float with at most six decimals and at least one: `4.0`, `0.447778`.
fn float_text(v: f64) -> String {
    let s = format!("{v:.6}");
    let t = s.trim_end_matches('0');
    if t.ends_with('.') {
        format!("{t}0")
    } else {
        t.to_string()
    }
}

/// The file path as a path on this machine. `C:\Music\a.mp3` becomes `C:/Music/a.mp3`, so
/// `--audio-dir` can find it by file name.
fn local_path(stored: &str) -> PathBuf {
    let b = stored.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    PathBuf::from(if drive {
        stored.replace('\\', "/")
    } else {
        stored.to_string()
    })
}

fn source(app_version: &Option<String>) -> Source {
    Source {
        method: "import".into(),
        app: Some("virtualdj".into()),
        app_version: app_version.clone(),
        at: None,
    }
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(name))
}

fn attrs_of(n: Node) -> Map<String, Value> {
    n.attributes()
        .map(|a| (a.name().to_string(), a.value().into()))
        .collect()
}

fn label(n: Node) -> String {
    let t = child(n, "Tags");
    let get = |k: &str| {
        t.and_then(|t| t.attribute(k))
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    match (get("Author"), get("Title")) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (None, Some(t)) => t,
        _ => n.attribute("FilePath").unwrap_or("(unnamed song)").into(),
    }
}

// ---- read -----------------------------------------------------------------------------

/// Adds `attrs` to `out` under `key`, if there are any.
fn put_map(out: &mut Map<String, Value>, key: &str, m: Map<String, Value>) {
    if !m.is_empty() {
        out.insert(key.into(), Value::Object(m));
    }
}

/// Attributes of `Tags`, `Infos` and `Scan` that this adapter maps: when one cannot be read
/// it stays in `ext` and is listed.
const MAPPED: [(&str, &str); 11] = [
    ("Tags", "Year"),
    ("Tags", "TrackNumber"),
    ("Tags", "Stars"),
    ("Tags", "Key"),
    ("Infos", "PlayCount"),
    ("Infos", "FirstSeen"),
    ("Scan", "Bpm"),
    ("Scan", "Key"),
    ("Poi", "Pos"),
    ("Poi", "Size"),
    ("Poi", "Color"),
];

struct Read {
    cue: Cue,
    attrs: Map<String, Value>,
}

fn read_poi(
    c: Node,
    is_loop: bool,
    period: Option<f64>,
    case: HeaderCase,
    rate: u32,
    app: &Option<String>,
) -> Result<Read, String> {
    let attrs = attrs_of(c);
    let pos_raw = c.attribute("Pos").ok_or("Poi without Pos")?;
    let pos = num(pos_raw).ok_or_else(|| format!("Poi Pos {pos_raw:?} is not a number"))?;
    let mut a = Attrs::new(c);
    a.used.insert("Pos");
    a.used.insert("Type");
    let spec = to_gapless(pos, case, rate);
    let time = if spec < 0.0 {
        a.raw.insert("Pos".into(), pos_raw.into());
        0.0
    } else {
        spec
    };
    let name = a.text("Name");
    let n = a.get(
        "Num",
        |s| s.trim().parse::<i64>().ok(),
        |n| (is_loop || *n >= 1).then(|| n.to_string()),
    );
    let color = a.get("Color", parse_argb, |c| argb_text(c));
    let (kind, end) = if is_loop {
        let size = a
            .get(
                "Size",
                |s| num(s).filter(|v| *v > 0.0),
                |v| Some(float_text(*v)),
            )
            .ok_or("loop without a usable Size")?;
        let p = period.ok_or("loop on a track without a tempo (Size is in beats)")?;
        let end = round(spec + size * p, 6);
        if end <= time {
            return Err("loop that ends before it starts".into());
        }
        (CueKind::Loop, Some(end))
    } else {
        (CueKind::Cue, None)
    };
    let (extra, raw) = a.finish();
    let mut ext = Map::new();
    put_map(&mut ext, "attrs", extra);
    put_map(&mut ext, "raw", raw);
    Ok(Read {
        cue: Cue {
            kind,
            time,
            end,
            slot: n.filter(|n| *n >= 1).map(|n| (n - 1) as u32),
            role: None,
            name,
            color,
            source: Some(source(app)),
            ext: (!ext.is_empty())
                .then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(ext))])),
        },
        attrs,
    })
}

fn read_track(
    n: Node,
    empty: Node,
    ctx: &mut Ctx,
    app: &Option<String>,
    issues: &mut Vec<Note>,
) -> Result<(Track, String), Note> {
    let skip = |why: String| Note {
        what: label(n),
        why,
    };
    let fp = n
        .attribute("FilePath")
        .filter(|l| !l.is_empty())
        .ok_or_else(|| skip("no FilePath".into()))?;
    if fp.contains("://") {
        return Err(skip(
            "not a file on disk (streaming or virtual track)".into(),
        ));
    }
    let path = local_path(fp);
    let info = ctx.info(&path).map_err(skip)?;
    let sr = 44100;
    let mut note = |what: String| {
        issues.push(Note {
            what: label(n),
            why: what,
        })
    };

    let mut song = Attrs::new(n);
    song.used.insert("FilePath");
    song.used.insert("FileSize");
    let mut tg = Attrs::new(child(n, "Tags").unwrap_or(empty));
    let mut inf = Attrs::new(child(n, "Infos").unwrap_or(empty));
    let mut sc = Attrs::new(child(n, "Scan").unwrap_or(empty));

    let artist = tg.text("Author");
    let genre = tg.text("Genre");
    let tn = tg.get("TrackNumber", parse_pair, pair_text);
    let year = tg.get("Year", parse_year, year_text);
    let rating = tg.get("Stars", parse_stars, stars_text).flatten();
    let comment = child(n, "Comment")
        .and_then(|c| c.text())
        .filter(|s| !s.is_empty())
        .map(String::from);
    let md = Metadata {
        title: tg.text("Title"),
        artists: artist.map(|s| vec![s]),
        album: tg.text("Album"),
        genres: genre.map(|s| vec![s]),
        label: tg.text("Label"),
        year: year.as_ref().and_then(|y| y.0),
        release_date: year.and_then(|y| y.1),
        track_number: tn.and_then(|p| p.0),
        track_total: tn.and_then(|p| p.1),
        comment,
        rating,
        date_added: inf.get("FirstSeen", parse_unix, |s| unix_text(s)),
        play_count: inf.get(
            "PlayCount",
            |s| s.trim().parse::<u64>().ok(),
            |v| Some(v.to_string()),
        ),
        ..Default::default()
    };
    let key_tags = tg.get("Key", parse_key, |k| key_text(k));
    let key_from_tags = key_tags.is_some();
    let key = key_tags.or_else(|| sc.get("Key", parse_key, |k| key_text(k)));

    // Grid: `Scan Bpm` is the tempo, `Scan Phase` (else the first `Poi beatgrid`) a beat.
    let bpm = sc.get("Bpm", parse_period, period_text);
    let period = bpm.map(|b| 60.0 / b);
    let mut grid_poi: Option<(usize, f64, String)> = None;
    let mut pois: Vec<Node> = Vec::new();
    let mut others: Vec<Value> = Vec::new();
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "Tags" | "Infos" | "Scan" | "Comment" => {}
            "Poi" => pois.push(c),
            other => {
                let mut m = attrs_of(c);
                if let Some(t) = c.text().filter(|t| !t.trim().is_empty()) {
                    m.insert("#text".into(), t.into());
                }
                m.insert("#name".into(), other.into());
                others.push(Value::Object(m));
            }
        }
    }
    for (i, c) in pois.iter().enumerate() {
        if c.attribute("Type").map(str::to_ascii_lowercase).as_deref() == Some("beatgrid") {
            if let Some(raw) = c.attribute("Pos") {
                if let Some(p) = num(raw).filter(|p| *p >= 0.0) {
                    if grid_poi.as_ref().is_none_or(|g| p < g.1) {
                        grid_poi = Some((i, p, raw.to_string()));
                    }
                }
            }
        }
    }
    let phase = sc
        .node
        .attribute("Phase")
        .and_then(|raw| Some((raw, num(raw).filter(|p| *p >= 0.0)?)));
    let (anchor, anchor_raw, anchor_poi) = match (phase, &grid_poi) {
        (Some((raw, v)), _) => (Some(v), Some(raw.to_string()), None),
        (None, Some((i, v, raw))) => (Some(*v), Some(raw.clone()), Some(*i)),
        _ => (None, None, None),
    };
    let mut raw_out = Map::new();
    let mut grid = None;
    let mut tempo = None;
    match (bpm, period, anchor) {
        (Some(b), Some(p), Some(a)) => {
            let t0 = first_beat(to_gapless(a, info.case, sr), p);
            let canon = format!("{:.6}", from_gapless(t0, info.case, sr));
            if anchor_raw.as_deref() != Some(canon.as_str()) {
                let k = if anchor_poi.is_some() {
                    "Poi.beatgrid"
                } else {
                    "Scan.Phase"
                };
                raw_out.insert(k.into(), anchor_raw.clone().unwrap_or_default().into());
            }
            if anchor_poi.is_none() {
                sc.used.insert("Phase");
            }
            grid = Some(Grid {
                markers: vec![GridMarker {
                    time: t0,
                    beats_to_next: None,
                    bpm: Some(b),
                    bar_beat: None,
                    beats_per_bar: None,
                }],
                beats_per_bar: None,
                locked: None,
                source: Some(source(app)),
            });
        }
        (Some(b), _, None) => {
            tempo = Some(Tempo {
                bpm: b,
                source: Some(source(app)),
            })
        }
        _ => {}
    }

    // Poi: cues and loops are mapped, a used beat grid anchor is consumed, the rest is kept.
    let mut unmapped: Vec<Value> = Vec::new();
    let mut cues: Vec<Read> = Vec::new();
    for (i, c) in pois.iter().enumerate() {
        let ty = c
            .attribute("Type")
            .map(|t| t.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "cue".into());
        match ty.as_str() {
            "beatgrid" if grid.is_some() && anchor_poi == Some(i) => {}
            "cue" | "loop" => match read_poi(*c, ty == "loop", period, info.case, sr, app) {
                Ok(r) => cues.push(r),
                Err(why) => {
                    note(format!("Poi {ty}: {why}: kept in ext only"));
                    unmapped.push(Value::Object(attrs_of(*c)));
                }
            },
            _ => unmapped.push(Value::Object(attrs_of(*c))),
        }
    }
    cues.sort_by(|x, y| {
        x.cue
            .time
            .total_cmp(&y.cue.time)
            .then(x.cue.slot.cmp(&y.cue.slot))
    });
    let mut slots = HashSet::new();
    let mut kept: Vec<Cue> = Vec::new();
    for r in cues {
        if let Some(s) = r.cue.slot {
            if !slots.insert(s) {
                note(format!("second cue on pad {}: kept in ext only", s + 1));
                unmapped.push(Value::Object(r.attrs));
                continue;
            }
        }
        kept.push(r.cue);
    }

    let (song_extra, _) = song.finish();
    let (tags_extra, tags_raw) = tg.finish();
    let (infos_extra, infos_raw) = inf.finish();
    let (mut scan_extra, scan_raw) = sc.finish();
    // A mapped attribute that could not be read stays in ext: say so.
    for (el, extra) in [
        ("Tags", &tags_extra),
        ("Infos", &infos_extra),
        ("Scan", &scan_extra),
    ] {
        for (k, v) in extra {
            // A Scan Bpm of 0 is VirtualDJ's "no tempo", not a junk value.
            let no_tempo = el == "Scan" && k == "Bpm" && v.as_str().and_then(num) == Some(0.0);
            if MAPPED.contains(&(el, k.as_str()))
                && !(el == "Scan" && k == "Key" && key_from_tags)
                && !no_tempo
            {
                note(format!(
                    "{el} {k} {:?} is not a usable value: kept in ext only",
                    v.as_str().unwrap_or("")
                ));
            }
        }
    }
    if period.is_none() && anchor.is_some() {
        scan_extra
            .entry("Phase")
            .or_insert_with(|| anchor_raw.clone().into());
    }
    for (prefix, m) in [("Tags", tags_raw), ("Infos", infos_raw), ("Scan", scan_raw)] {
        for (k, v) in m {
            raw_out.insert(format!("{prefix}.{k}"), v);
        }
    }

    let mut block = Map::new();
    block.insert("track_id".into(), fp.into());
    put_map(&mut block, "song", song_extra);
    put_map(&mut block, "tags", tags_extra);
    put_map(&mut block, "infos", infos_extra);
    put_map(&mut block, "scan", scan_extra);
    put_map(&mut block, "raw", raw_out);
    if !unmapped.is_empty() {
        block.insert("pois".into(), Value::Array(unmapped));
    }
    if !others.is_empty() {
        block.insert("others".into(), Value::Array(others));
    }
    if key.is_some() && key_from_tags {
        block.insert("key_from".into(), "tags".into());
    }
    if anchor_poi.is_some() && grid.is_some() {
        block.insert("grid_from".into(), "poi".into());
    }
    let has_analysis = grid.is_some() || tempo.is_some() || key.is_some();
    let t = Track {
        id: ids::new_id(),
        updated: None,
        identity: Identity {
            audio_sha256: info.audio_sha256.clone(),
            file_sha256: info.file_sha256.clone(),
            size_bytes: Some(info.size_bytes),
            chromaprint: None,
            isrc: None,
            musicbrainz_recording_id: None,
            path_hints: Some(vec![path.to_string_lossy().into_owned()]),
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
                source: Some(source(app)),
            }),
            ..Default::default()
        }),
        cues: (!kept.is_empty()).then_some(kept),
        ext: Some(Map::from_iter([(
            EXT_KEY.to_string(),
            Value::Object(block),
        )])),
    };
    Ok((t, fp.to_string()))
}

/// Track ids by the path VirtualDJ stored: exactly, then case-insensitively.
struct Lookup {
    exact: HashMap<String, String>,
    lower: HashMap<String, String>,
}

impl Lookup {
    fn find(&self, path: &str) -> Option<&String> {
        self.exact
            .get(path)
            .or_else(|| self.lower.get(&path.to_lowercase()))
    }
}

fn read_text(path: &Path) -> Result<(String, usize), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    // XML 1.0 has no room for most C0 control characters; drop only those (C1 controls such
    // as the mojibake in real tags are legal XML and stay).
    let clean: String = text.chars().filter(|c| xml_char_ok(*c)).collect();
    let removed = text.chars().count() - clean.chars().count();
    Ok((clean, removed))
}

fn folder_attrs(root: Node) -> Option<Map<String, Value>> {
    // `noDuplicates="no"` is what this adapter writes by default: not worth keeping.
    let mut a = attrs_of(root);
    if a.get("noDuplicates").and_then(Value::as_str) == Some("no") {
        a.remove("noDuplicates");
    }
    (!a.is_empty()).then(|| {
        Map::from_iter([(
            EXT_KEY.to_string(),
            Value::Object(Map::from_iter([("attrs".to_string(), Value::Object(a))])),
        )])
    })
}

/// One `.vdjfolder` file: its songs in `idx` order, as track ids.
fn read_vdjfolder(
    file: &Path,
    lookup: &Lookup,
    dropped: &mut usize,
    notes: &mut Vec<Note>,
) -> (Vec<String>, Option<Map<String, Value>>) {
    let what = file.display().to_string();
    let Ok((text, _)) = read_text(file) else {
        notes.push(Note {
            what,
            why: "cannot be read: left out".into(),
        });
        return (Vec::new(), None);
    };
    let Ok(xml) = roxmltree::Document::parse(&text) else {
        notes.push(Note {
            what,
            why: "is not valid XML: left out".into(),
        });
        return (Vec::new(), None);
    };
    let root = xml.root_element();
    if !root.has_tag_name("VirtualFolder") {
        notes.push(Note {
            what,
            why: format!(
                "root element is <{}>, not <VirtualFolder>: left out",
                root.tag_name().name()
            ),
        });
        return (Vec::new(), None);
    }
    let mut songs: Vec<(i64, usize, &str)> = Vec::new();
    for (i, s) in root
        .children()
        .filter(|c| c.has_tag_name("song"))
        .enumerate()
    {
        if let Some(p) = s.attribute("path") {
            let idx = s
                .attribute("idx")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(i64::MAX);
            songs.push((idx, i, p));
        }
    }
    songs.sort();
    let mut ids = Vec::new();
    for (_, _, p) in songs {
        match lookup.find(p) {
            Some(id) => ids.push(id.clone()),
            None => *dropped += 1,
        }
    }
    if root.children().any(|c| c.has_tag_name("filter")) {
        notes.push(Note {
            what: file.display().to_string(),
            why: "is a smart folder (filter): its rule is not read".into(),
        });
    }
    (ids, folder_attrs(root))
}

fn read_list_dir(
    dir: &Path,
    lookup: &Lookup,
    dropped: &mut usize,
    notes: &mut Vec<Note>,
) -> Vec<Collection> {
    // stem -> (has a .vdjfolder file, has a .subfolders directory)
    let mut stems: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(s) = name.strip_suffix(".vdjfolder") {
            stems.entry(s.to_string()).or_default().0 = true;
        } else if let Some(s) = name.strip_suffix(".subfolders") {
            if e.path().is_dir() {
                stems.entry(s.to_string()).or_default().1 = true;
            }
        }
    }
    let mut order: Vec<String> = Vec::new();
    if let Ok((t, _)) = read_text(&dir.join("order")) {
        for l in t.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let l = l.strip_suffix(".vdjfolder").unwrap_or(l).to_string();
            if stems.contains_key(&l) && !order.contains(&l) {
                order.push(l);
            }
        }
    }
    for s in stems.keys() {
        if !order.contains(s) {
            order.push(s.clone());
        }
    }
    let mut out = Vec::new();
    for name in order {
        let (has_file, has_sub) = stems[&name];
        let (tracks, ext) = if has_file {
            read_vdjfolder(
                &dir.join(format!("{name}.vdjfolder")),
                lookup,
                dropped,
                notes,
            )
        } else {
            (Vec::new(), None)
        };
        let id = ids::new_id();
        if has_sub {
            let children = read_list_dir(
                &dir.join(format!("{name}.subfolders")),
                lookup,
                dropped,
                notes,
            );
            out.push(Collection::Folder {
                id,
                name,
                children,
                ext,
            });
        } else {
            out.push(Collection::Playlist {
                id,
                name,
                tracks,
                ext,
            });
        }
    }
    out
}

impl Adapter for VirtualDj {
    fn name(&self) -> &'static str {
        "virtualdj"
    }

    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
        let (db, home) = if input.is_dir() {
            (input.join("database.xml"), Some(input))
        } else {
            (input.to_path_buf(), None)
        };
        let (text, removed) = read_text(&db)?;
        let xml = roxmltree::Document::parse(&text)
            .map_err(|e| format!("{}: not valid XML: {e}", db.display()))?;
        let root = xml.root_element();
        if !root.has_tag_name("VirtualDJ_Database") {
            return Err(format!(
                "{}: not a VirtualDJ database (root element is <{}>)",
                db.display(),
                root.tag_name().name()
            ));
        }
        let empty_doc = roxmltree::Document::parse("<x/>").map_err(|e| e.to_string())?;
        let empty = empty_doc.root_element();
        let app_version = root.attribute("Version").map(String::from);
        let mut issues = Vec::new();
        if removed > 0 {
            issues.push(Note {
                what: db.display().to_string(),
                why: format!(
                    "{removed} control characters not allowed in XML were removed before parsing"
                ),
            });
        }
        let (mut tracks, mut skipped, mut total) = (Vec::new(), Vec::new(), 0);
        let mut lookup = Lookup {
            exact: HashMap::new(),
            lower: HashMap::new(),
        };
        for n in root.children().filter(|c| c.has_tag_name("Song")) {
            total += 1;
            match read_track(n, empty, ctx, &app_version, &mut issues) {
                Ok((t, fp)) => {
                    lookup
                        .lower
                        .entry(fp.to_lowercase())
                        .or_insert(t.id.clone());
                    if lookup.exact.insert(fp.clone(), t.id.clone()).is_some() {
                        issues.push(Note {
                            what: label(n),
                            why: format!("{fp} appears twice: playlists use the last"),
                        });
                    }
                    tracks.push(t);
                }
                Err(note) => skipped.push(note),
            }
        }
        let mut collections = Vec::new();
        if let Some(home) = home {
            let mut dropped = 0;
            let lists = home.join("MyLists");
            if lists.is_dir() {
                collections = read_list_dir(&lists, &lookup, &mut dropped, &mut issues);
            }
            for other in ["Folders", "Playlists", "Sampler", "Automix"] {
                if home.join(other).is_dir() {
                    issues.push(Note {
                        what: other.into(),
                        why: "folder is not read (only MyLists holds playlists this adapter reads)"
                            .into(),
                    });
                }
            }
            if dropped > 0 {
                issues.push(Note {
                    what: "playlists".into(),
                    why: format!("{dropped} entries point at songs that are skipped or not in database.xml: dropped"),
                });
            }
        }
        let mut block = Map::new();
        if let Some(v) = &app_version {
            block.insert("version".into(), v.clone().into());
        }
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
            ext: (!block.is_empty())
                .then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(block))])),
        };
        Ok(ReadOutcome {
            doc,
            total,
            skipped,
            issues,
        })
    }

    fn write(&self, doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
        write_all(doc, output, ctx)
    }
}

// ---- write ----------------------------------------------------------------------------

fn block(ext: &Option<Map<String, Value>>) -> Option<&Map<String, Value>> {
    ext.as_ref()?.get(EXT_KEY)?.as_object()
}

fn sub<'a>(b: Option<&'a Map<String, Value>>, k: &str) -> Option<&'a Map<String, Value>> {
    b?.get(k)?.as_object()
}

fn attr_line(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"", esc(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn put(v: &mut Vec<(String, String)>, k: &str, val: Option<String>) {
    if let Some(val) = val {
        v.retain(|(n, _)| n != k);
        v.push((k.to_string(), val));
    }
}

/// `mapped` first, then the attributes kept in ext that are not among them.
fn with_extras(
    mut mapped: Vec<(String, String)>,
    extras: Option<&Map<String, Value>>,
) -> Vec<(String, String)> {
    for (k, v) in extras.into_iter().flatten() {
        if let Some(s) = v.as_str() {
            if !mapped.iter().any(|(n, _)| n == k) {
                mapped.push((k.clone(), s.to_string()));
            }
        }
    }
    mapped
}

fn text_esc(s: &str) -> String {
    s.chars()
        .filter(|c| xml_char_ok(*c))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn element(name: &str, attrs: &[(String, String)], out: &mut Vec<String>) {
    if !attrs.is_empty() {
        out.push(format!("    <{name} {}/>", attr_line(attrs)));
    }
}

/// The tempo of the grid's first segment (VirtualDJ holds one tempo per song).
fn first_tempo(g: &Grid) -> Option<f64> {
    let m = g.markers.first()?;
    match (m.beats_to_next, g.markers.get(1)) {
        (Some(b), Some(n)) => Some(60.0 * b as f64 / (n.time - m.time)),
        _ => m.bpm,
    }
}

fn poi_xml(c: &Cue, period: Option<f64>, info: &FileInfo, out: &mut Vec<String>) {
    let sr = 44100;
    let ext = block(&c.ext);
    let raw = sub(ext, "raw");
    let is_loop = c.kind == CueKind::Loop;
    let mut p: Vec<(String, String)> = Vec::new();
    if let Some(n) = &c.name {
        p.push(("Name".into(), n.clone()));
    }
    let pos = match raw.and_then(|m| m.get("Pos")).and_then(Value::as_str) {
        Some(s) if c.time == 0.0 => s.to_string(),
        _ => format!("{:.6}", from_gapless(c.time, info.case, sr)),
    };
    p.push(("Pos".into(), pos));
    let pad = c.slot.map_or(-1, |s| s as i64 + 1);
    let num_text = pick(
        raw,
        "Num",
        &Some(pad),
        |s| Some(s.trim().parse().ok()),
        |n| n.filter(|n| is_loop || *n >= 1).map(|n| n.to_string()),
    );
    if let Some(t) = num_text {
        p.push(("Num".into(), t));
    }
    if let Some(col) = &c.color {
        if let Some(t) = pick(raw, "Color", col, parse_argb, |c| argb_text(c)) {
            p.push(("Color".into(), t));
        }
    }
    p.push((
        "Type".into(),
        if is_loop { "loop" } else { "cue" }.to_string(),
    ));
    if let (true, Some(end), Some(per)) = (is_loop, c.end, period) {
        let beats = (end - c.time) / per;
        let text = match raw.and_then(|m| m.get("Size")).and_then(Value::as_str) {
            Some(s) if num(s).is_some_and(|v| (v - beats).abs() < 1e-4) => s.to_string(),
            _ => float_text(beats),
        };
        p.push(("Size".into(), text));
    }
    for (k, v) in sub(ext, "attrs").into_iter().flatten() {
        if let Some(s) = v.as_str() {
            p.push((k.clone(), s.to_string()));
        }
    }
    out.push(format!("    <Poi {}/>", attr_line(&p)));
}

fn song_xml(t: &Track, info: &FileInfo, out: &mut Vec<String>) {
    let sr = 44100;
    let b = block(&t.ext);
    let raw = sub(b, "raw");
    let rawm = |prefix: &str| -> Map<String, Value> {
        raw.into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_string(), v.clone())))
            .collect()
    };
    let (tr, ir, sr_raw) = (rawm("Tags."), rawm("Infos."), rawm("Scan."));
    let md = t.metadata.clone().unwrap_or_default();
    let join = |v: &Option<Vec<String>>| v.as_ref().filter(|v| !v.is_empty()).map(|v| v.join(", "));
    let an = t.analysis.as_ref();
    let key_tags = b.and_then(|b| b.get("key_from")).and_then(Value::as_str) == Some("tags");

    let mut song: Vec<(String, String)> = vec![
        ("FilePath".into(), info.path.to_string_lossy().into_owned()),
        ("FileSize".into(), info.size_bytes.to_string()),
    ];
    song = with_extras(song, sub(b, "song"));
    out.push(format!("  <Song {}>", attr_line(&song)));

    let mut tags = Vec::new();
    put(&mut tags, "Author", join(&md.artists));
    put(&mut tags, "Title", md.title.clone());
    put(&mut tags, "Album", md.album.clone());
    put(&mut tags, "Genre", join(&md.genres));
    put(&mut tags, "Label", md.label.clone());
    let pair = (md.track_number, md.track_total);
    put(
        &mut tags,
        "TrackNumber",
        pick(Some(&tr), "TrackNumber", &pair, parse_pair, pair_text),
    );
    put(
        &mut tags,
        "Year",
        pick(
            Some(&tr),
            "Year",
            &(md.year, md.release_date.clone()),
            parse_year,
            year_text,
        ),
    );
    if md.rating.is_some() || tr.contains_key("Stars") {
        put(
            &mut tags,
            "Stars",
            pick(Some(&tr), "Stars", &md.rating, parse_stars, stars_text),
        );
    }
    let key = an.and_then(|a| a.key.as_ref());
    let key_val = key.and_then(|k| {
        pick(
            Some(if key_tags { &tr } else { &sr_raw }),
            "Key",
            &k.value,
            parse_key,
            |k| key_text(k),
        )
    });
    if key_tags {
        put(&mut tags, "Key", key_val.clone());
    }
    element("Tags", &with_extras(tags, sub(b, "tags")), out);

    let mut infos = Vec::new();
    put(
        &mut infos,
        "PlayCount",
        md.play_count.map(|p| p.to_string()),
    );
    if let Some(d) = &md.date_added {
        put(
            &mut infos,
            "FirstSeen",
            pick(Some(&ir), "FirstSeen", d, parse_unix, |s| unix_text(s)),
        );
    }
    element("Infos", &with_extras(infos, sub(b, "infos")), out);

    if let Some(c) = &md.comment {
        out.push(format!("    <Comment>{}</Comment>", text_esc(c)));
    }

    // The tempo and the beat position of the first grid segment.
    let grid = an.and_then(|a| a.grid.as_ref());
    let bpm = grid
        .and_then(first_tempo)
        .or(an.and_then(|a| a.tempo.as_ref()).map(|t| t.bpm));
    let period = bpm.map(|b| 60.0 / b);
    let anchor = grid.and_then(|g| g.markers.first()).map(|m| m.time);
    let poi_anchor = b.and_then(|b| b.get("grid_from")).and_then(Value::as_str) == Some("poi");
    let mut scan = Vec::new();
    if bpm.is_some() || (key.is_some() && !key_tags) || sub(b, "scan").is_some() {
        put(
            &mut scan,
            "Version",
            Some(
                sub(b, "scan")
                    .and_then(|m| m.get("Version"))
                    .and_then(Value::as_str)
                    .unwrap_or("801")
                    .to_string(),
            ),
        );
    }
    if let Some(bpm) = bpm {
        put(
            &mut scan,
            "Bpm",
            pick(Some(&sr_raw), "Bpm", &bpm, parse_period, period_text),
        );
    }
    let phase_text = |raw_key: &str, raw_map: Option<&Map<String, Value>>| {
        let (t0, p) = (anchor?, period?);
        let canon = format!("{:.6}", from_gapless(t0, info.case, sr));
        let r = raw_map.and_then(|m| m.get(raw_key)).and_then(Value::as_str);
        Some(match r {
            Some(r)
                if num(r).is_some_and(|v| first_beat(to_gapless(v, info.case, sr), p) == t0) =>
            {
                r.to_string()
            }
            _ => canon,
        })
    };
    if !poi_anchor {
        put(&mut scan, "Phase", phase_text("Phase", Some(&sr_raw)));
    }
    if !key_tags {
        put(&mut scan, "Key", key_val);
    }
    element("Scan", &with_extras(scan, sub(b, "scan")), out);

    if poi_anchor {
        if let Some(text) = phase_text("Poi.beatgrid", Some(&raw.cloned().unwrap_or_default())) {
            out.push(format!("    <Poi Pos=\"{text}\" Type=\"beatgrid\"/>"));
        }
    }
    for c in t.cues.iter().flatten() {
        if c.kind == CueKind::Loop && period.is_none() {
            continue;
        }
        poi_xml(c, period, info, out);
    }
    for v in b
        .and_then(|b| b.get("pois"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(m) = v.as_object() {
            let p: Vec<(String, String)> = m
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect();
            out.push(format!("    <Poi {}/>", attr_line(&p)));
        }
    }
    for v in b
        .and_then(|b| b.get("others"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(m) = v.as_object() {
            let name = m.get("#name").and_then(Value::as_str).unwrap_or("Other");
            let p: Vec<(String, String)> = m
                .iter()
                .filter(|(k, _)| !k.starts_with('#'))
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect();
            match m.get("#text").and_then(Value::as_str) {
                Some(t) => out.push(format!(
                    "    <{name} {}>{}</{name}>",
                    attr_line(&p),
                    text_esc(t)
                )),
                None => out.push(format!("    <{name} {}/>", attr_line(&p))),
            }
        }
    }
    out.push("  </Song>".into());
}

/// A file name for a list: path separators and the like become `_`.
fn file_stem(name: &str, taken: &mut HashSet<String>) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let base = if base.trim().is_empty() || base.starts_with('.') {
        format!("list{base}")
    } else {
        base
    };
    let mut s = base.clone();
    let mut n = 2;
    while !taken.insert(s.to_lowercase()) {
        s = format!("{base} ({n})");
        n += 1;
    }
    s
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn folder_xml(
    ext: &Option<Map<String, Value>>,
    songs: &[(String, u64)],
    default_attrs: bool,
) -> String {
    let mut a: Vec<(String, String)> = sub(block(ext), "attrs")
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
        .collect();
    if a.is_empty() && default_attrs {
        a.push(("noDuplicates".into(), "no".into()));
    }
    let mut lines = vec![r#"<?xml version="1.0" encoding="UTF-8"?>"#.to_string()];
    let open = if a.is_empty() {
        "<VirtualFolder />".to_string()
    } else {
        format!("<VirtualFolder {}>", attr_line(&a))
    };
    lines.push(open);
    for (i, (path, size)) in songs.iter().enumerate() {
        lines.push(format!(
            " <song path=\"{}\" size=\"{size}\" idx=\"{}\"/>",
            esc(path),
            i + 1
        ));
    }
    if !a.is_empty() {
        lines.push("</VirtualFolder>".into());
    }
    lines.join(NL) + NL
}

fn write_lists(
    cs: &[Collection],
    dir: &Path,
    songs: &HashMap<&str, (String, u64)>,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut taken = HashSet::new();
    let mut order = Vec::new();
    for c in cs {
        match c {
            Collection::Folder {
                name,
                children,
                ext,
                ..
            } => {
                let stem = file_stem(name, &mut taken);
                write_file(
                    &dir.join(format!("{stem}.vdjfolder")),
                    &folder_xml(ext, &[], false),
                )?;
                write_lists(children, &dir.join(format!("{stem}.subfolders")), songs)?;
                order.push(stem);
            }
            Collection::Playlist {
                name, tracks, ext, ..
            } => {
                let stem = file_stem(name, &mut taken);
                let entries: Vec<(String, u64)> = tracks
                    .iter()
                    .filter_map(|t| songs.get(t.as_str()).cloned())
                    .collect();
                write_file(
                    &dir.join(format!("{stem}.vdjfolder")),
                    &folder_xml(ext, &entries, true),
                )?;
                order.push(stem);
            }
        }
    }
    write_file(&dir.join("order"), &(order.join("\n") + "\n"))
}

fn write_all(doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
    let mut skipped = Vec::new();
    let mut written = Vec::new();
    let mut infos = Vec::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let name = t
            .metadata
            .as_ref()
            .and_then(|m| m.title.clone())
            .or_else(|| {
                t.identity
                    .path_hints
                    .as_ref()
                    .and_then(|p| p.first().cloned())
            })
            .unwrap_or_else(|| t.id.clone());
        let Some(path) = t.identity.path_hints.as_ref().and_then(|p| p.first()) else {
            skipped.push(Note {
                what: name,
                why: "no audio path in identity.path_hints".into(),
            });
            continue;
        };
        match ctx.info(Path::new(path)) {
            Ok(info) => {
                written.push(i);
                infos.push(info);
            }
            Err(why) => skipped.push(Note { what: name, why }),
        }
    }
    let version = block(&doc.ext)
        .and_then(|b| b.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("8.2");
    let mut out: Vec<String> = vec![
        r#"<?xml version="1.0" encoding="UTF-8"?>"#.into(),
        format!("<VirtualDJ_Database Version=\"{}\">", esc(version)),
    ];
    for (&i, info) in written.iter().zip(&infos) {
        song_xml(&doc.tracks[i], info, &mut out);
    }
    out.push("</VirtualDJ_Database>".into());
    let db_text = out.join(NL) + NL;

    let folder = output.is_dir() || output.extension().is_none();
    if !folder {
        write_file(output, &db_text)?;
        return Ok(WriteOutcome {
            written,
            skipped,
            approximated: Vec::new(),
        });
    }
    let lists = output.join("MyLists");
    if lists.is_dir() && std::fs::read_dir(&lists).is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!(
            "{} already has playlists: write into an empty folder",
            lists.display()
        ));
    }
    std::fs::create_dir_all(output).map_err(|e| format!("{}: {e}", output.display()))?;
    write_file(&output.join("database.xml"), &db_text)?;
    let songs: HashMap<&str, (String, u64)> = written
        .iter()
        .zip(&infos)
        .map(|(&i, info)| {
            (
                doc.tracks[i].id.as_str(),
                (info.path.to_string_lossy().into_owned(), info.size_bytes),
            )
        })
        .collect();
    if let Some(cs) = doc.collections.as_deref().filter(|c| !c.is_empty()) {
        write_lists(cs, &lists, &songs)?;
    }
    Ok(WriteOutcome {
        written,
        skipped,
        approximated: Vec::new(),
    })
}
