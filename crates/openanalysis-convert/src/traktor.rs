//! Traktor NML adapter (`collection.nml`, plain XML, undocumented).
//!
//! Mapping: `ENTRY`, `ALBUM` and `INFO` attributes to `metadata`; `TEMPO` and the grid
//! marker (`CUE_V2` TYPE 4) to a single-tempo grid; `MUSICAL_KEY` to the key; the other
//! `CUE_V2` rows to cues and loops (START and LEN are milliseconds, HOTCUE -1 is a memory
//! cue); `PLAYLISTS` to `collections`; `LOCATION` (VOLUME + DIR + FILE, with `/:` as the
//! path separator) to the audio file. What has no core home goes in the track's `ext`
//! under [`EXT_KEY`], so a Traktor round trip keeps it:
//!
//! - `attrs`: unmapped attributes, by element name (`ENTRY`, `INFO`, `LOCATION`, ...);
//!   `AUDIO_ID` lives under `ENTRY`.
//! - `raw`: the original text of values this adapter rewrites (`INFO.RANKING`, ...).
//! - `elements`: child elements of `ENTRY` this adapter does not know, as XML text.
//! - `grid_cue` / `grid_extra`: the attributes of the grid marker, and any further ones.
//!   The `GRID` child Traktor 3 and later put inside the marker repeats `TEMPO BPM`: the
//!   reader ignores it and the writer emits it.
//! - `track_id`: Traktor's own key for the track, `VOLUME` + `DIR` + `FILE`, which is
//!   also what playlists point at.
//!
//! Sources: the dub notes (`docs/spec/LIBRARY-FORMATS.md`), the Mixxx wiki Interoperability
//! page and open-source NML readers. No Traktor file written by Traktor itself was
//! available, so every mapping below is the documented one, not one checked against the app.

use crate::probe::{Ctx, FileInfo};
use crate::{ids, Adapter, Note, ReadOutcome, WriteOutcome};
use openanalysis::{
    Analysis, Audio, Collection, Cue, CueKind, Document, Generator, Grid, GridMarker, Identity,
    Key, Metadata, Source, Tempo, Track,
};
use roxmltree::Node;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const EXT_KEY: &str = "dev.openanalysis.traktor";

pub struct TraktorNml;

// ---- timeline -------------------------------------------------------------------------

/// How far Traktor's clock runs behind `gapless-v1` for a file, in samples.
///
/// UNMEASURED. Traktor is closed, so nothing here comes from its source. The one MP3 rule
/// is the dub project's published measurement (`docs/spec/LIBRARY-FORMATS.md`: Traktor
/// plays an MP3's Xing/Info/VBRI header frame as silence, so every position is one frame,
/// 1,152 samples, later; checked there on 20 MP3s against hand-tapped beats, +1.4 ms
/// residual). Other containers are assumed to have no offset (dub saw AIFF within 4 ms);
/// MP4/AAC has no evidence either way. Replace this with a measurement from the click
/// vectors: `vectors/TRAKTOR-TIMING.md`, `vectors/RESULTS.md`.
pub fn offset_samples(info: &FileInfo) -> u32 {
    if info.container == "mp3" && info.mp3_header_frame {
        1152
    } else {
        0
    }
}

fn rate(info: &FileInfo) -> f64 {
    info.sample_rate.unwrap_or(44100) as f64
}

fn round(x: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (x * k).round() / k
}

/// Traktor seconds to `gapless-v1` seconds (may be negative: before the first sample).
pub fn to_gapless(tk: f64, info: &FileInfo) -> f64 {
    round(tk - offset_samples(info) as f64 / rate(info), 6)
}

/// `gapless-v1` seconds to Traktor seconds.
pub fn from_gapless(spec: f64, info: &FileInfo) -> f64 {
    spec + offset_samples(info) as f64 / rate(info)
}

// ---- value parsers and canonical spellings --------------------------------------------

const MAJ: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
const MIN: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B",
];

fn pitch_class(note: &str) -> Option<usize> {
    MAJ.iter()
        .position(|n| *n == note)
        .or_else(|| MIN.iter().position(|n| *n == note))
}

/// `MUSICAL_KEY VALUE` 0-11 (major, C to B) and 12-23 (minor, C to B) to `A:minor`.
///
/// The ordering is the dub notes' assumption: no Traktor-written file was available to
/// check it, so it is cross-checked against the Open Key text in `INFO KEY` when both exist.
fn key_from_value(v: u32) -> Option<String> {
    match v {
        0..=11 => Some(format!("{}:major", MAJ[v as usize])),
        12..=23 => Some(format!("{}:minor", MIN[v as usize - 12])),
        _ => None,
    }
}

fn value_from_key(k: &str) -> Option<u32> {
    let (note, mode) = k.split_once(':')?;
    let pc = pitch_class(note)? as u32;
    match mode {
        "major" => Some(pc),
        "minor" => Some(12 + pc),
        _ => None,
    }
}

/// Open Key (`1d`..`12d` major, `1m`..`12m` minor; `1d` = C major, `1m` = A minor).
fn key_from_open(s: &str) -> Option<String> {
    let s = s.trim();
    let mode = s.chars().last()?;
    let n: usize = s[..s.len() - 1]
        .parse()
        .ok()
        .filter(|n| (1..=12).contains(n))?;
    match mode {
        'd' | 'D' => Some(format!("{}:major", MAJ[(7 * (n - 1)) % 12])),
        'm' | 'M' => Some(format!("{}:minor", MIN[(9 + 7 * (n - 1)) % 12])),
        _ => None,
    }
}

fn open_from_key(k: &str) -> Option<String> {
    let (note, mode) = k.split_once(':')?;
    let pc = pitch_class(note)?;
    let base = if mode == "major" { 0 } else { 9 };
    let n = (1..=12).find(|n| (base + 7 * (n - 1)) % 12 == pc)?;
    Some(format!("{n}{}", if mode == "major" { 'd' } else { 'm' }))
}

fn leap(y: u32) -> bool {
    y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400))
}

