//! Rekordbox XML adapter (File > Export Collection in xml format).
//!
//! Mapping: `TRACK` attributes to `metadata`, `TEMPO` to grid markers, `POSITION_MARK` to
//! cues and loops, `Tonality` to the key, `PLAYLISTS` to `collections`, `Location` (a file
//! URL) to the audio file. What has no core home goes in the track's `ext` under
//! [`EXT_KEY`]: the `TrackID`, the unmapped attributes (`attrs`) and the original text of
//! values this adapter rewrites (`raw`), so a Rekordbox round trip keeps them.

use crate::probe::{Ctx, FileInfo, HeaderCase};
use crate::{ids, Adapter, Note, ReadOutcome, WriteOutcome};
use openanalysis::{
    Analysis, Audio, Collection, Cue, CueKind, Document, Generator, Grid, GridMarker, Identity,
    Key, Metadata, Source, Tempo, Track,
};
use roxmltree::Node;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const EXT_KEY: &str = "dev.openanalysis.rekordbox";

pub struct RekordboxXml;

// ---- timeline -------------------------------------------------------------------------

/// How far Rekordbox's clock runs behind `gapless-v1` for a file, in samples.
///
/// UNMEASURED. These are the offsets Hypnosis applies for its symphonia decoder (Hypnosis
/// `docs/openanalysis.md`), used until the Rekordbox click-vector XML has been measured
/// (see `tools/openanalysis-convert/timing/REKORDBOX-TIMING.md` and `tools/openanalysis-convert/timing/RESULTS.md`).
pub fn offset_samples(case: HeaderCase) -> u32 {
    match case {
        HeaderCase::NoTrimming | HeaderCase::Mp3TrustedLame | HeaderCase::Mp4Plain => 0,
        HeaderCase::Mp3Untrusted => 529,
        HeaderCase::Mp4EditList(n) | HeaderCase::Mp4ITunSmpb(n) => n,
    }
}

pub(crate) fn round(x: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (x * k).round() / k
}

/// Rekordbox seconds to `gapless-v1` seconds (may be negative: before the first sample).
pub fn to_gapless(rb: f64, case: HeaderCase, rate: u32) -> f64 {
    round(rb - offset_samples(case) as f64 / rate as f64, 6)
}

/// `gapless-v1` seconds to Rekordbox seconds.
pub fn from_gapless(spec: f64, case: HeaderCase, rate: u32) -> f64 {
    spec + offset_samples(case) as f64 / rate as f64
}

// ---- value parsers and canonical spellings --------------------------------------------

const MAJ: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
const MIN: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B",
];
const CAMELOT_MIN: [&str; 12] = [
    "G#", "Eb", "Bb", "F", "C", "G", "D", "A", "E", "B", "F#", "C#",
];
const CAMELOT_MAJ: [&str; 12] = [
    "B", "F#", "Db", "Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E",
];

/// `Am`, `C#m`, `Db`, `F# minor`, `8A`, `8B` to the spec's canonical `A:minor`.
pub(crate) fn parse_key(s: &str) -> Option<String> {
    let s = s.trim();
    if let Some(letter) = s
        .chars()
        .last()
        .filter(|c| matches!(c, 'A' | 'B' | 'a' | 'b'))
    {
        if let Ok(n) = s[..s.len() - 1].parse::<usize>() {
            if (1..=12).contains(&n) {
                return Some(if letter.eq_ignore_ascii_case(&'a') {
                    format!("{}:minor", CAMELOT_MIN[n - 1])
                } else {
                    format!("{}:major", CAMELOT_MAJ[n - 1])
                });
            }
        }
    }
    let mut ch = s.chars();
    let base = match ch.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut rest = ch.as_str();
    let mut pc = base;
    if let Some(r) = rest.strip_prefix(['#', '\u{266f}']) {
        pc += 1;
        rest = r;
    } else if let Some(r) = rest.strip_prefix(['b', '\u{266d}']) {
        pc += 11;
        rest = r;
    }
    let pc = pc % 12;
    let rest = rest.trim();
    if rest == "M" || matches!(rest.to_ascii_lowercase().as_str(), "" | "maj" | "major") {
        Some(format!("{}:major", MAJ[pc]))
    } else if matches!(rest.to_ascii_lowercase().as_str(), "m" | "min" | "minor") {
        Some(format!("{}:minor", MIN[pc]))
    } else {
        None
    }
}

/// `A:minor` to Rekordbox's `Am`.
pub(crate) fn key_text(canonical: &str) -> Option<String> {
    let (note, mode) = canonical.split_once(':')?;
    match mode {
        "minor" => Some(format!("{note}m")),
        "major" => Some(note.to_string()),
        _ => None,
    }
}

pub(crate) type Pair = (Option<u32>, Option<u32>);

pub(crate) fn parse_pair(s: &str) -> Option<Pair> {
    let (a, b) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    // 0 means "unset" in tags; the spec wants 1 or more and number <= total.
    let n: u32 = a.trim().parse().ok().filter(|n| *n >= 1)?;
    let t = match b {
        Some(b) => Some(
            b.trim()
                .parse::<u32>()
                .ok()
                .filter(|t| *t >= 1 && n <= *t)?,
        ),
        None => None,
    };
    Some((Some(n), t))
}