/// `2020/1/5`, `2020/01/05` or `2020-01-05` to `2020-01-05`, if it is a real date.
fn parse_date(s: &str) -> Option<String> {
    let mut it = s.trim().split(['/', '-']);
    let (y, m, d): (u32, u32, u32) = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    if it.next().is_some() || !(1..=9999).contains(&y) {
        return None;
    }
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap(y) => 29,
        2 => 28,
        _ => return None,
    };
    (1..=days)
        .contains(&d)
        .then(|| format!("{y:04}-{m:02}-{d:02}"))
}

/// `2020-01-05` to Traktor's unpadded `2020/1/5`.
fn date_text(d: &str) -> Option<String> {
    let (y, m, day): (u32, u32, u32) = (
        d.get(..4)?.parse().ok()?,
        d.get(5..7)?.parse().ok()?,
        d.get(8..10)?.parse().ok()?,
    );
    Some(format!("{y}/{m}/{day}"))
}

fn parse_rating(s: &str) -> Option<Option<u8>> {
    let r: u32 = s.trim().parse().ok()?;
    Some((r > 0).then(|| ((r + 25) / 51).clamp(1, 5) as u8))
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\n' => o.push_str("&#10;"),
            '\r' => o.push_str("&#13;"),
            '\t' => o.push_str("&#9;"),
            c => o.push(c),
        }
    }
    o
}

// ---- paths ----------------------------------------------------------------------------

/// `Macintosh HD`, `/:Users/:me/:Music/:`, `a.mp3` to candidate filesystem paths, most
/// likely first. A Windows drive (`C:`) is the path prefix; the boot volume is the root;
/// any other volume is mounted under `/Volumes`.
fn candidates(volume: &str, dir: &str, file: &str) -> Vec<PathBuf> {
    let d = dir.replace("/:", "/");
    let rel = format!("{d}{file}");
    if volume.len() == 2 && volume.ends_with(':') {
        return vec![PathBuf::from(format!("{volume}{rel}"))];
    }
    let mounted = PathBuf::from(format!("/Volumes/{volume}{rel}"));
    let root = PathBuf::from(&rel);
    if volume.starts_with("Macintosh HD") {
        vec![root, mounted]
    } else {
        vec![mounted, root]
    }
}

/// An absolute path to Traktor's `VOLUME`, `DIR` and `FILE`. `boot` is the volume name to
/// use for a path under `/`.
fn split_path(path: &str, boot: &str) -> (String, String, String) {
    let (volume, rest) = if let Some(r) = path.strip_prefix("/Volumes/") {
        match r.split_once('/') {
            Some((v, rest)) => (v.to_string(), format!("/{rest}")),
            None => (boot.to_string(), path.to_string()),
        }
    } else if path.len() > 2 && path.as_bytes()[1] == b':' {
        (path[..2].to_string(), path[2..].to_string())
    } else {
        (boot.to_string(), path.to_string())
    };
    let (dir, file) = rest.rsplit_once('/').unwrap_or(("", &rest));
    let comps: Vec<&str> = dir.split('/').filter(|c| !c.is_empty()).collect();
    let dir = if comps.is_empty() {
        "/:".to_string()
    } else {
        format!("/:{}/:", comps.join("/:"))
    };
    (volume, dir, file.to_string())
}

// ---- read -----------------------------------------------------------------------------

/// Collects what an `ENTRY` has that the core fields do not: unmapped attributes by
/// element, original text of rewritten values, and values the spec would reject.
#[derive(Default)]
struct Col {
    used: HashSet<String>,
    attrs: Map<String, Value>,
    raw: Map<String, Value>,
    junk: Vec<String>,
}

impl Col {
    fn put(&mut self, el: &str, name: &str, v: &str) {
        let m = self
            .attrs
            .entry(el.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(m) = m.as_object_mut() {
            m.insert(name.into(), v.into());
        }
    }

    /// Reads `el.name`, parsing it. A value that does not parse stays in `attrs`; one whose
    /// canonical text differs from the original keeps the original in `raw`.
    fn val<T>(
        &mut self,
        n: Option<Node>,
        el: &str,
        name: &str,
        parse: impl Fn(&str) -> Option<T>,
        canon: impl Fn(&T) -> Option<String>,
    ) -> Option<T> {
        self.used.insert(format!("{el}.{name}"));
        let raw = n?.attribute(name)?;
        match parse(raw) {
            Some(v) => {
                if canon(&v).as_deref() != Some(raw) {
                    self.raw.insert(format!("{el}.{name}"), raw.into());
                }
                Some(v)
            }
            None => {
                if !raw.trim().is_empty() {
                    self.junk.push(format!("{el} {name} {raw:?}"));
                }
                self.put(el, name, raw);
                None
            }
        }
    }

    fn text(&mut self, n: Option<Node>, el: &str, name: &str) -> Option<String> {
        self.val(
            n,
            el,
            name,
            |s| (!s.is_empty()).then(|| s.to_string()),
            |s| Some(s.clone()),
        )
    }

    /// Moves every attribute of `n` not read yet into `attrs`.
    fn rest(&mut self, n: Option<Node>, el: &str) {
        for a in n.into_iter().flat_map(|n| n.attributes()) {
            if !self.used.contains(&format!("{el}.{}", a.name())) {
                self.put(el, a.name(), a.value());
            }
        }
    }
}

fn source(app_version: &Option<String>) -> Source {
    Source {
        method: "import".into(),
        app: Some("traktor".into()),
        app_version: app_version.clone(),
        at: None,
    }
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(name))
}

fn label(e: Node) -> String {
    let a = e.attribute("ARTIST").filter(|s| !s.is_empty());
    let t = e.attribute("TITLE").filter(|s| !s.is_empty());
    match (a, t) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (None, Some(t)) => t.to_string(),
        _ => child(e, "LOCATION")
            .and_then(|l| l.attribute("FILE"))
            .unwrap_or("(unnamed track)")
            .to_string(),
    }
}

const KNOWN: [&str; 9] = [
    "LOCATION",
    "ALBUM",
    "MODIFICATION_INFO",
    "INFO",
    "TEMPO",
    "LOUDNESS",
    "MUSICAL_KEY",
    "CUE_V2",
    "ENTRY",
];

fn f64_attr(c: Node, k: &str) -> Option<f64> {
    c.attribute(k)?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn read_cue(c: Node, info: &FileInfo, app: &Option<String>) -> Result<Option<Cue>, String> {
    let start_ms = f64_attr(c, "START").ok_or("CUE_V2 without a readable START: dropped")?;
    let len_ms = f64_attr(c, "LEN").unwrap_or(0.0);
    let kind_n: i64 = c
        .attribute("TYPE")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let hot: i64 = c
        .attribute("HOTCUE")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(-1);
    let mut extra = Map::new();
    let spec = to_gapless(start_ms / 1000.0, info);
    let time = if spec < 0.0 {
        extra.insert("start".into(), c.attribute("START").unwrap_or("").into());
        0.0
    } else {
        spec
    };
    let is_loop = kind_n == 5;
    let end = if is_loop {
        if len_ms <= 0.0 {
            return Err("loop without a length: dropped".into());
        }
        let e = to_gapless((start_ms + len_ms) / 1000.0, info);
        if e <= time {
            return Err("loop that ends before it starts: dropped".into());
        }
        Some(e)
    } else {
        None
    };
    let role = match kind_n {
        1 => Some("fade_in"),
        2 => Some("fade_out"),
        3 => Some("load"),
        _ => None,
    };
    if !is_loop && !(0..=3).contains(&kind_n) {
        extra.insert("TYPE".into(), c.attribute("TYPE").unwrap_or("").into());
    }
    for a in c.attributes() {
        // REPEATS -1 is what the writer emits anyway.
        let default = a.name() == "REPEATS" && a.value() == "-1";
        if !["NAME", "TYPE", "START", "LEN", "HOTCUE"].contains(&a.name()) && !default {
            extra.insert(a.name().into(), a.value().into());
        }
    }
    let name = c
        .attribute("NAME")
        .filter(|s| !s.is_empty() && *s != "n.n.")
        .map(String::from);
    Ok(Some(Cue {
        kind: if is_loop { CueKind::Loop } else { CueKind::Cue },
        time,
        end,
        slot: (hot >= 0).then_some(hot as u32),
        role: if is_loop {
            None
        } else {
            role.map(String::from)
        },
        name,
        color: None,
        source: Some(source(app)),
        ext: (!extra.is_empty())
            .then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(extra))])),
    }))
}

struct Entry {
    track: Track,
    /// Traktor's key for the track: what playlists point at.
    key: String,
}