pub(crate) fn pair_text(p: &Pair) -> Option<String> {
    p.0.map(|n| n.to_string())
}

pub(crate) type Year = (Option<u32>, Option<String>);

pub(crate) fn is_full_date(s: &str) -> bool {
    let b = s.as_bytes();
    if !(b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && s.chars()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()))
    {
        return false;
    }
    let (y, m, d): (u32, u32, u32) = match (s[..4].parse(), s[5..7].parse(), s[8..].parse()) {
        (Ok(y), Ok(m), Ok(d)) => (y, m, d),
        _ => return false,
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d)
}

/// A real calendar date maps to `release_date` and `year`. A year alone, or a
/// date that is not a real one (`2024-00-00`), keeps only the leading year;
/// the raw text stays in ext so the write leg restores it. Anything else is
/// not mapped.
pub(crate) fn parse_year(s: &str) -> Option<Year> {
    if is_full_date(s) {
        return Some((s[..4].parse().ok(), Some(s.to_string())));
    }
    let t = s.trim();
    if let Ok(y) = t.parse::<u32>() {
        return (y <= 9999).then_some((Some(y), None));
    }
    let b = t.as_bytes();
    if b.len() >= 5 && b[4] == b'-' && b[..4].iter().all(u8::is_ascii_digit) {
        return Some((t[..4].parse().ok(), None));
    }
    None
}

pub(crate) fn year_text(y: &Year) -> Option<String> {
    y.1.clone().or(y.0.map(|v| v.to_string()))
}

pub(crate) fn parse_date_added(s: &str) -> Option<String> {
    is_full_date(s.get(..10)?).then(|| format!("{}T00:00:00Z", &s[..10]))
}

fn parse_rating(s: &str) -> Option<Option<u8>> {
    let r: u32 = s.trim().parse().ok()?;
    Some((r > 0).then(|| ((r + 25) / 51).clamp(1, 5) as u8))
}

pub(crate) fn parse_colour(s: &str) -> Option<String> {
    let h = s
        .trim()
        .strip_prefix("0x")
        .or_else(|| s.trim().strip_prefix('#'))?;
    (h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", h.to_ascii_lowercase()))
}

pub(crate) fn colour_text(c: &str) -> Option<String> {
    Some(format!(
        "0x{}",
        c.trim_start_matches('#').to_ascii_uppercase()
    ))
}

fn parse_rgb(n: Node) -> Option<String> {
    let c = |k: &str| n.attribute(k)?.trim().parse::<u8>().ok();
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        c("Red")?,
        c("Green")?,
        c("Blue")?
    ))
}

fn file_url_to_path(url: &str) -> PathBuf {
    let rest = url
        .strip_prefix("file://localhost")
        .or_else(|| url.strip_prefix("file://"))
        .unwrap_or(url);
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&out).into_owned();
    let drive = s.len() >= 3 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':';
    PathBuf::from(if drive { s[1..].to_string() } else { s })
}

fn path_to_file_url(p: &str) -> String {
    let mut out = String::from("file://localhost");
    if !p.starts_with('/') {
        out.push('/');
    }
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether XML 1.0 can hold `c`: tab, line feed, carriage return and everything from space up,
/// except U+FFFE and U+FFFF. (C1 controls U+0080 to U+009F are allowed, and real tags carry
/// them as mojibake.)
pub(crate) fn xml_char_ok(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
}

/// Escapes text for an XML attribute or element. Characters XML 1.0 cannot hold are dropped:
/// the loss report lists the value, because reading the file back differs from the document.
pub(crate) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars().filter(|c| xml_char_ok(*c)) {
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

// ---- read -----------------------------------------------------------------------------

/// Reads attributes of a node, remembering which were mapped, the original text of values
/// that would not survive a rewrite, and the attributes that could not be mapped.
pub(crate) struct Attrs<'a, 'i> {
    pub(crate) node: Node<'a, 'i>,
    pub(crate) used: HashSet<&'static str>,
    pub(crate) raw: Map<String, Value>,
    pub(crate) extra: Map<String, Value>,
}

impl<'a, 'i> Attrs<'a, 'i> {
    pub(crate) fn new(node: Node<'a, 'i>) -> Self {
        Attrs {
            node,
            used: HashSet::new(),
            raw: Map::new(),
            extra: Map::new(),
        }
    }

    pub(crate) fn get<T: PartialEq>(
        &mut self,
        name: &'static str,
        parse: impl Fn(&str) -> Option<T>,
        canon: impl Fn(&T) -> Option<String>,
    ) -> Option<T> {
        self.used.insert(name);
        let raw = self.node.attribute(name)?;
        match parse(raw) {
            Some(v) => {
                if canon(&v).as_deref() != Some(raw) {
                    self.raw.insert(name.into(), raw.into());
                }
                Some(v)
            }
            None => {
                self.extra.insert(name.into(), raw.into());
                None
            }
        }
    }

    pub(crate) fn text(&mut self, name: &'static str) -> Option<String> {
        self.get(
            name,
            |s| (!s.is_empty()).then(|| s.to_string()),
            |s| Some(s.clone()),
        )
    }

    pub(crate) fn finish(mut self) -> (Map<String, Value>, Map<String, Value>) {
        for a in self.node.attributes() {
            if !self.used.contains(a.name()) {
                self.extra.insert(a.name().into(), a.value().into());
            }
        }
        (self.extra, self.raw)
    }
}

pub(crate) fn source(app_version: &Option<String>) -> Source {
    {
        let mut v = Source::new("import".into());
        v.app = Some("rekordbox".into());
        v.app_version = app_version.clone();
        v
    }
}

fn label(n: Node) -> String {
    let a = n.attribute("Artist").filter(|s| !s.is_empty());
    let t = n.attribute("Name").filter(|s| !s.is_empty());
    match (a, t) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (None, Some(t)) => t.to_string(),
        _ => n
            .attribute("Location")
            .or(n.attribute("TrackID"))
            .unwrap_or("(unnamed track)")
            .to_string(),
    }
}

pub(crate) struct Row {
    pub(crate) inizio: f64,
    pub(crate) bpm: f64,
    pub(crate) meter: Option<u32>,
    pub(crate) beat: u32,
}

struct Marker {
    time: f64,
    beats_to_next: Option<u32>,
    bpm: Option<f64>,
    bar_beat: u32,
    meter: u32,
}

/// The grid from `TEMPO` rows, or why there is none.
pub(crate) fn build_grid(
    rows: &mut Vec<Row>,
    case: HeaderCase,
    rate: u32,
    app: &Option<String>,
    issues: &mut Vec<String>,
) -> Option<Grid> {
    rows.sort_by(|a, b| a.inizio.total_cmp(&b.inizio));
    let before = rows.len();
    rows.dedup_by(|b, a| b.inizio <= a.inizio);
    if rows.len() != before {
        issues.push("TEMPO rows at the same position: kept the first".into());
    }
    let n = rows.len();
    if n == 0 {
        return None;
    }
    let mut markers: Vec<Marker> = Vec::new();
    let mut meter = 4u32;
    for (i, r) in rows.iter().enumerate() {
        if !(20.0..=999.0).contains(&r.bpm) {
            issues.push(format!("grid dropped: tempo {} is outside 20-999", r.bpm));
            return None;
        }
        meter = r.meter.unwrap_or(meter);
        let time = to_gapless(r.inizio, case, rate);
        let beats_to_next = rows
            .get(i + 1)
            .map(|next| (((next.inizio - r.inizio) * r.bpm / 60.0).round() as u32).max(1));
        if let Some(b) = beats_to_next {
            let tempo = 60.0 * b as f64 / (rows[i + 1].inizio - r.inizio);
            if !(20.0..=999.0).contains(&tempo) {
                issues.push(format!(
                    "grid dropped: derived tempo {tempo:.1} is outside 20-999"
                ));
                return None;
            }
        }
        markers.push(Marker {
            time,
            beats_to_next,
            bpm: beats_to_next.is_none().then_some(r.bpm),
            bar_beat: r.beat.max(1),
            meter,
        });
    }
    // Before t = 0 (spec section 4): move the marker forward by whole beats.
    while markers[0].time < 0.0 {
        let m1 = markers.get(1).map(|m| m.time);
        let m0 = &mut markers[0];
        let step = match (m0.beats_to_next, m1) {
            (Some(b), Some(t1)) => (t1 - m0.time) / b as f64,
            _ => 60.0 / m0.bpm.unwrap_or(120.0),
        };
        m0.time = round(m0.time + step, 6);
        m0.bar_beat = m0.bar_beat % m0.meter + 1;
        if let Some(b) = m0.beats_to_next.as_mut() {
            *b -= 1;
            if *b == 0 {
                markers.remove(0);
            }
        }
    }
    let first_meter = markers[0].meter;
    let mut prev = first_meter;
    let markers = markers
        .into_iter()
        .map(|m| {
            let over = (m.meter != prev).then_some(m.meter);
            prev = m.meter;
            {
                let mut v = GridMarker::new(m.time);
                v.beats_to_next = m.beats_to_next;
                v.bpm = m.bpm;
                v.bar_beat = (m.bar_beat != 1).then_some(m.bar_beat);
                v.beats_per_bar = over;
                v
            }
        })
        .collect();
    Some({
        let mut v = Grid::new(markers);
        v.beats_per_bar = (first_meter != 4).then_some(first_meter);
        v.source = Some(source(app));
        v
    })
}

fn read_track(
    n: Node,
    ctx: &mut Ctx,
    app: &Option<String>,
    issues: &mut Vec<Note>,
) -> Result<(Track, Option<String>), Note> {
    let skip = |why: String| Note {
        what: label(n),
        why,
    };
    let loc = n
        .attribute("Location")
        .filter(|l| !l.is_empty())
        .ok_or_else(|| skip("no Location".into()))?;
    let info = ctx.info(&file_url_to_path(loc)).map_err(skip)?;
    let mut a = Attrs::new(n);
    a.used.insert("Location");
    a.used.insert("Size");
    let track_id = a.text("TrackID");
    let rate = a.get(
        "SampleRate",
        |s| s.trim().parse::<u32>().ok().filter(|r| *r > 0),
        |r| Some(r.to_string()),
    );
    let sr = rate.unwrap_or(44100);
    let mut note = |what: &str| {
        issues.push(Note {
            what: label(n),
            why: what.to_string(),
        })
    };

    let artist = a.text("Artist");
    let genre = a.text("Genre");
    let remixer = a.text("Remixer");
    let tn = a.get("TrackNumber", parse_pair, pair_text);
    let disc = a.get("DiscNumber", parse_pair, pair_text);
    let year = a.get("Year", parse_year, year_text);
    let rating = a
        .get("Rating", parse_rating, |r| {
            r.map(|v| (v as u32 * 51).to_string())
        })
        .flatten();
    let md = {
        let mut v = Metadata::default();
        v.title = a.text("Name");
        v.artists = artist.map(|s| vec![s]);
        v.remixers = remixer.map(|s| vec![s]);
        v.album = a.text("Album");
        v.genres = genre.map(|s| vec![s]);
        v.label = a.text("Label");
        v.year = year.as_ref().and_then(|y| y.0);
        v.release_date = year.and_then(|y| y.1);
        v.track_number = tn.and_then(|p| p.0);
        v.track_total = tn.and_then(|p| p.1);
        v.disc_number = disc.and_then(|p| p.0);
        v.disc_total = disc.and_then(|p| p.1);
        v.comment = a.text("Comments");
        v.rating = rating;
        v.color = a.get("Colour", parse_colour, |c| colour_text(c));
        v.date_added = a.get("DateAdded", parse_date_added, |d| Some(d[..10].to_string()));
        v.play_count = a.get(
            "PlayCount",
            |s| s.trim().parse::<u64>().ok(),
            |v| Some(v.to_string()),
        );
        v
    };
    let key = a.get("Tonality", parse_key, |k| key_text(k));
    let avg = {
        a.used.insert("AverageBpm");
        n.attribute("AverageBpm")
    };

    let mut rows = Vec::new();
    let mut cues: Vec<Cue> = Vec::new();
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "TEMPO" => {
                let f = |k: &str| c.attribute(k)?.trim().parse::<f64>().ok();
                match (f("Inizio"), f("Bpm")) {
                    (Some(inizio), Some(bpm)) => rows.push(Row {
                        inizio,
                        bpm,
                        meter: c
                            .attribute("Metro")
                            .and_then(|m| m.split('/').next()?.trim().parse().ok())
                            .filter(|m| *m > 0),
                        beat: c
                            .attribute("Battito")
                            .and_then(|b| b.trim().parse().ok())
                            .unwrap_or(1),
                    }),
                    _ => note("TEMPO row without a readable Inizio and Bpm: dropped"),
                }
            }
            "POSITION_MARK" => match read_cue(c, info.case, sr, app) {
                Ok(cue) => cues.push(cue),
                Err(why) => note(&why),
            },
            _ => {}
        }
    }
    let mut grid_issues = Vec::new();
    let grid = build_grid(&mut rows, info.case, sr, app, &mut grid_issues);
    for g in grid_issues {
        note(&g);
    }
    let mut extra_late: Vec<(&str, String)> = Vec::new();
    let derived_avg = grid
        .as_ref()
        .and_then(|g| openanalysis::grid::display_bpm(g, None))
        .map(|b| format!("{b:.2}"));
    let tempo = match (&grid, avg.map(|s| (s, s.trim().parse::<f64>().ok()))) {
        (None, Some((_, Some(b)))) if (20.0..=999.0).contains(&b) => Some({
            let mut v = Tempo::new(b);
            v.source = Some(source(app));
            v
        }),
        // With a grid, AverageBpm is the grid's own display tempo: the writer derives it again.
        (Some(_), Some((s, _))) if derived_avg.as_deref() == Some(s) => None,
        (_, Some((s, _))) => {
            extra_late.push(("AverageBpm", s.to_string()));
            None
        }
        _ => None,
    };
    cues.sort_by(|x, y| x.time.total_cmp(&y.time).then(x.slot.cmp(&y.slot)));
    let mut slots = HashSet::new();
    let mut load = false;
    cues.retain_mut(|c| {
        if let Some(s) = c.slot {
            if !slots.insert(s) {
                note(&format!("second cue on pad {s}: dropped"));
                return false;
            }
        }
        if c.role.as_deref() == Some("load") {
            if load {
                note("second load cue: dropped");
                return false;
            }
            load = true;
        }
        true
    });

    let (mut attrs, raw) = a.finish();
    for (k, v) in extra_late {
        attrs.insert(k.into(), v.into());
    }
    let mut ext = Map::new();
    let mut block = Map::new();
    if let Some(t) = &track_id {
        block.insert("track_id".into(), t.clone().into());
    }
    if !attrs.is_empty() {
        block.insert("attrs".into(), Value::Object(attrs));
    }
    if !raw.is_empty() {
        block.insert("raw".into(), Value::Object(raw));
    }
    if !block.is_empty() {
        ext.insert(EXT_KEY.into(), Value::Object(block));
    }
    let has_analysis = grid.is_some() || tempo.is_some() || key.is_some();
    let t = {
        let mut v = Track::new(ids::new_id(), {
            let mut v = Identity::default();
            v.audio_sha256 = info.audio_sha256.clone();
            v.file_sha256 = info.file_sha256.clone();
            v.size_bytes = Some(info.size_bytes);
            v.path_hints = Some(vec![file_url_to_path(loc).to_string_lossy().into_owned()]);
            v
        });
        v.audio = Some({
            let mut v = Audio::new("gapless-v1".into());
            v.container = Some(info.container.into());
            v.sample_rate = rate;
            v
        });
        v.metadata = Some(md);
        v.analysis = has_analysis.then(|| {
            let mut v = Analysis::default();
            v.grid = grid;
            v.tempo = tempo;
            v.key = key.map(|k| {
                let mut v = Key::new(k);
                v.source = Some(source(app));
                v
            });
            v
        });
        v.cues = (!cues.is_empty()).then_some(cues);
        v.ext = (!ext.is_empty()).then_some(ext);
        v
    };
    Ok((t, track_id))
}