fn read_entry(
    e: Node,
    text: &str,
    ctx: &mut Ctx,
    app: &Option<String>,
    issues: &mut Vec<Note>,
) -> Result<Entry, Note> {
    let skip = |why: String| Note {
        what: label(e),
        why,
    };
    let loc = child(e, "LOCATION").ok_or_else(|| skip("no LOCATION".into()))?;
    let (volume, dir, file) = (
        loc.attribute("VOLUME").unwrap_or(""),
        loc.attribute("DIR").unwrap_or(""),
        loc.attribute("FILE").unwrap_or(""),
    );
    if file.is_empty() {
        return Err(skip("LOCATION has no FILE".into()));
    }
    let cands = candidates(volume, dir, file);
    let path = cands
        .iter()
        .find(|p| p.is_file())
        .unwrap_or(&cands[0])
        .clone();
    let info = ctx.info(&path).map_err(skip)?;
    let key = format!("{volume}{dir}{file}");

    let mut col = Col::default();
    for k in ["DIR", "FILE"] {
        col.used.insert(format!("LOCATION.{k}"));
    }
    let info_el = child(e, "INFO");
    let album_el = child(e, "ALBUM");
    let tempo_el = child(e, "TEMPO");
    let key_el = child(e, "MUSICAL_KEY");

    let artist = col.text(Some(e), "ENTRY", "ARTIST");
    let genre = col.text(info_el, "INFO", "GENRE");
    let remixer = col.text(info_el, "INFO", "REMIXER");
    let track_number = col.val(
        album_el,
        "ALBUM",
        "TRACK",
        |s| s.trim().parse::<u32>().ok().filter(|n| *n >= 1),
        |n| Some(n.to_string()),
    );
    let released = col.val(info_el, "INFO", "RELEASE_DATE", parse_date, |d| {
        date_text(d)
    });
    let added = col.val(info_el, "INFO", "IMPORT_DATE", parse_date, |d| date_text(d));
    let rating = col
        .val(info_el, "INFO", "RANKING", parse_rating, |r| {
            r.map(|v| (v as u32 * 51).to_string())
        })
        .flatten();
    let md = Metadata {
        title: col.text(Some(e), "ENTRY", "TITLE"),
        artists: artist.map(|s| vec![s]),
        remixers: remixer.map(|s| vec![s]),
        album: col.text(album_el, "ALBUM", "TITLE"),
        genres: genre.map(|s| vec![s]),
        label: col.text(info_el, "INFO", "LABEL"),
        year: released.as_ref().and_then(|d| d[..4].parse().ok()),
        release_date: released,
        track_number,
        comment: col.text(info_el, "INFO", "COMMENT"),
        rating,
        date_added: added.map(|d| format!("{d}T00:00:00Z")),
        play_count: col.val(
            info_el,
            "INFO",
            "PLAYCOUNT",
            |s| s.trim().parse::<u64>().ok(),
            |v| Some(v.to_string()),
        ),
        ..Default::default()
    };
    // `date_added` carries a time of day in the document; Traktor keeps only the date.
    let from_value = col.val(
        key_el,
        "MUSICAL_KEY",
        "VALUE",
        |s| s.trim().parse::<u32>().ok().and_then(key_from_value),
        |k| value_from_key(k).map(|v| v.to_string()),
    );
    let from_text = col.val(info_el, "INFO", "KEY", key_from_open, |k| open_from_key(k));
    let key_value = from_value.or(from_text);

    let bpm_raw = tempo_el.and_then(|t| t.attribute("BPM"));
    let bpm = col.val(
        tempo_el,
        "TEMPO",
        "BPM",
        |s| s.trim().parse::<f64>().ok().filter(|b| b.is_finite()),
        |b| Some(format!("{b:.6}")),
    );
    let bpm = match bpm {
        Some(b) if (20.0..=999.0).contains(&b) => Some(b),
        Some(b) => {
            if b != 0.0 {
                issues.push(Note {
                    what: label(e),
                    why: format!("TEMPO BPM {b} is outside 20-999: kept in ext, no tempo or grid"),
                });
            }
            if let Some(r) = bpm_raw {
                col.put("TEMPO", "BPM", r);
            }
            None
        }
        None => None,
    };

    let mut cues: Vec<Cue> = Vec::new();
    let mut anchors: Vec<(f64, Map<String, Value>)> = Vec::new();
    let mut elements: Vec<Value> = Vec::new();
    for c in e.children().filter(|c| c.is_element()) {
        let tag = c.tag_name().name();
        if tag == "CUE_V2" {
            if c.attribute("TYPE").map(str::trim) == Some("4") {
                if let Some(ms) = f64_attr(c, "START") {
                    let attrs = c
                        .attributes()
                        .filter(|a| a.name() != "START")
                        .map(|a| (a.name().to_string(), Value::from(a.value())))
                        .collect();
                    anchors.push((ms, attrs));
                    continue;
                }
            }
            match read_cue(c, &info, app) {
                Ok(Some(cue)) => cues.push(cue),
                Ok(None) => {}
                Err(why) => issues.push(Note {
                    what: label(e),
                    why,
                }),
            }
        } else if !KNOWN.contains(&tag) {
            elements.push(Value::from(text[c.range()].to_string()));
        }
    }
    anchors.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut grid = None;
    let mut grid_cue = None;
    let mut grid_extra: Vec<Value> = Vec::new();
    let mut rest = anchors.into_iter();
    if let (Some(b), Some(first)) = (bpm, rest.next()) {
        let mut t = to_gapless(first.0 / 1000.0, &info);
        let mut bar_beat = 1u32;
        // Before t = 0 (spec section 4): move the marker forward by whole beats.
        while t < 0.0 {
            t = round(t + 60.0 / b, 6);
            bar_beat = bar_beat % 4 + 1;
        }
        grid = Some(Grid {
            markers: vec![GridMarker {
                time: t,
                beats_to_next: None,
                bpm: Some(b),
                bar_beat: (bar_beat != 1).then_some(bar_beat),
                beats_per_bar: None,
            }],
            beats_per_bar: None,
            locked: None,
            source: Some(source(app)),
        });
        // Attributes the writer would emit anyway are not kept.
        let mut m = first.1;
        for (k, d) in [
            ("NAME", "AutoGrid"),
            ("DISPL_ORDER", "0"),
            ("TYPE", "4"),
            ("LEN", "0"),
            ("REPEATS", "-1"),
            ("HOTCUE", "0"),
        ] {
            if m.get(k).and_then(Value::as_str) == Some(d) {
                m.remove(k);
            }
        }
        grid_cue = (!m.is_empty()).then_some(Value::Object(m));
    } else if let Some(first) = rest.next() {
        // Anchors without a usable tempo: kept as written, in ext.
        let mut m = first.1;
        m.insert("START".into(), format!("{}", first.0).into());
        grid_extra.push(Value::Object(m));
    }
    for (ms, mut m) in rest {
        m.insert("START".into(), format!("{ms}").into());
        grid_extra.push(Value::Object(m));
    }
    if !grid_extra.is_empty() {
        issues.push(Note {
            what: label(e),
            why: format!(
                "{} extra grid markers: kept in ext, not in the grid",
                grid_extra.len()
            ),
        });
    }
    let tempo = match (&grid, bpm) {
        (None, Some(b)) => Some(Tempo {
            bpm: b,
            source: Some(source(app)),
        }),
        _ => None,
    };
    cues.sort_by(|x, y| x.time.total_cmp(&y.time).then(x.slot.cmp(&y.slot)));
    let mut slots = HashSet::new();
    let mut load = false;
    cues.retain_mut(|c| {
        let mut why = None;
        if let Some(s) = c.slot {
            if !slots.insert(s) {
                why = Some(format!("second cue on pad {s}: dropped"));
            }
        }
        if why.is_none() && c.role.as_deref() == Some("load") {
            if load {
                why = Some("second load cue: dropped".to_string());
            }
            load = true;
        }
        match why {
            Some(why) => {
                issues.push(Note {
                    what: label(e),
                    why,
                });
                false
            }
            None => true,
        }
    });

    // DISPL_ORDER is the cue's place in the list the writer emits (grid markers first).
    let base = usize::from(grid.is_some()) + grid_extra.len();
    for (i, c) in cues.iter_mut().enumerate() {
        if let Some(Value::Object(m)) = c.ext.as_mut().and_then(|e| e.get_mut(EXT_KEY)) {
            if m.get("DISPL_ORDER").and_then(Value::as_str) == Some(&(base + i).to_string()) {
                m.remove("DISPL_ORDER");
            }
        }
        if c.ext
            .as_ref()
            .and_then(|e| e.get(EXT_KEY))
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            c.ext = None;
        }
    }
    for el in [
        "ENTRY",
        "LOCATION",
        "ALBUM",
        "INFO",
        "TEMPO",
        "MUSICAL_KEY",
        "MODIFICATION_INFO",
        "LOUDNESS",
    ] {
        let n = if el == "ENTRY" { Some(e) } else { child(e, el) };
        col.rest(n, el);
    }
    for j in std::mem::take(&mut col.junk) {
        issues.push(Note {
            what: label(e),
            why: format!("{j} is not a value the spec accepts: kept in ext, not mapped"),
        });
    }

    let mut block = Map::new();
    block.insert("track_id".into(), key.clone().into());
    if !col.attrs.is_empty() {
        block.insert("attrs".into(), Value::Object(col.attrs));
    }
    if !col.raw.is_empty() {
        block.insert("raw".into(), Value::Object(col.raw));
    }
    if !elements.is_empty() {
        block.insert("elements".into(), Value::Array(elements));
    }
    if let Some(g) = grid_cue {
        block.insert("grid_cue".into(), g);
    }
    if !grid_extra.is_empty() {
        block.insert("grid_extra".into(), Value::Array(grid_extra));
    }
    let has_analysis = grid.is_some() || tempo.is_some() || key_value.is_some();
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
            path_hints: Some(vec![path.to_string_lossy().into_owned()]),
        },
        audio: Some(Audio {
            container: Some(info.container.into()),
            sample_rate: info.sample_rate,
            channels: None,
            duration: None,
            timeline: "gapless-v1".into(),
        }),
        metadata: Some(md),
        analysis: has_analysis.then(|| Analysis {
            grid,
            tempo,
            key: key_value.map(|k| Key {
                value: k,
                source: Some(source(app)),
            }),
            ..Default::default()
        }),
        cues: (!cues.is_empty()).then_some(cues),
        ext: Some(Map::from_iter([(
            EXT_KEY.to_string(),
            Value::Object(block),
        )])),
    };
    Ok(Entry { track, key })
}