fn read_cue(c: Node, case: HeaderCase, rate: u32, app: &Option<String>) -> Result<Cue, String> {
    let start_raw = c
        .attribute("Start")
        .ok_or("POSITION_MARK without Start: dropped")?;
    let start: f64 = start_raw
        .trim()
        .parse()
        .map_err(|_| format!("POSITION_MARK Start {start_raw:?} is not a number: dropped"))?;
    let num: i64 = c
        .attribute("Num")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(-1);
    let kind_n: i64 = c
        .attribute("Type")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let mut extra = Map::new();
    let spec = to_gapless(start, case, rate);
    let time = if spec < 0.0 {
        extra.insert("start".into(), start_raw.into());
        0.0
    } else {
        spec
    };
    let end = match c
        .attribute("End")
        .and_then(|v| v.trim().parse::<f64>().ok())
    {
        Some(e) if kind_n == 4 || c.attribute("End").is_some() => {
            let e = to_gapless(e, case, rate);
            if e <= time {
                return Err("loop that ends before it starts: dropped".into());
            }
            Some(e)
        }
        _ => None,
    };
    let is_loop = kind_n == 4;
    if is_loop && end.is_none() {
        return Err("loop without an End: dropped".into());
    }
    let role = match kind_n {
        1 => Some("fade_in"),
        2 => Some("fade_out"),
        3 => Some("load"),
        _ => None,
    };
    for a in c.attributes() {
        if ![
            "Name", "Type", "Start", "End", "Num", "Red", "Green", "Blue",
        ]
        .contains(&a.name())
        {
            extra.insert(a.name().into(), a.value().into());
        }
    }
    Ok({
        let mut v = Cue::new(if is_loop { CueKind::Loop } else { CueKind::Cue }, time);
        v.end = if is_loop { end } else { None };
        v.slot = (num >= 0).then_some(num as u32);
        v.role = if is_loop {
            None
        } else {
            role.map(String::from)
        };
        v.name = c
            .attribute("Name")
            .filter(|s| !s.is_empty())
            .map(String::from);
        v.color = parse_rgb(c);
        v.source = Some(source(app));
        v.ext = (!extra.is_empty())
            .then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(extra))]));
        v
    })
}

fn read_nodes(
    parent: Node,
    by_key: &HashMap<String, String>,
    by_loc: &HashMap<PathBuf, String>,
    dropped: &mut usize,
) -> Vec<Collection> {
    let mut out = Vec::new();
    for n in parent.children().filter(|c| c.has_tag_name("NODE")) {
        let name = n.attribute("Name").unwrap_or("").to_string();
        let id = ids::new_id();
        if n.attribute("Type") == Some("0") {
            out.push(Collection::folder(
                id,
                name,
                read_nodes(n, by_key, by_loc, dropped),
            ));
        } else {
            let by_location = n.attribute("KeyType") == Some("1");
            let mut tracks = Vec::new();
            for t in n.children().filter(|c| c.has_tag_name("TRACK")) {
                let Some(k) = t.attribute("Key") else {
                    continue;
                };
                let hit = if by_location {
                    by_loc.get(&file_url_to_path(k))
                } else {
                    by_key.get(k)
                };
                match hit {
                    Some(id) => tracks.push(id.clone()),
                    None => *dropped += 1,
                }
            }
            out.push(Collection::playlist(id, name, tracks));
        }
    }
    out
}

impl Adapter for RekordboxXml {
    fn name(&self) -> &'static str {
        "rekordbox-xml"
    }

    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
        let text =
            std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
        let xml = roxmltree::Document::parse(&text)
            .map_err(|e| format!("{}: not valid XML: {e}", input.display()))?;
        let root = xml.root_element();
        if !root.has_tag_name("DJ_PLAYLISTS") {
            return Err(format!(
                "{}: not a Rekordbox XML export (root element is <{}>)",
                input.display(),
                root.tag_name().name()
            ));
        }
        let product = root.children().find(|c| c.has_tag_name("PRODUCT"));
        let app_version = product
            .and_then(|p| p.attribute("Version"))
            .map(String::from);
        let mut tracks = Vec::new();
        let mut skipped = Vec::new();
        let mut issues = Vec::new();
        let mut by_key = HashMap::new();
        let mut by_loc = HashMap::new();
        let mut total = 0;
        let collection = root.children().find(|c| c.has_tag_name("COLLECTION"));
        for n in collection
            .into_iter()
            .flat_map(|c| c.children())
            .filter(|c| c.has_tag_name("TRACK"))
        {
            total += 1;
            match read_track(n, ctx, &app_version, &mut issues) {
                Ok((t, tid)) => {
                    if let Some(tid) = tid {
                        if by_key.insert(tid.clone(), t.id.clone()).is_some() {
                            issues.push(Note {
                                what: label(n),
                                why: format!("TrackID {tid} appears twice: playlists use the last"),
                            });
                        }
                    }
                    if let Some(p) = t.identity.path_hints.as_ref().and_then(|p| p.first()) {
                        by_loc.insert(PathBuf::from(p), t.id.clone());
                    }
                    tracks.push(t);
                }
                Err(note) => skipped.push(note),
            }
        }
        let mut dropped = 0;
        let mut collections = Vec::new();
        if let Some(pl) = root.children().find(|c| c.has_tag_name("PLAYLISTS")) {
            let top: Vec<Node> = pl.children().filter(|c| c.has_tag_name("NODE")).collect();
            collections = match top.as_slice() {
                [only]
                    if only.attribute("Name") == Some("ROOT")
                        && only.attribute("Type") == Some("0") =>
                {
                    read_nodes(*only, &by_key, &by_loc, &mut dropped)
                }
                _ => read_nodes(pl, &by_key, &by_loc, &mut dropped),
            };
        }
        if dropped > 0 {
            issues.push(Note {
                what: "playlists".into(),
                why: format!("{dropped} entries point at skipped tracks: dropped"),
            });
        }
        let mut block = Map::new();
        if let Some(p) = product {
            let attrs: Map<String, Value> = p
                .attributes()
                .map(|a| (a.name().to_string(), a.value().into()))
                .collect();
            block.insert("product".into(), Value::Object(attrs));
        }
        if let Some(v) = root.attribute("Version") {
            block.insert("version".into(), v.into());
        }
        let doc = {
            let mut v = Document::new("openanalysis".into(), "1.0".into(), tracks);
            v.generator = Some({
                let mut v = Generator::new("openanalysis-convert".into());
                v.version = Some(env!("CARGO_PKG_VERSION").into());
                v
            });
            v.collections = (!collections.is_empty()).then_some(collections);
            v.ext = (!block.is_empty())
                .then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(block))]));
            v
        };
        Ok(ReadOutcome {
            doc,
            total,
            skipped,
            issues,
        })
    }

    fn write(&self, doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
        write_xml(doc, output, ctx)
    }
}