fn read_nodes(
    parent: Node,
    by_key: &HashMap<String, String>,
    dropped: &mut usize,
    issues: &mut Vec<Note>,
) -> Vec<Collection> {
    let mut out = Vec::new();
    let nodes = parent.children().filter(|c| c.has_tag_name("NODE"));
    for n in nodes {
        let name = n.attribute("NAME").unwrap_or("").to_string();
        match n.attribute("TYPE") {
            Some("FOLDER") => {
                let sub = child(n, "SUBNODES");
                out.push(Collection::Folder {
                    id: ids::new_id(),
                    name,
                    children: sub
                        .map(|s| read_nodes(s, by_key, dropped, issues))
                        .unwrap_or_default(),
                    ext: None,
                });
            }
            Some("PLAYLIST") => {
                let mut tracks = Vec::new();
                let entries = child(n, "PLAYLIST")
                    .into_iter()
                    .flat_map(|p| p.children())
                    .filter(|c| c.has_tag_name("ENTRY"));
                for en in entries {
                    let Some(k) = child(en, "PRIMARYKEY").and_then(|p| p.attribute("KEY")) else {
                        continue;
                    };
                    match by_key.get(k) {
                        Some(id) => tracks.push(id.clone()),
                        None => *dropped += 1,
                    }
                }
                out.push(Collection::Playlist {
                    id: ids::new_id(),
                    name,
                    tracks,
                    ext: None,
                });
            }
            other => issues.push(Note {
                what: format!("playlist {name:?}"),
                why: format!(
                    "node type {:?} (a smart list is a live search, not a list of tracks): skipped",
                    other.unwrap_or("")
                ),
            }),
        }
    }
    out
}

impl Adapter for TraktorNml {
    fn name(&self) -> &'static str {
        "traktor-nml"
    }

    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
        let text =
            std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
        let xml = roxmltree::Document::parse_with_options(
            &text,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )
        .map_err(|e| format!("{}: not valid XML: {e}", input.display()))?;
        let root = xml.root_element();
        if !root.has_tag_name("NML") {
            return Err(format!(
                "{}: not a Traktor collection (root element is <{}>)",
                input.display(),
                root.tag_name().name()
            ));
        }
        let version = root.attribute("VERSION").map(String::from);
        let app_version = version.as_ref().map(|v| format!("NML {v}"));
        let mut tracks = Vec::new();
        let mut skipped = Vec::new();
        let mut issues = Vec::new();
        let mut by_key: HashMap<String, String> = HashMap::new();
        let mut total = 0;
        let collection = child(root, "COLLECTION");
        for e in collection
            .into_iter()
            .flat_map(|c| c.children())
            .filter(|c| c.has_tag_name("ENTRY"))
        {
            total += 1;
            match read_entry(e, &text, ctx, &app_version, &mut issues) {
                Ok(en) => {
                    if by_key.insert(en.key.clone(), en.track.id.clone()).is_some() {
                        issues.push(Note {
                            what: label(e),
                            why: "the same file appears twice: playlists use the last".into(),
                        });
                    }
                    tracks.push(en.track);
                }
                Err(note) => skipped.push(note),
            }
        }
        let mut dropped = 0;
        let mut collections = Vec::new();
        if let Some(pl) = child(root, "PLAYLISTS") {
            let top: Vec<Node> = pl.children().filter(|c| c.has_tag_name("NODE")).collect();
            collections = match top.as_slice() {
                [only]
                    if only.attribute("NAME") == Some("$ROOT")
                        && only.attribute("TYPE") == Some("FOLDER") =>
                {
                    child(*only, "SUBNODES")
                        .map(|s| read_nodes(s, &by_key, &mut dropped, &mut issues))
                        .unwrap_or_default()
                }
                _ => read_nodes(pl, &by_key, &mut dropped, &mut issues),
            };
        }
        if dropped > 0 {
            issues.push(Note {
                what: "playlists".into(),
                why: format!("{dropped} entries point at skipped tracks: dropped"),
            });
        }
        let mut block = Map::new();
        if let Some(v) = &version {
            block.insert("version".into(), v.clone().into());
        }
        if let Some(h) = child(root, "HEAD") {
            let attrs: Map<String, Value> = h
                .attributes()
                .map(|a| (a.name().to_string(), a.value().into()))
                .collect();
            block.insert("head".into(), Value::Object(attrs));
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
        write_nml(doc, output, ctx)
    }
}

// ---- write ----------------------------------------------------------------------------

fn block(ext: &Option<Map<String, Value>>) -> Option<&Map<String, Value>> {
    ext.as_ref()?.get(EXT_KEY)?.as_object()
}

/// The original text when it still means the same value, else the canonical text.
fn pick<T: PartialEq>(
    raw: Option<&Map<String, Value>>,
    name: &str,
    v: &T,
    parse: impl Fn(&str) -> Option<T>,
    canon: impl Fn(&T) -> Option<String>,
) -> Option<String> {
    if let Some(r) = raw.and_then(|m| m.get(name)).and_then(Value::as_str) {
        if parse(r).as_ref() == Some(v) {
            return Some(r.to_string());
        }
    }
    canon(v)
}

const ENTRY_ORDER: [&str; 5] = [
    "MODIFIED_DATE",
    "MODIFIED_TIME",
    "AUDIO_ID",
    "TITLE",
    "ARTIST",
];
const LOCATION_ORDER: [&str; 4] = ["DIR", "FILE", "VOLUME", "VOLUMEID"];
const ALBUM_ORDER: [&str; 2] = ["TRACK", "TITLE"];
const INFO_ORDER: [&str; 21] = [
    "BITRATE",
    "GENRE",
    "LABEL",
    "COMMENT",
    "COVERARTID",
    "KEY",
    "PLAYCOUNT",
    "PLAYTIME",
    "PLAYTIME_FLOAT",
    "RANKING",
    "IMPORT_DATE",
    "LAST_PLAYED_DATE",
    "RELEASE_DATE",
    "FLAGS",
    "FILESIZE",
    "COLOR",
    "REMIXER",
    "PRODUCER",
    "MIX",
    "LOCK",
    "LOCK_MODIFICATION_TIME",
];
const TEMPO_ORDER: [&str; 2] = ["BPM", "BPM_QUALITY"];

type Pairs = Vec<(String, String)>;

/// Unmapped attributes of `el` from ext, to be overridden by `set`.
fn ext_pairs(ext: Option<&Map<String, Value>>, el: &str) -> Pairs {
    ext.and_then(|b| b.get("attrs"))
        .and_then(|a| a.get(el))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
        .collect()
}

fn set(vals: &mut Pairs, k: &str, v: Option<String>) {
    if let Some(v) = v {
        vals.retain(|(n, _)| n != k);
        vals.push((k.to_string(), v));
    }
}