// ---- write ----------------------------------------------------------------------------

fn block(ext: &Option<Map<String, Value>>) -> Option<&Map<String, Value>> {
    ext.as_ref()?.get(EXT_KEY)?.as_object()
}

/// The original text when it still means the same value, else the canonical text.
pub(crate) fn pick<T: PartialEq>(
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

const ORDER: [&str; 27] = [
    "TrackID",
    "Name",
    "Artist",
    "Composer",
    "Album",
    "Grouping",
    "Genre",
    "Kind",
    "Size",
    "TotalTime",
    "DiscNumber",
    "TrackNumber",
    "Year",
    "AverageBpm",
    "DateAdded",
    "BitRate",
    "SampleRate",
    "Comments",
    "PlayCount",
    "LastPlayed",
    "Rating",
    "Location",
    "Remixer",
    "Tonality",
    "Label",
    "Mix",
    "Colour",
];

fn attr_line(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"", esc(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn kind_text(container: &str, path: &str) -> Option<String> {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    Some(
        match (container, ext.as_str()) {
            ("mp3", _) => "MP3 File",
            ("flac", _) => "FLAC File",
            ("wav", _) => "WAV File",
            ("aiff", _) => "AIFF File",
            ("mp4", "m4a") => "M4A File",
            ("mp4", _) => "MP4 File",
            _ => return None,
        }
        .into(),
    )
}

fn set(vals: &mut Vec<(String, String)>, k: &str, v: Option<String>) {
    if let Some(v) = v {
        vals.retain(|(n, _)| n != k);
        vals.push((k.to_string(), v));
    }
}

fn track_xml(t: &Track, track_id: u64, info: &FileInfo, out: &mut Vec<String>) {
    let ext = block(&t.ext);
    let raw = ext.and_then(|b| b.get("raw")).and_then(Value::as_object);
    let md = t.metadata.clone().unwrap_or_default();
    let rate = t.audio.as_ref().and_then(|a| a.sample_rate);
    let sr = rate.unwrap_or(44100);
    let join = |v: &Option<Vec<String>>| v.as_ref().filter(|v| !v.is_empty()).map(|v| v.join(", "));
    let mut vals: Vec<(String, String)> = Vec::new();
    if let Some(a) = ext.and_then(|b| b.get("attrs")).and_then(Value::as_object) {
        for (k, v) in a {
            if let Some(s) = v.as_str() {
                vals.push((k.clone(), s.to_string()));
            }
        }
    }
    set(&mut vals, "TrackID", Some(track_id.to_string()));
    set(&mut vals, "Name", md.title.clone());
    set(&mut vals, "Artist", join(&md.artists));
    set(&mut vals, "Album", md.album.clone());
    set(&mut vals, "Genre", join(&md.genres));
    set(&mut vals, "Remixer", join(&md.remixers));
    set(&mut vals, "Label", md.label.clone());
    set(&mut vals, "Comments", md.comment.clone());
    set(&mut vals, "Size", Some(info.size_bytes.to_string()));
    if !vals.iter().any(|(k, _)| k == "Kind") {
        set(
            &mut vals,
            "Kind",
            kind_text(info.container, &info.path.to_string_lossy()),
        );
    }
    let pair = |n: Option<u32>, t: Option<u32>| (n, t);
    set(
        &mut vals,
        "TrackNumber",
        pick(
            raw,
            "TrackNumber",
            &pair(md.track_number, md.track_total),
            parse_pair,
            pair_text,
        ),
    );
    set(
        &mut vals,
        "DiscNumber",
        pick(
            raw,
            "DiscNumber",
            &pair(md.disc_number, md.disc_total),
            parse_pair,
            pair_text,
        ),
    );
    set(
        &mut vals,
        "Year",
        pick(
            raw,
            "Year",
            &(md.year, md.release_date.clone()),
            parse_year,
            year_text,
        ),
    );
    if let Some(d) = &md.date_added {
        set(
            &mut vals,
            "DateAdded",
            pick(raw, "DateAdded", d, parse_date_added, |d| {
                Some(d.get(..10)?.to_string())
            }),
        );
    }
    set(&mut vals, "SampleRate", rate.map(|r| r.to_string()));
    set(&mut vals, "PlayCount", md.play_count.map(|p| p.to_string()));
    set(
        &mut vals,
        "Rating",
        pick(raw, "Rating", &md.rating, parse_rating, |r| {
            r.map(|v| (v as u32 * 51).to_string())
        }),
    );
    if let Some(c) = &md.color {
        set(
            &mut vals,
            "Colour",
            pick(raw, "Colour", c, parse_colour, |c| colour_text(c)),
        );
    }
    let an = t.analysis.as_ref();
    if let Some(k) = an.and_then(|a| a.key.as_ref()) {
        set(
            &mut vals,
            "Tonality",
            pick(raw, "Tonality", &k.value, parse_key, |k| key_text(k)),
        );
    }
    let bpm = an.and_then(|a| {
        a.grid
            .as_ref()
            .and_then(|g| openanalysis::grid::display_bpm(g, None))
            .or(a.tempo.as_ref().map(|t| t.bpm))
    });
    if !vals.iter().any(|(k, _)| k == "AverageBpm") {
        set(&mut vals, "AverageBpm", bpm.map(|b| format!("{b:.2}")));
    }
    set(
        &mut vals,
        "Location",
        Some(path_to_file_url(&info.path.to_string_lossy())),
    );

    let mut ordered: Vec<(String, String)> = Vec::new();
    for k in ORDER {
        if let Some(p) = vals.iter().position(|(n, _)| n == k) {
            ordered.push(vals.remove(p));
        }
    }
    ordered.extend(vals);

    let mut children: Vec<String> = Vec::new();
    if let Some(g) = an.and_then(|a| a.grid.as_ref()) {
        let mut meter = g.beats_per_bar.unwrap_or(4);
        for (i, m) in g.markers.iter().enumerate() {
            meter = m.beats_per_bar.unwrap_or(meter);
            let bpm = match (m.beats_to_next, g.markers.get(i + 1)) {
                (Some(b), Some(n)) => 60.0 * b as f64 / (n.time - m.time),
                _ => m.bpm.unwrap_or(0.0),
            };
            children.push(format!(
                "      <TEMPO Inizio=\"{:.3}\" Bpm=\"{bpm:.2}\" Metro=\"{meter}/4\" Battito=\"{}\"/>",
                from_gapless(m.time, info.case, sr),
                m.bar_beat.unwrap_or(1)
            ));
        }
    }
    for c in t.cues.iter().flatten() {
        let type_n = match (c.kind, c.role.as_deref()) {
            (CueKind::Loop, _) => 4,
            (_, Some("fade_in")) => 1,
            (_, Some("fade_out")) => 2,
            (_, Some("load")) => 3,
            _ => 0,
        };
        let cue_ext = block(&c.ext);
        let start = match cue_ext.and_then(|b| b.get("start")).and_then(Value::as_str) {
            Some(s) if c.time == 0.0 => s.to_string(),
            _ => format!("{:.3}", from_gapless(c.time, info.case, sr)),
        };
        let mut p: Vec<(String, String)> = vec![
            ("Name".into(), c.name.clone().unwrap_or_default()),
            ("Type".into(), type_n.to_string()),
            ("Start".into(), start),
        ];
        if let Some(e) = c.end {
            p.push((
                "End".into(),
                format!("{:.3}", from_gapless(e, info.case, sr)),
            ));
        }
        p.push(("Num".into(), c.slot.map_or(-1, i64::from).to_string()));
        if let Some(h) = c
            .color
            .as_deref()
            .map(|h| h.trim_start_matches('#'))
            .filter(|h| h.len() == 6)
        {
            for (k, r) in [("Red", 0..2), ("Green", 2..4), ("Blue", 4..6)] {
                p.push((
                    k.into(),
                    u8::from_str_radix(&h[r], 16).unwrap_or(0).to_string(),
                ));
            }
        }
        for (k, v) in cue_ext.into_iter().flatten() {
            if k != "start" {
                if let Some(s) = v.as_str() {
                    p.push((k.clone(), s.to_string()));
                }
            }
        }
        children.push(format!("      <POSITION_MARK {}/>", attr_line(&p)));
    }
    if children.is_empty() {
        out.push(format!("    <TRACK {}/>", attr_line(&ordered)));
    } else {
        out.push(format!("    <TRACK {}>", attr_line(&ordered)));
        out.extend(children);
        out.push("    </TRACK>".into());
    }
}

fn nodes_xml(cs: &[Collection], keys: &HashMap<&str, u64>, depth: usize, out: &mut Vec<String>) {
    let pad = "  ".repeat(depth);
    for c in cs {
        match c {
            Collection::Folder { name, children, .. } => {
                out.push(format!(
                    "{pad}<NODE Type=\"0\" Name=\"{}\" Count=\"{}\">",
                    esc(name),
                    children.len()
                ));
                nodes_xml(children, keys, depth + 1, out);
                out.push(format!("{pad}</NODE>"));
            }
            Collection::Playlist { name, tracks, .. } => {
                let ks: Vec<u64> = tracks
                    .iter()
                    .filter_map(|t| keys.get(t.as_str()).copied())
                    .collect();
                out.push(format!(
                    "{pad}<NODE Name=\"{}\" Type=\"1\" KeyType=\"0\" Entries=\"{}\">",
                    esc(name),
                    ks.len()
                ));
                for k in ks {
                    out.push(format!("{pad}  <TRACK Key=\"{k}\"/>"));
                }
                out.push(format!("{pad}</NODE>"));
            }
            _ => {}
        }
    }
}

fn write_xml(doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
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
    // TrackIDs: keep the ones Rekordbox gave, number the rest.
    let mut used: HashSet<u64> = HashSet::new();
    let mut ids: Vec<Option<u64>> = written
        .iter()
        .map(|&i| {
            let id = block(&doc.tracks[i].ext)
                .and_then(|b| b.get("track_id"))
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok());
            id.filter(|v| used.insert(*v))
        })
        .collect();
    let mut next = used.iter().max().copied().unwrap_or(0) + 1;
    let ids: Vec<u64> = ids
        .iter_mut()
        .map(|o| {
            o.unwrap_or_else(|| {
                let v = next;
                next += 1;
                v
            })
        })
        .collect();
    let keys: HashMap<&str, u64> = written
        .iter()
        .zip(&ids)
        .map(|(&i, &k)| (doc.tracks[i].id.as_str(), k))
        .collect();

    let dbl = block(&doc.ext);
    let product = dbl
        .and_then(|b| b.get("product"))
        .and_then(Value::as_object);
    let pa = |k: &str, d: &str| {
        product
            .and_then(|p| p.get(k))
            .and_then(Value::as_str)
            .unwrap_or(d)
            .to_string()
    };
    let mut out: Vec<String> = vec![
        r#"<?xml version="1.0" encoding="UTF-8"?>"#.into(),
        format!(
            "<DJ_PLAYLISTS Version=\"{}\">",
            esc(dbl
                .and_then(|b| b.get("version"))
                .and_then(Value::as_str)
                .unwrap_or("1.0.0"))
        ),
        format!(
            "  <PRODUCT Name=\"{}\" Version=\"{}\" Company=\"{}\"/>",
            esc(&pa("Name", "rekordbox")),
            esc(&pa("Version", "6.0.0")),
            esc(&pa("Company", "Pioneer DJ"))
        ),
        format!("  <COLLECTION Entries=\"{}\">", written.len()),
    ];
    for ((&i, info), &id) in written.iter().zip(&infos).zip(&ids) {
        track_xml(&doc.tracks[i], id, info, &mut out);
    }
    out.push("  </COLLECTION>".into());
    out.push("  <PLAYLISTS>".into());
    let cs = doc.collections.as_deref().unwrap_or(&[]);
    out.push(format!(
        "    <NODE Type=\"0\" Name=\"ROOT\" Count=\"{}\">",
        cs.len()
    ));
    nodes_xml(cs, &keys, 3, &mut out);
    out.push("    </NODE>".into());
    out.push("  </PLAYLISTS>".into());
    out.push("</DJ_PLAYLISTS>".into());
    std::fs::write(output, out.join("\n") + "\n")
        .map_err(|e| format!("{}: {e}", output.display()))?;
    Ok(WriteOutcome {
        written,
        skipped,
        approximated: Vec::new(),
    })
}