fn ordered(mut vals: Pairs, order: &[&str]) -> String {
    let mut out: Pairs = Vec::new();
    for k in order {
        if let Some(p) = vals.iter().position(|(n, _)| n == k) {
            out.push(vals.remove(p));
        }
    }
    out.extend(vals);
    out.iter()
        .map(|(k, v)| format!("{k}=\"{}\"", esc(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn el_line(name: &str, vals: Pairs, order: &[&str], out: &mut Vec<String>) {
    if !vals.is_empty() {
        out.push(format!("<{name} {}></{name}>", ordered(vals, order)));
    }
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

/// One tempo and one anchor, from a grid that may have several markers.
struct Single {
    bpm: f64,
    /// Time of the beat-1 anchor, in `gapless-v1` seconds.
    anchor: f64,
    /// Why it is not exact, if it is not.
    approx: Option<String>,
}

fn segment_bpm(g: &Grid, i: usize) -> Option<f64> {
    let m = &g.markers[i];
    match (m.beats_to_next, g.markers.get(i + 1)) {
        (Some(b), Some(n)) => Some(60.0 * b as f64 / (n.time - m.time)),
        _ => m.bpm,
    }
}

fn single_tempo(g: &Grid) -> Option<Single> {
    let first = g.markers.first()?;
    let bpm = if g.markers.len() == 1 {
        first.bpm?
    } else {
        openanalysis::grid::display_bpm(g, None)?
    };
    // How far each marker is from the beat lattice of one tempo through the first marker.
    let (mut beats, mut worst) = (0u64, 0f64);
    for (i, m) in g.markers.iter().enumerate() {
        let predicted = first.time + beats as f64 * 60.0 / bpm;
        worst = worst.max((m.time - predicted).abs());
        match (m.beats_to_next, i + 1 < g.markers.len()) {
            (Some(b), true) => beats += b as u64,
            _ => break,
        }
    }
    let tempos: Vec<f64> = (0..g.markers.len())
        .filter_map(|i| segment_bpm(g, i))
        .collect();
    let (lo, hi) = tempos
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(*t), hi.max(*t)));
    // After the last marker the original keeps its own tempo; one tempo for the whole track
    // puts each beat of the next 32 a little later or earlier than that.
    let last = segment_bpm(g, g.markers.len() - 1).unwrap_or(bpm);
    let drift32 = 32.0 * (60.0 / last - 60.0 / bpm).abs() * 1000.0;
    let approx = (g.markers.len() > 1 && (worst > 0.0005 || hi - lo > 0.005)).then(|| {
        format!(
            "variable-tempo grid ({} markers, {lo:.2} to {hi:.2} BPM): Traktor holds one tempo, \
             so it is written as {bpm:.2} BPM from the first marker and the tempo changes are \
             lost; the last marker sits {:.0} ms off, and every 32 beats after it drift \
             another {drift32:.0} ms",
            g.markers.len(),
            worst * 1000.0
        )
    });
    // Traktor's anchor is beat 1 of a bar: move back to the downbeat before the marker.
    let back = (first.bar_beat.unwrap_or(1).max(1) - 1) as f64 * 60.0 / bpm;
    Some(Single {
        bpm,
        anchor: first.time - back,
        approx,
    })
}

fn cue_line(c: &Cue, idx: usize, info: &FileInfo) -> String {
    let ext = block(&c.ext);
    let type_n = match (c.kind, c.role.as_deref()) {
        (CueKind::Loop, _) => 5,
        (_, Some("fade_in")) => 1,
        (_, Some("fade_out")) => 2,
        (_, Some("load")) => 3,
        _ => ext
            .and_then(|b| b.get("TYPE"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
    };
    let start_ms = match ext.and_then(|b| b.get("start")).and_then(Value::as_str) {
        Some(s) if c.time == 0.0 => s.to_string(),
        _ => format!("{:.6}", from_gapless(c.time, info) * 1000.0),
    };
    let len_ms = c.end.map_or(0.0, |e| (e - c.time) * 1000.0);
    let mut p: Pairs = vec![
        (
            "NAME".into(),
            c.name.clone().unwrap_or_else(|| "n.n.".into()),
        ),
        ("DISPL_ORDER".into(), idx.to_string()),
        ("TYPE".into(), type_n.to_string()),
        ("START".into(), start_ms),
        ("LEN".into(), format!("{len_ms:.6}")),
        ("REPEATS".into(), "-1".into()),
        ("HOTCUE".into(), c.slot.map_or(-1, i64::from).to_string()),
    ];
    for (k, v) in ext.into_iter().flatten() {
        if k != "start" && k != "TYPE" {
            if let Some(s) = v.as_str() {
                set(&mut p, k, Some(s.to_string()));
            }
        }
    }
    format!(
        "<CUE_V2 {}></CUE_V2>",
        ordered(
            p,
            &[
                "NAME",
                "DISPL_ORDER",
                "TYPE",
                "START",
                "LEN",
                "REPEATS",
                "HOTCUE"
            ]
        )
    )
}

fn entry_xml(
    t: &Track,
    info: &FileInfo,
    out: &mut Vec<String>,
    approximated: &mut Vec<Note>,
) -> String {
    let ext = block(&t.ext);
    let raw = ext.and_then(|b| b.get("raw")).and_then(Value::as_object);
    let md = t.metadata.clone().unwrap_or_default();
    let join = |v: &Option<Vec<String>>| v.as_ref().filter(|v| !v.is_empty()).map(|v| v.join(", "));
    let an = t.analysis.as_ref();

    let mut entry = ext_pairs(ext, "ENTRY");
    set(&mut entry, "TITLE", md.title.clone());
    set(&mut entry, "ARTIST", join(&md.artists));

    let boot = ext_pairs(ext, "LOCATION")
        .into_iter()
        .find(|(k, _)| k == "VOLUME")
        .map_or_else(|| "Macintosh HD".to_string(), |(_, v)| v);
    let (volume, dir, file) = split_path(&info.path.to_string_lossy(), &boot);
    let key = format!("{volume}{dir}{file}");
    let mut location = ext_pairs(ext, "LOCATION");
    set(&mut location, "VOLUME", Some(volume));
    set(&mut location, "DIR", Some(dir));
    set(&mut location, "FILE", Some(file));

    let mut album = ext_pairs(ext, "ALBUM");
    set(&mut album, "TITLE", md.album.clone());
    set(
        &mut album,
        "TRACK",
        md.track_number.and_then(|n| {
            pick(
                raw,
                "ALBUM.TRACK",
                &n,
                |s| s.trim().parse().ok(),
                |n| Some(n.to_string()),
            )
        }),
    );

    let mut inf = ext_pairs(ext, "INFO");
    set(&mut inf, "GENRE", join(&md.genres));
    set(&mut inf, "LABEL", md.label.clone());
    set(&mut inf, "COMMENT", md.comment.clone());
    set(&mut inf, "REMIXER", join(&md.remixers));
    set(&mut inf, "PLAYCOUNT", md.play_count.map(|p| p.to_string()));
    set(
        &mut inf,
        "RANKING",
        pick(raw, "INFO.RANKING", &md.rating, parse_rating, |r| {
            r.map(|v| (v as u32 * 51).to_string())
        }),
    );
    if let Some(d) = &md.date_added {
        set(
            &mut inf,
            "IMPORT_DATE",
            pick(
                raw,
                "INFO.IMPORT_DATE",
                &d[..10.min(d.len())].to_string(),
                parse_date,
                |d| date_text(d),
            ),
        );
    }
    if let Some(d) = &md.release_date {
        set(
            &mut inf,
            "RELEASE_DATE",
            pick(raw, "INFO.RELEASE_DATE", d, parse_date, |d| date_text(d)),
        );
    }
    let key_value = an.and_then(|a| a.key.as_ref()).map(|k| k.value.clone());
    if let Some(k) = &key_value {
        set(
            &mut inf,
            "KEY",
            pick(raw, "INFO.KEY", k, key_from_open, |k| open_from_key(k)),
        );
    }

    let mut tempo = ext_pairs(ext, "TEMPO");
    let mut cues: Vec<String> = Vec::new();
    let single = an.and_then(|a| a.grid.as_ref()).and_then(single_tempo);
    match &single {
        Some(s) => {
            set(
                &mut tempo,
                "BPM",
                pick(
                    raw,
                    "TEMPO.BPM",
                    &s.bpm,
                    |s| s.trim().parse().ok(),
                    |b| Some(format!("{b:.6}")),
                ),
            );
            if let Some(why) = &s.approx {
                approximated.push(Note {
                    what: name_of(t),
                    why: why.clone(),
                });
            }
            let mut p: Pairs = vec![
                ("NAME".into(), "AutoGrid".into()),
                ("DISPL_ORDER".into(), "0".into()),
                ("TYPE".into(), "4".into()),
                ("LEN".into(), "0".into()),
                ("REPEATS".into(), "-1".into()),
                ("HOTCUE".into(), "0".into()),
            ];
            for (k, v) in ext
                .and_then(|b| b.get("grid_cue"))
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                set(&mut p, k, v.as_str().map(String::from));
            }
            set(
                &mut p,
                "START",
                Some(format!("{:.6}", from_gapless(s.anchor, info) * 1000.0)),
            );
            // Traktor 3 and later repeat the tempo in a GRID child of the grid marker.
            let grid_bpm = tempo
                .iter()
                .find(|(k, _)| k == "BPM")
                .map_or_else(|| format!("{:.6}", s.bpm), |(_, v)| v.clone());
            cues.push(format!(
                "<CUE_V2 {}><GRID BPM=\"{}\"></GRID></CUE_V2>",
                ordered(
                    p,
                    &[
                        "NAME",
                        "DISPL_ORDER",
                        "TYPE",
                        "START",
                        "LEN",
                        "REPEATS",
                        "HOTCUE"
                    ]
                ),
                esc(&grid_bpm)
            ));
        }
        None => {
            let bpm = an.and_then(|a| a.tempo.as_ref()).map(|t| t.bpm);
            set(
                &mut tempo,
                "BPM",
                bpm.and_then(|b| {
                    pick(
                        raw,
                        "TEMPO.BPM",
                        &b,
                        |s| s.trim().parse().ok(),
                        |b| Some(format!("{b:.6}")),
                    )
                }),
            );
        }
    }
    for g in ext
        .and_then(|b| b.get("grid_extra"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(m) = g.as_object() {
            let p: Pairs = m
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect();
            cues.push(format!(
                "<CUE_V2 {}></CUE_V2>",
                ordered(
                    p,
                    &[
                        "NAME",
                        "DISPL_ORDER",
                        "TYPE",
                        "START",
                        "LEN",
                        "REPEATS",
                        "HOTCUE"
                    ]
                )
            ));
        }
    }
    let base = cues.len();
    for (i, c) in t.cues.iter().flatten().enumerate() {
        cues.push(cue_line(c, base + i, info));
    }

    let mut mk = ext_pairs(ext, "MUSICAL_KEY");
    set(
        &mut mk,
        "VALUE",
        key_value.as_ref().and_then(|k| {
            pick(
                raw,
                "MUSICAL_KEY.VALUE",
                k,
                |s| s.trim().parse::<u32>().ok().and_then(key_from_value),
                |k| value_from_key(k).map(|v| v.to_string()),
            )
        }),
    );

    out.push(format!("<ENTRY {}>", ordered(entry, &ENTRY_ORDER)));
    el_line("LOCATION", location, &LOCATION_ORDER, out);
    el_line("ALBUM", album, &ALBUM_ORDER, out);
    el_line(
        "MODIFICATION_INFO",
        ext_pairs(ext, "MODIFICATION_INFO"),
        &[],
        out,
    );
    el_line("INFO", inf, &INFO_ORDER, out);
    el_line("TEMPO", tempo, &TEMPO_ORDER, out);
    el_line("LOUDNESS", ext_pairs(ext, "LOUDNESS"), &[], out);
    el_line("MUSICAL_KEY", mk, &["VALUE"], out);
    out.extend(cues);
    for x in ext
        .and_then(|b| b.get("elements"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(s) = x.as_str() {
            out.push(s.to_string());
        }
    }
    out.push("</ENTRY>".into());
    key
}

fn nodes_xml(cs: &[Collection], keys: &HashMap<&str, String>, out: &mut Vec<String>) {
    for c in cs {
        match c {
            Collection::Folder { name, children, .. } => {
                out.push(format!(
                    "<NODE TYPE=\"FOLDER\" NAME=\"{}\"><SUBNODES COUNT=\"{}\">",
                    esc(name),
                    children.len()
                ));
                nodes_xml(children, keys, out);
                out.push("</SUBNODES></NODE>".into());
            }
            Collection::Playlist {
                id, name, tracks, ..
            } => {
                let ks: Vec<&String> = tracks.iter().filter_map(|t| keys.get(t.as_str())).collect();
                out.push(format!(
                    "<NODE TYPE=\"PLAYLIST\" NAME=\"{}\"><PLAYLIST ENTRIES=\"{}\" TYPE=\"LIST\" UUID=\"{}\">",
                    esc(name),
                    ks.len(),
                    id.replace('-', "")
                ));
                for k in ks {
                    out.push(format!(
                        "<ENTRY><PRIMARYKEY TYPE=\"TRACK\" KEY=\"{}\"></PRIMARYKEY></ENTRY>",
                        esc(k)
                    ));
                }
                out.push("</PLAYLIST></NODE>".into());
            }
        }
    }
}

fn write_nml(doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
    let mut skipped = Vec::new();
    let mut written = Vec::new();
    let mut infos = Vec::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let Some(path) = t.identity.path_hints.as_ref().and_then(|p| p.first()) else {
            skipped.push(Note {
                what: name_of(t),
                why: "no audio path in identity.path_hints".into(),
            });
            continue;
        };
        match ctx.info(Path::new(path)) {
            Ok(info) => {
                written.push(i);
                infos.push(info);
            }
            Err(why) => skipped.push(Note {
                what: name_of(t),
                why,
            }),
        }
    }
    let dbl = block(&doc.ext);
    let head = dbl.and_then(|b| b.get("head")).and_then(Value::as_object);
    let ha = |k: &str, d: &str| {
        head.and_then(|h| h.get(k))
            .and_then(Value::as_str)
            .unwrap_or(d)
            .to_string()
    };
    let mut out: Vec<String> = vec![
        r#"<?xml version="1.0" encoding="UTF-8" standalone="no" ?>"#.into(),
        format!(
            "<NML VERSION=\"{}\">",
            esc(dbl
                .and_then(|b| b.get("version"))
                .and_then(Value::as_str)
                .unwrap_or("19"))
        ),
        format!(
            "<HEAD COMPANY=\"{}\" PROGRAM=\"{}\"></HEAD>",
            esc(&ha("COMPANY", "www.native-instruments.com")),
            esc(&ha("PROGRAM", "Traktor"))
        ),
        "<MUSICFOLDERS></MUSICFOLDERS>".into(),
        format!("<COLLECTION ENTRIES=\"{}\">", written.len()),
    ];
    let mut approximated = Vec::new();
    let mut key_of: Vec<String> = Vec::new();
    for (&i, info) in written.iter().zip(&infos) {
        key_of.push(entry_xml(&doc.tracks[i], info, &mut out, &mut approximated));
    }
    let keys: HashMap<&str, String> = written
        .iter()
        .zip(key_of)
        .map(|(&i, k)| (doc.tracks[i].id.as_str(), k))
        .collect();
    out.push("</COLLECTION>".into());
    out.push("<SETS ENTRIES=\"0\"></SETS>".into());
    out.push("<PLAYLISTS>".into());
    let cs = doc.collections.as_deref().unwrap_or(&[]);
    out.push(format!(
        "<NODE TYPE=\"FOLDER\" NAME=\"$ROOT\"><SUBNODES COUNT=\"{}\">",
        cs.len()
    ));
    nodes_xml(cs, &keys, &mut out);
    out.push("</SUBNODES></NODE>".into());
    out.push("</PLAYLISTS>".into());
    out.push("<INDEXING></INDEXING>".into());
    out.push("</NML>".into());
    std::fs::write(output, out.join("\n") + "\n")
        .map_err(|e| format!("{}: {e}", output.display()))?;
    Ok(WriteOutcome {
        written,
        skipped,
        approximated,
    })
}
