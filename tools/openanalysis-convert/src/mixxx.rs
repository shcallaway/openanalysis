//! Mixxx adapter (`mixxxdb.sqlite`, schema version 39: Mixxx 2.4.0 and 2.5.x).
//!
//! Mapping, taken from Mixxx's own code (`src/library/dao/trackdao.cpp`, `cuedao.cpp`,
//! `src/track/beats.cpp`, `src/proto/beats.proto`, `res/schema.xml`):
//!
//! - `library` + `track_locations` to tracks: tags to `metadata`, `key_id` to the key, the
//!   `beats` blob (protobuf `BeatGrid` or `BeatMap`) to the grid, `bpm_lock` to `grid.locked`.
//! - `cues` to cues and loops: type 1 hot cue, type 2 main cue (role `load`), type 4 loop.
//!   Positions are stored as engine sample positions, two channels per frame, as REAL.
//! - `Playlists` to playlists, `crates` to playlists marked as crates in `ext`.
//!
//! What has no core home goes in the track's `ext` under [`EXT_KEY`]: `track_id`, the other
//! `library` columns (`attrs`, binary ones base64 in `blobs`), the original text of values
//! this adapter rewrites (`raw`) and the cues of types the spec has no place for
//! (`cues_other`). Reading never writes: the input is opened read-only and immutable.
//! Writing always creates a new file and refuses to touch an existing one.

use crate::probe::{Ctx, FileInfo};
use crate::{ids, Adapter, Note, ReadOutcome, WriteOutcome};
use base64::Engine;
use openanalysis::{
    Analysis, Audio, Collection, Cue, CueKind, Document, Generator, Grid, GridMarker, Identity,
    Key, Metadata, Source, Tempo, Track,
};
use rusqlite::{params, types::Value as Sql, Connection, OpenFlags};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const EXT_KEY: &str = "dev.openanalysis.mixxx";

/// The schema this adapter writes: the final state of every revision in Mixxx's
/// `res/schema.xml` up to version 39, which Mixxx 2.4.0 and 2.5.x both require.
pub const SCHEMA_VERSION: i64 = 39;

/// Oldest schema this adapter reads (the columns it needs exist from here).
const MIN_SCHEMA_VERSION: i64 = 35;

pub struct Mixxx;

// ---- timeline -------------------------------------------------------------------------

// Mixxx's frame `f` is the decoder's output sample `f`, so what matters is which decoder.
// On macOS, Mixxx decodes MP3, AAC/M4A and the rest through CoreAudio's `ExtAudioFile`
// (`soundsourcecoreaudio.cpp`, provider priority "Higher" for every type it supports).
// Measured on the click vectors (`vectors/`, macOS 26): `ExtAudioFile` frame 0 is the
// first frame of `gapless-v1` for every vector, and `kAudioConverterPrimeInfo` reports 0
// leading frames, so Mixxx's index range starts at 0. Mixxx frames are `gapless-v1`
// frames, and no offset applies. On Windows (Media Foundation) and Linux (libmad, FAAD2),
// Mixxx's decoders put frame 0 elsewhere for files with encoder delay or priming; that
// is not measured and not corrected here (see the README, Limitations).

fn round(x: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (x * k).round() / k
}

/// A Mixxx frame number to `gapless-v1` seconds (may be negative).
fn to_gapless(frame: f64, rate: u32) -> f64 {
    round(frame / rate as f64, 6)
}

/// `gapless-v1` seconds to a (fractional) Mixxx frame number.
fn from_gapless(t: f64, rate: u32) -> f64 {
    t * rate as f64
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Byte offset of the first MPEG frame header (past any ID3v2 tags).
fn mp3_start(f: &mut File) -> std::io::Result<u64> {
    let mut pos = 0u64;
    loop {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 10];
        if f.read(&mut h)? < 10 || &h[..3] != b"ID3" {
            return Ok(pos);
        }
        let size =
            ((h[6] as u64) << 21) | ((h[7] as u64) << 14) | ((h[8] as u64) << 7) | h[9] as u64;
        pos += 10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 };
    }
}

fn frame_at(f: &mut File, pos: u64) -> std::io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(pos))?;
    let mut buf = vec![0u8; 8192];
    let mut n = 0;
    while n < buf.len() {
        let k = f.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    buf.truncate(n);
    let s = (0..buf.len().saturating_sub(4)).find(|&i| {
        let h = &buf[i..i + 4];
        h[0] == 0xFF
            && h[1] & 0xE0 == 0xE0
            && (h[1] >> 3) & 3 != 1
            && (h[1] >> 1) & 3 != 0
            && h[2] >> 4 != 0xF
            && (h[2] >> 2) & 3 != 3
    });
    Ok(s.map(|s| buf[s..].to_vec()).unwrap_or_default())
}

/// The file's own sample rate, for a track whose document does not carry one.
fn file_rate(path: &Path, container: &str) -> Option<u32> {
    let mut f = File::open(path).ok()?;
    match container {
        "mp3" => {
            let pos = mp3_start(&mut f).ok()?;
            let frame = frame_at(&mut f, pos).ok()?;
            let h = frame.get(..3)?;
            let base = [44100u32, 48000, 32000][usize::from((h[2] >> 2) & 3).min(2)];
            Some(match (h[1] >> 3) & 3 {
                3 => base,
                2 => base / 2,
                _ => base / 4,
            })
        }
        "flac" => {
            let mut b = [0u8; 21];
            f.read_exact(&mut b).ok()?;
            Some(((b[18] as u32) << 12) | ((b[19] as u32) << 4) | (b[20] as u32 >> 4))
        }
        "wav" | "aiff" => {
            let mut all = Vec::new();
            f.take(1 << 20).read_to_end(&mut all).ok()?;
            let mut p = 12;
            while p + 8 <= all.len() {
                let id = &all[p..p + 4];
                let (len, le) = if container == "wav" {
                    (u32::from_le_bytes(all[p + 4..p + 8].try_into().ok()?), true)
                } else {
                    (be32(&all[p + 4..]), false)
                };
                let body = p + 8;
                if le && id == b"fmt " {
                    return Some(u32::from_le_bytes(
                        all.get(body + 4..body + 8)?.try_into().ok()?,
                    ));
                }
                if !le && id == b"COMM" {
                    let e = all.get(body + 8..body + 18)?;
                    let exp = (((e[0] & 0x7F) as i32) << 8 | e[1] as i32) - 16383;
                    let mant = u64::from_be_bytes(e[2..10].try_into().ok()?);
                    return Some((mant as f64 * 2f64.powi(exp - 63)).round() as u32);
                }
                p = body + len as usize + (len as usize & 1);
            }
            None
        }
        "mp4" => {
            let mut all = Vec::new();
            f.take(64 << 20).read_to_end(&mut all).ok()?;
            let at = all.windows(4).position(|w| w == b"mdhd")?;
            let body = all.get(at + 4..)?;
            let ts = if body[0] == 1 {
                be32(body.get(20..24)?)
            } else {
                be32(body.get(12..16)?)
            };
            Some(ts)
        }
        "ogg" => {
            let mut b = vec![0u8; 64];
            f.read_exact(&mut b).ok()?;
            if let Some(i) = b.windows(7).position(|w| w == b"\x01vorbis") {
                Some(u32::from_le_bytes(b.get(i + 12..i + 16)?.try_into().ok()?))
            } else if b.windows(8).any(|w| w == b"OpusHead") {
                Some(48000)
            } else {
                None
            }
        }
        _ => None,
    }
}

// ---- protobuf (src/proto/beats.proto) -------------------------------------------------

enum Pb<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Other,
}

fn pb_fields(mut b: &[u8]) -> Option<Vec<(u32, Pb<'_>)>> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&x, rest) = b.split_first()?;
            *b = rest;
            v |= ((x & 0x7F) as u64) << (7 * i);
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        let field = (tag >> 3) as u32;
        let val = match tag & 7 {
            0 => Pb::Varint(varint(&mut b)?),
            1 => {
                let x = b.get(..8)?;
                b = &b[8..];
                Pb::Fixed64(u64::from_le_bytes(x.try_into().ok()?))
            }
            2 => {
                let n = varint(&mut b)? as usize;
                let x = b.get(..n)?;
                b = &b[n..];
                Pb::Bytes(x)
            }
            5 => {
                b.get(..4)?;
                b = &b[4..];
                Pb::Other
            }
            _ => return None,
        };
        out.push((field, val));
    }
    Some(out)
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_msg(out: &mut Vec<u8>, field: u32, inner: &[u8]) {
    put_varint(out, ((field as u64) << 3) | 2);
    put_varint(out, inner.len() as u64);
    out.extend_from_slice(inner);
}

fn beat_msg(frame: i64) -> Vec<u8> {
    let mut m = vec![0x08];
    put_varint(&mut m, frame as i32 as i64 as u64);
    m
}

fn frame_of(msg: &[u8]) -> Option<i64> {
    pb_fields(msg)?.into_iter().find_map(|(f, v)| match (f, v) {
        (1, Pb::Varint(x)) => Some(x as i64 as i32 as i64),
        _ => None,
    })
}

/// `BeatGrid`: the first beat's frame and the tempo.
fn decode_beat_grid(blob: &[u8]) -> Option<(i64, f64)> {
    if let Some(fields) = pb_fields(blob) {
        let (mut bpm, mut first) = (None, None);
        for (f, v) in fields {
            match (f, v) {
                (1, Pb::Bytes(m)) => {
                    bpm = pb_fields(m)?.into_iter().find_map(|(f, v)| match (f, v) {
                        (1, Pb::Fixed64(x)) => Some(f64::from_bits(x)),
                        _ => None,
                    })
                }
                (2, Pb::Bytes(m)) => first = frame_of(m),
                _ => {}
            }
        }
        if let (Some(b), Some(f)) = (bpm, first) {
            return Some((f, b));
        }
    }
    // BeatGrid-1.0: two raw doubles, bpm then first beat (beats.cpp `BeatGridV1Data`).
    if blob.len() == 16 {
        let bpm = f64::from_le_bytes(blob[..8].try_into().ok()?);
        let first = f64::from_le_bytes(blob[8..].try_into().ok()?);
        return Some((first as i64, bpm));
    }
    None
}

/// `BeatMap`: every beat's frame.
fn decode_beat_map(blob: &[u8]) -> Option<Vec<i64>> {
    let mut out = Vec::new();
    for (f, v) in pb_fields(blob)? {
        if let (1, Pb::Bytes(m)) = (f, v) {
            out.push(frame_of(m)?);
        }
    }
    Some(out)
}

fn encode_beat_grid(first: i64, bpm: f64) -> Vec<u8> {
    let mut bpm_msg = vec![0x09];
    bpm_msg.extend_from_slice(&bpm.to_le_bytes());
    let mut out = Vec::new();
    put_msg(&mut out, 1, &bpm_msg);
    put_msg(&mut out, 2, &beat_msg(first));
    out
}

fn encode_beat_map(frames: &[i64]) -> Vec<u8> {
    let mut out = Vec::new();
    for &f in frames {
        put_msg(&mut out, 1, &beat_msg(f));
    }
    out
}

fn encode_key_map(key_id: u32, text: &str) -> Vec<u8> {
    let mut out = vec![0x08];
    put_varint(&mut out, key_id as u64);
    out.push(0x12);
    put_varint(&mut out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
    // Source USER (2): a key imported from another app is not re-analysed over.
    out.extend_from_slice(&[0x20, 0x02]);
    out
}

// ---- grid -----------------------------------------------------------------------------

const BEAT_GRID_VERSION: &str = "BeatGrid-2.0";
const BEAT_MAP_VERSION: &str = "BeatMap-1.0";
const KEY_MAP_VERSION: &str = "KeyMap-1.0";

fn source(app_version: &Option<String>) -> Source {
    {
        let mut v = Source::new("import".into());
        v.app = Some("mixxx".into());
        v.app_version = app_version.clone();
        v
    }
}

fn tempo_ok(bpm: f64) -> bool {
    (20.0..=999.0).contains(&bpm)
}

/// The grid of a `BeatGrid`: one marker on the first beat at or after t = 0. Mixxx has no
/// bars, so the marker is a downbeat by convention only.
fn grid_from_constant(first: i64, bpm: f64, rate: u32) -> Result<Vec<GridMarker>, String> {
    if !tempo_ok(bpm) {
        return Err(format!("grid dropped: tempo {bpm} is outside 20-999"));
    }
    let mut t = to_gapless(first as f64, rate);
    if t < 0.0 {
        let beat = 60.0 / bpm;
        t = round(t + (-t / beat).ceil() * beat, 6);
        if t < 0.0 {
            t = 0.0;
        }
    }
    Ok(vec![{
        let mut v = GridMarker::new(t);
        v.bpm = Some(bpm);
        v
    }])
}

/// The grid of a `BeatMap`: runs of beats that keep one tempo (every beat within one frame
/// of the straight line through the run) become one marker each. Beats before t = 0 are
/// dropped, which moves the grid forward by whole beats.
fn grid_from_beats(frames: &[i64], rate: u32) -> Result<Vec<GridMarker>, String> {
    let f: Vec<f64> = frames
        .iter()
        .map(|&x| x as f64)
        .filter(|&x| x >= 0.0)
        .collect();
    if f.len() < 2 || f.windows(2).any(|w| w[1] <= w[0]) {
        return Err("grid dropped: the beat map has fewer than two beats in order".into());
    }
    let n = f.len();
    let mut starts = vec![0usize];
    let mut s = 0usize;
    while s < n - 1 {
        let mut e = s + 1;
        while e + 1 < n {
            let step = (f[e + 1] - f[s]) / (e + 1 - s) as f64;
            if (s..=e + 1).all(|j| (f[j] - (f[s] + (j - s) as f64 * step)).abs() <= 1.0) {
                e += 1;
            } else {
                break;
            }
        }
        if e < n - 1 {
            starts.push(e);
        }
        s = e;
    }
    let mut markers = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let time = to_gapless(f[s], rate);
        let end = starts.get(k + 1).copied().unwrap_or(n - 1);
        let beats = end - s;
        let tempo = 60.0 * rate as f64 * beats as f64 / (f[end] - f[s]);
        if !tempo_ok(tempo) {
            return Err(format!(
                "grid dropped: derived tempo {tempo:.1} is outside 20-999"
            ));
        }
        let last = k + 1 == starts.len();
        markers.push({
            let mut v = GridMarker::new(time);
            v.beats_to_next = (!last).then_some(beats as u32);
            v.bpm = last.then_some(tempo);
            v
        });
    }
    Ok(markers)
}

// ---- value parsers and canonical spellings --------------------------------------------

const MAJ: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
const MIN: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B",
];

/// Mixxx's `ChromaticKey` (1 to 12 major from C, 13 to 24 minor from C) to `A:minor`.
fn key_from_id(id: i64) -> Option<String> {
    match id {
        1..=12 => Some(format!("{}:major", MAJ[(id - 1) as usize])),
        13..=24 => Some(format!("{}:minor", MIN[(id - 13) as usize])),
        _ => None,
    }
}

/// `A:minor` to Mixxx's key id and its ID3v2 text (`Am`).
fn key_to_id(canonical: &str) -> Option<(u32, String)> {
    let (note, mode) = canonical.split_once(':')?;
    match mode {
        "major" => MAJ
            .iter()
            .position(|n| *n == note)
            .map(|i| (i as u32 + 1, note.to_string())),
        "minor" => MIN
            .iter()
            .position(|n| *n == note)
            .map(|i| (i as u32 + 13, format!("{note}m"))),
        _ => None,
    }
}

fn is_full_date(s: &str) -> bool {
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

type Year = (Option<u32>, Option<String>);

/// A real date maps to `release_date` and `year`; a year alone, or a date that is not a
/// real one (`2024-00-00`), keeps only the leading year. Anything else is not mapped.
fn parse_year(s: &str) -> Option<Year> {
    let t = s.trim();
    if is_full_date(t) {
        return Some((t[..4].parse().ok(), Some(t.to_string())));
    }
    if let Ok(y) = t.parse::<u32>() {
        return (y <= 9999).then_some((Some(y), None));
    }
    let b = t.as_bytes();
    if b.len() >= 5 && b[4] == b'-' && b[..4].iter().all(u8::is_ascii_digit) {
        return Some((t[..4].parse().ok(), None));
    }
    None
}

fn year_text(y: &Year) -> Option<String> {
    y.1.clone().or(y.0.map(|v| v.to_string()))
}

/// `1` or more; 0 means "unset" in tags.
fn parse_count(s: &str) -> Option<Option<u32>> {
    let t = s.trim();
    if t.is_empty() {
        return Some(None);
    }
    let n: u32 = t.parse().ok()?;
    Some((n >= 1).then_some(n))
}

/// `2026-12-01 10:20:30` (SQLite) or `2026-12-01T10:20:30.123Z` (Qt) to RFC 3339.
fn parse_stamp(s: &str) -> Option<String> {
    let s = s.trim();
    let d = s.get(..10)?;
    let t = s.get(11..19)?;
    let sep = s.as_bytes().get(10)?;
    let tb = t.as_bytes();
    let ok = is_full_date(d)
        && matches!(sep, b' ' | b'T')
        && tb[2] == b':'
        && tb[5] == b':'
        && t[..2].parse::<u32>().ok()? < 24
        && t[3..5].parse::<u32>().ok()? < 60
        && t[6..8].parse::<u32>().ok()? < 60;
    ok.then(|| format!("{d}T{t}Z"))
}

fn stamp_text(rfc: &str) -> Option<String> {
    Some(format!("{} {}", rfc.get(..10)?, rfc.get(11..19)?))
}

fn colour_hex(code: i64) -> String {
    format!("#{:06x}", code & 0xFF_FFFF)
}

fn colour_code(hex: &str) -> Option<i64> {
    let h = hex.strip_prefix('#')?;
    (h.len() == 6)
        .then(|| i64::from_str_radix(h, 16).ok())
        .flatten()
}

fn path_dir(p: &str) -> String {
    p.rsplit_once('/')
        .map_or(String::new(), |(d, _)| d.to_string())
}

fn path_name(p: &str) -> String {
    p.rsplit('/').next().unwrap_or(p).to_string()
}

// ---- reading rows ---------------------------------------------------------------------

/// One row with its columns by name; a column the schema does not have reads as absent.
struct Row(HashMap<String, Sql>);

impl Row {
    fn get(&self, k: &str) -> &Sql {
        self.0.get(k).unwrap_or(&Sql::Null)
    }
    fn txt(&self, k: &str) -> Option<String> {
        match self.get(k) {
            Sql::Text(s) => Some(s.clone()),
            Sql::Integer(i) => Some(i.to_string()),
            Sql::Real(r) => Some(r.to_string()),
            _ => None,
        }
    }
    fn int(&self, k: &str) -> Option<i64> {
        match self.get(k) {
            Sql::Integer(i) => Some(*i),
            Sql::Real(r) => Some(*r as i64),
            Sql::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    fn real(&self, k: &str) -> Option<f64> {
        match self.get(k) {
            Sql::Integer(i) => Some(*i as f64),
            Sql::Real(r) => Some(*r),
            Sql::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    fn blob(&self, k: &str) -> Option<Vec<u8>> {
        match self.get(k) {
            Sql::Blob(b) => Some(b.clone()),
            _ => None,
        }
    }
}

fn rows(conn: &Connection, sql: &str) -> Result<Vec<Row>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let mut q = stmt.query([]).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(r) = q.next().map_err(|e| e.to_string())? {
        let mut m = HashMap::new();
        for (i, n) in names.iter().enumerate() {
            m.insert(n.clone(), r.get::<_, Sql>(i).map_err(|e| e.to_string())?);
        }
        out.push(Row(m));
    }
    Ok(out)
}

fn json_of(v: &Sql) -> Value {
    match v {
        Sql::Null => Value::Null,
        Sql::Integer(i) => (*i).into(),
        Sql::Real(r) => serde_json::Number::from_f64(*r).map_or(Value::Null, Value::Number),
        Sql::Text(s) => s.clone().into(),
        Sql::Blob(_) => Value::Null,
    }
}

fn sql_of(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(*b as i64),
        Value::Number(n) => n
            .as_i64()
            .map(Sql::Integer)
            .or(n.as_f64().map(Sql::Real))
            .unwrap_or(Sql::Null),
        Value::String(s) => Sql::Text(s.clone()),
        _ => Sql::Null,
    }
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

/// `library` columns with no core home. They are kept in `attrs` (value for value, NULL
/// included) when they differ from what the schema gives a new row.
const ATTR_COLUMNS: [&str; 20] = [
    "composer",
    "grouping",
    "url",
    "filetype",
    "duration",
    "bitrate",
    "replaygain",
    "replaygain_peak",
    "played",
    "header_parsed",
    "last_played_at",
    "source_synchronized_ms",
    "coverart_source",
    "coverart_type",
    "coverart_location",
    "coverart_hash",
    "coverart_color",
    "keys_version",
    "keys_sub_version",
    "beats_sub_version",
];

/// What the schema gives a new row in an `ATTR_COLUMNS` column.
fn attr_default(col: &str) -> Value {
    match col {
        "composer" | "grouping" | "coverart_location" | "beats_sub_version" => json!(""),
        "filetype" => json!("?"),
        "replaygain" => json!(0.0),
        "replaygain_peak" => json!(-1.0),
        "header_parsed" | "coverart_source" | "coverart_type" | "coverart_hash" => json!(0),
        _ => Value::Null,
    }
}

/// Binary `library` columns with no core home, kept base64 in `blobs`.
const BLOB_COLUMNS: [&str; 3] = ["wavesummaryhex", "coverart_digest", "keys"];

fn label(r: &Row, path: &str) -> String {
    match (
        r.txt("artist").filter(|s| !s.is_empty()),
        r.txt("title").filter(|s| !s.is_empty()),
    ) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (None, Some(t)) => t,
        _ => path.to_string(),
    }
}

struct CueOut {
    cues: Vec<Cue>,
    other: Vec<Value>,
}

fn read_cues(
    cue_rows: &[&Row],
    rate: u32,
    app: &Option<String>,
    note: &mut dyn FnMut(String),
) -> CueOut {
    let mut cues: Vec<Cue> = Vec::new();
    let mut other: Vec<Value> = Vec::new();
    let mut main_seen = false;
    for r in cue_rows {
        let (Some(t), Some(pos)) = (r.int("type"), r.real("position")) else {
            continue;
        };
        let len = r.real("length").unwrap_or(0.0);
        let hot = r.int("hotcue").unwrap_or(-1);
        let name = r.txt("label").filter(|s| !s.is_empty());
        let color = r.int("color");
        let raw = || {
            json!({
                "type": t, "position": pos, "length": len, "hotcue": hot,
                "label": r.txt("label"), "color": color,
            })
        };
        let frame = pos / 2.0;
        let spec = to_gapless(frame, rate);
        let mut ext = Map::new();
        let time = if spec < 0.0 {
            ext.insert("position".into(), pos.into());
            0.0
        } else {
            spec
        };
        let src = Some(source(app));
        let col = color.map(colour_hex);
        let mk = |kind, end, slot, role: Option<&str>, ext: Map<String, Value>| {
            let mut v = Cue::new(kind, time);
            v.end = end;
            v.slot = slot;
            v.role = role.map(String::from);
            v.name = name.clone();
            v.color = col.clone();
            v.source = src.clone();
            v.ext = (!ext.is_empty())
                .then(|| Map::from_iter([(EXT_KEY.to_string(), Value::Object(ext))]));
            v
        };
        match t {
            1 if pos >= 0.0 && hot >= 0 => {
                if color == Some(0) && pos == 0.0 {
                    note(format!(
                        "black hot cue {hot} at 0: dropped (Mixxx discards it too)"
                    ));
                    continue;
                }
                cues.retain(|c| c.slot != Some(hot as u32));
                cues.push(mk(CueKind::Cue, None, Some(hot as u32), None, ext));
            }
            2 if pos >= 0.0 => {
                if main_seen {
                    note("second main cue: kept the later one".into());
                    cues.retain(|c| c.role.as_deref() != Some("load"));
                }
                main_seen = true;
                let mut c = mk(CueKind::Cue, None, None, Some("load"), ext);
                c.name = None;
                c.color = None;
                cues.push(c);
            }
            4 if pos >= 0.0 && len > 0.0 => {
                let end = to_gapless(frame + len / 2.0, rate);
                if end <= time {
                    note("loop that ends before 0: kept in ext only".into());
                    other.push(raw());
                    continue;
                }
                let slot = (hot >= 0).then_some(hot as u32);
                if let Some(s) = slot {
                    cues.retain(|c| c.slot != Some(s));
                }
                cues.push(mk(CueKind::Loop, Some(end), slot, None, ext));
            }
            4 => note("loop without a position or length: dropped (Mixxx discards it too)".into()),
            1 => note("hot cue without a number or position: dropped".into()),
            _ => other.push(raw()),
        }
    }
    cues.sort_by(|x, y| x.time.total_cmp(&y.time).then(x.slot.cmp(&y.slot)));
    CueOut { cues, other }
}

fn read_track(
    r: &Row,
    cue_rows: &[&Row],
    ctx: &mut Ctx,
    app: &Option<String>,
    issues: &mut Vec<Note>,
) -> Result<(Track, String), Note> {
    let path = r.txt("loc_path").unwrap_or_default();
    let skip = |why: String| Note {
        what: label(r, &path),
        why,
    };
    if path.is_empty() {
        return Err(skip("no file location".into()));
    }
    let info = ctx.info(Path::new(&path)).map_err(skip)?;
    let mut note = |why: String| {
        issues.push(Note {
            what: label(r, &path),
            why,
        })
    };
    let track_id = r.int("id").map(|i| i.to_string()).unwrap_or_default();
    let rate = r.int("samplerate").filter(|s| *s > 0).map(|s| s as u32);
    let timing_rate = rate.or_else(|| file_rate(&info.path, info.container));

    let mut attrs = Map::new();
    let mut blobs = Map::new();
    let mut raw = Map::new();
    // The key map is rebuilt from the key on write, so it is kept only when the key is not.
    let key_mapped = key_from_id(r.int("key_id").unwrap_or(0)).is_some()
        && r.txt("keys_version").as_deref() == Some(KEY_MAP_VERSION);
    for c in ATTR_COLUMNS {
        let v = json_of(r.get(c));
        let keys_col = matches!(c, "keys_version");
        if r.0.contains_key(c) && v != attr_default(c) && !(key_mapped && keys_col) {
            attrs.insert(c.into(), v);
        }
    }
    for c in BLOB_COLUMNS {
        if let Some(b) = r.blob(c) {
            if !(key_mapped && c == "keys") {
                blobs.insert(c.into(), b64(&b).into());
            }
        }
    }

    // Tags.
    let text = |k: &str| r.txt(k).filter(|s| !s.is_empty());
    // `//` is the column's "not set yet" default.
    let unset = |s: String| if s == "//" { String::new() } else { s };
    let num = unset(r.txt("tracknumber").unwrap_or_default());
    let tot = unset(r.txt("tracktotal").unwrap_or_default());
    let mut track_number = None;
    let mut track_total = None;
    match (parse_count(&num), parse_count(&tot)) {
        (Some(n), Some(t)) if !(n.is_some() && t.is_some() && n > t) => {
            track_number = n;
            track_total = t;
            if num != n.map_or(String::new(), |v| v.to_string()) {
                raw.insert("tracknumber".into(), num.clone().into());
            }
            if tot != t.map_or(String::new(), |v| v.to_string()) {
                raw.insert("tracktotal".into(), tot.clone().into());
            }
        }
        _ => {
            raw.insert("tracknumber".into(), num.clone().into());
            raw.insert("tracktotal".into(), tot.clone().into());
            note(format!(
                "track number {num:?} of {tot:?} is not a valid pair: kept in ext only"
            ));
        }
    }
    let year_raw = r.txt("year").unwrap_or_default();
    let year = parse_year(&year_raw);
    match &year {
        Some(y) => {
            if year_text(y).as_deref() != Some(year_raw.as_str()) {
                raw.insert("year".into(), year_raw.clone().into());
            }
        }
        None if !year_raw.trim().is_empty() => {
            raw.insert("year".into(), year_raw.clone().into());
            note(format!(
                "year {year_raw:?} is not a year or a date: kept in ext only"
            ));
        }
        None => {}
    }
    let rating = match r.int("rating") {
        Some(n) if (1..=5).contains(&n) => Some(n as u8),
        Some(0) | None => None,
        Some(n) => {
            attrs.insert("rating".into(), n.into());
            note(format!("rating {n} is outside 0-5: kept in ext only"));
            None
        }
    };
    let added_raw = r.txt("datetime_added");
    let date_added = added_raw.as_deref().and_then(parse_stamp);
    if let Some(raw_text) = &added_raw {
        if date_added.as_deref().and_then(stamp_text).as_deref() != Some(raw_text.as_str()) {
            raw.insert("datetime_added".into(), raw_text.clone().into());
        }
    }
    let md = {
        let mut v = Metadata::default();
        v.title = text("title");
        v.artists = text("artist").map(|s| vec![s]);
        v.album = text("album");
        v.album_artist = text("album_artist");
        v.genres = text("genre").map(|s| vec![s]);
        v.year = year.as_ref().and_then(|y| y.0);
        v.release_date = year.and_then(|y| y.1);
        v.track_number = track_number;
        v.track_total = track_total;
        v.comment = text("comment");
        v.rating = rating;
        v.color = r.int("color").map(colour_hex);
        v.date_added = date_added;
        v.play_count = r.int("timesplayed").filter(|n| *n >= 0).map(|n| n as u64);
        v
    };

    // Key: `key_id` is the key; a key with no id keeps its text in ext.
    let key_id = r.int("key_id").unwrap_or(0);
    let key = key_from_id(key_id);
    if key.is_none() {
        if let Some(k) = text("key") {
            attrs.insert("key".into(), k.into());
        }
    }

    // Grid.
    let mut grid = None;
    let beats = r.blob("beats").filter(|b| !b.is_empty());
    if let Some(blob) = &beats {
        let version = r.txt("beats_version").unwrap_or_default();
        let made = match timing_rate {
            None => Err("grid kept in ext only: the sample rate is unknown".to_string()),
            Some(rt) => match version.as_str() {
                "BeatGrid-1.0" | "BeatGrid-2.0" => decode_beat_grid(blob)
                    .ok_or_else(|| {
                        "grid kept in ext only: the beat grid cannot be parsed".to_string()
                    })
                    .and_then(|(f, b)| grid_from_constant(f, b, rt)),
                "BeatMap-1.0" => decode_beat_map(blob)
                    .ok_or_else(|| {
                        "grid kept in ext only: the beat map cannot be parsed".to_string()
                    })
                    .and_then(|f| grid_from_beats(&f, rt)),
                v => Err(format!(
                    "grid kept in ext only: unknown beats version {v:?}"
                )),
            },
        };
        match made {
            Ok(markers) => {
                grid = Some({
                    let mut v = Grid::new(markers);
                    v.locked = (r.int("bpm_lock") == Some(1)).then_some(true);
                    v.source = Some(source(app));
                    v
                });
            }
            Err(why) => {
                note(why);
                blobs.insert("beats".into(), b64(blob).into());
                attrs.insert("beats_version".into(), r.txt("beats_version").into());
            }
        }
    }
    if grid.is_none() && r.int("bpm_lock") == Some(1) {
        attrs.insert("bpm_lock".into(), 1.into());
    }
    let bpm_col = r.real("bpm");
    let tempo = match (&grid, bpm_col) {
        (None, Some(b)) if tempo_ok(b) => Some({
            let mut v = Tempo::new(b);
            v.source = Some(source(app));
            v
        }),
        _ => None,
    };
    if grid.is_some() {
        // The cached `bpm` is the grid's own tempo: the writer derives it again.
        let derived = grid
            .as_ref()
            .and_then(|g| openanalysis::grid::display_bpm(g, None));
        if let (Some(b), Some(d)) = (bpm_col, derived) {
            if (b - d).abs() > 0.005 {
                attrs.insert("bpm".into(), b.into());
            }
        }
    } else if tempo.is_none() {
        if let Some(b) = bpm_col.filter(|b| *b != 0.0) {
            attrs.insert("bpm".into(), b.into());
        }
    }

    // Cues.
    let mut other = Vec::new();
    let mut cues = Vec::new();
    match timing_rate {
        Some(rt) => {
            let out = read_cues(cue_rows, rt, app, &mut note);
            cues = out.cues;
            other = out.other;
        }
        None if !cue_rows.is_empty() => {
            note("cues kept in ext only: the sample rate is unknown".into());
            other = cue_rows
                .iter()
                .map(|c| {
                    json!({
                        "type": c.int("type"), "position": c.real("position"),
                        "length": c.real("length"), "hotcue": c.int("hotcue"),
                        "label": c.txt("label"), "color": c.int("color"),
                    })
                })
                .collect();
        }
        None => {}
    }
    if !other.is_empty() {
        note(format!(
            "{} cue(s) of a type the spec has no place for: kept in ext only",
            other.len()
        ));
    }

    let mut block = Map::new();
    block.insert("track_id".into(), track_id.clone().into());
    if !attrs.is_empty() {
        block.insert("attrs".into(), Value::Object(attrs));
    }
    if !blobs.is_empty() {
        block.insert("blobs".into(), Value::Object(blobs));
    }
    if !raw.is_empty() {
        block.insert("raw".into(), Value::Object(raw));
    }
    if !other.is_empty() {
        block.insert("cues_other".into(), Value::Array(other));
    }
    let has_analysis = grid.is_some() || tempo.is_some() || key.is_some();
    let t = {
        let mut v = Track::new(ids::new_id(), {
            let mut v = Identity::default();
            v.audio_sha256 = info.audio_sha256.clone();
            v.file_sha256 = info.file_sha256.clone();
            v.size_bytes = Some(info.size_bytes);
            v.path_hints = Some(vec![path.clone()]);
            v
        });
        v.audio = Some({
            let mut v = Audio::new("gapless-v1".into());
            v.container = Some(info.container.into());
            v.sample_rate = rate;
            v.channels = r.int("channels").filter(|c| *c > 0).map(|c| c as u32);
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
        v.ext = Some(Map::from_iter([(
            EXT_KEY.to_string(),
            Value::Object(block),
        )]));
        v
    };
    Ok((t, track_id))
}

fn block(ext: &Option<Map<String, Value>>) -> Option<&Map<String, Value>> {
    ext.as_ref()?.get(EXT_KEY)?.as_object()
}

fn open_read_only(input: &Path) -> Result<Connection, String> {
    let name = input
        .to_str()
        .ok_or_else(|| format!("{}: path is not valid UTF-8", input.display()))?;
    // `immutable=1` means no journal or lock file is ever created next to the input.
    let uri = format!(
        "file:{}?mode=ro&immutable=1",
        name.replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23")
    );
    Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| format!("{}: {e}", input.display()))
}

impl Adapter for Mixxx {
    fn name(&self) -> &'static str {
        "mixxx"
    }

    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String> {
        if !input.is_file() {
            return Err(format!("{}: no such file", input.display()));
        }
        let conn = open_read_only(input)?;
        let not_mixxx = |e: String| {
            format!(
                "{}: not a Mixxx library ({e}). Expected mixxxdb.sqlite",
                input.display()
            )
        };
        let version = rows(
            &conn,
            "SELECT value FROM settings WHERE name = 'mixxx.schema.version'",
        )
        .map_err(not_mixxx)?
        .first()
        .and_then(|r| r.int("value"))
        .ok_or_else(|| not_mixxx("no schema version in settings".into()))?;
        if version < MIN_SCHEMA_VERSION {
            return Err(format!(
                "{}: Mixxx schema version {version} is older than {MIN_SCHEMA_VERSION}; open the library once in Mixxx 2.4 or newer to upgrade it, then convert a copy",
                input.display()
            ));
        }
        let app = Some(format!("schema {version}"));

        let lib = rows(
            &conn,
            "SELECT l.*, t.location AS loc_path FROM library l \
             LEFT JOIN track_locations t ON t.id = l.location \
             WHERE l.mixxx_deleted = 0 OR l.mixxx_deleted IS NULL ORDER BY l.id",
        )?;
        let deleted = rows(
            &conn,
            "SELECT COUNT(*) AS n FROM library WHERE mixxx_deleted = 1",
        )?
        .first()
        .and_then(|r| r.int("n"))
        .unwrap_or(0);
        let all_cues = rows(&conn, "SELECT * FROM cues ORDER BY track_id, id")?;
        let mut cues_by: HashMap<i64, Vec<&Row>> = HashMap::new();
        for c in &all_cues {
            if let Some(t) = c.int("track_id") {
                cues_by.entry(t).or_default().push(c);
            }
        }

        let mut tracks = Vec::new();
        let mut skipped = Vec::new();
        let mut issues = Vec::new();
        let mut by_mixxx: HashMap<i64, String> = HashMap::new();
        let mut ext_ids: HashMap<String, String> = HashMap::new();
        for r in &lib {
            let id = r.int("id").unwrap_or(0);
            let none: Vec<&Row> = Vec::new();
            match read_track(r, cues_by.get(&id).unwrap_or(&none), ctx, &app, &mut issues) {
                Ok((t, tid)) => {
                    by_mixxx.insert(id, t.id.clone());
                    ext_ids.insert(tid, t.id.clone());
                    tracks.push(t);
                }
                Err(n) => skipped.push(n),
            }
        }
        if deleted > 0 {
            issues.push(Note {
                what: "library".into(),
                why: format!("{deleted} track(s) removed from the library in Mixxx: left out"),
            });
        }

        // Collections: playlists, then crates. Auto DJ and history playlists go to ext.
        let mut dropped = 0usize;
        let mut collections = Vec::new();
        let mut hidden_lists = Vec::new();
        let pl_rows = rows(&conn, "SELECT * FROM Playlists ORDER BY id")?;
        let pl_tracks = rows(
            &conn,
            "SELECT * FROM PlaylistTracks ORDER BY playlist_id, position, id",
        )?;
        for p in &pl_rows {
            let pid = p.int("id").unwrap_or(0);
            let refs: Vec<i64> = pl_tracks
                .iter()
                .filter(|t| t.int("playlist_id") == Some(pid))
                .filter_map(|t| t.int("track_id"))
                .collect();
            let name = p.txt("name").unwrap_or_default();
            let hidden = p.int("hidden").unwrap_or(0);
            if hidden != 0 {
                hidden_lists.push(json!({
                    "name": name, "hidden": hidden, "locked": p.int("locked"),
                    "date_created": p.txt("date_created"), "date_modified": p.txt("date_modified"),
                    "tracks": refs.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
                }));
                continue;
            }
            let mut tr = Vec::new();
            for t in refs {
                match by_mixxx.get(&t) {
                    Some(id) => tr.push(id.clone()),
                    None => dropped += 1,
                }
            }
            let mut ext = Map::new();
            if p.int("locked").unwrap_or(0) != 0 {
                ext.insert("locked".into(), p.int("locked").into());
            }
            for k in ["date_created", "date_modified"] {
                if let Some(v) = p.txt(k) {
                    ext.insert(k.into(), v.into());
                }
            }
            collections.push(Collection::playlist(ids::new_id(), name, tr).with_ext(Some(
                Map::from_iter([(EXT_KEY.to_string(), Value::Object(ext))]),
            )));
        }
        let crate_rows = rows(&conn, "SELECT * FROM crates ORDER BY id")?;
        let crate_tracks = rows(
            &conn,
            "SELECT * FROM crate_tracks ORDER BY crate_id, track_id",
        )?;
        for c in &crate_rows {
            let cid = c.int("id").unwrap_or(0);
            let mut tr = Vec::new();
            for t in crate_tracks
                .iter()
                .filter(|t| t.int("crate_id") == Some(cid))
                .filter_map(|t| t.int("track_id"))
            {
                match by_mixxx.get(&t) {
                    Some(id) => tr.push(id.clone()),
                    None => dropped += 1,
                }
            }
            let mut ext = Map::new();
            ext.insert("kind".into(), "crate".into());
            for k in ["show", "locked", "autodj_source"] {
                ext.insert(k.into(), c.int(k).into());
            }
            collections.push(
                Collection::playlist(ids::new_id(), c.txt("name").unwrap_or_default(), tr)
                    .with_ext(Some(Map::from_iter([(
                        EXT_KEY.to_string(),
                        Value::Object(ext),
                    )]))),
            );
        }
        if dropped > 0 {
            issues.push(Note {
                what: "playlists and crates".into(),
                why: format!(
                    "{dropped} entries point at tracks that are skipped or removed: dropped"
                ),
            });
        }
        // Hidden playlists point at Mixxx track ids; the writer maps them back by `track_id`.
        let _ = ext_ids;
        let mut dblock = Map::new();
        dblock.insert("schema_version".into(), version.into());
        if !hidden_lists.is_empty() {
            dblock.insert("hidden_playlists".into(), Value::Array(hidden_lists));
        }
        let total = lib.len();
        let doc = {
            let mut v = Document::new("openanalysis".into(), "1.0".into(), tracks);
            v.generator = Some({
                let mut v = Generator::new("openanalysis-convert".into());
                v.version = Some(env!("CARGO_PKG_VERSION").into());
                v
            });
            v.collections = (!collections.is_empty()).then_some(collections);
            v.ext = Some(Map::from_iter([(
                EXT_KEY.to_string(),
                Value::Object(dblock),
            )]));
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
        if output.exists() {
            return Err(format!(
                "{} already exists: a Mixxx library is only ever written to a new file",
                output.display()
            ));
        }
        let r = write_db(doc, output, ctx);
        if r.is_err() {
            let _ = std::fs::remove_file(output);
        }
        r
    }
}

// ---- write ----------------------------------------------------------------------------

/// The Mixxx 2.4 / 2.5 schema, version 39: every table and index Mixxx creates by the end of
/// the revisions in `res/schema.xml`, so Mixxx opens the file without upgrading anything.
const SCHEMA: &str = "
CREATE TABLE settings (name TEXT UNIQUE NOT NULL, value TEXT, locked INTEGER DEFAULT 0, hidden INTEGER DEFAULT 0);
CREATE TABLE track_locations (
  id INTEGER PRIMARY KEY AUTOINCREMENT, location varchar(512) UNIQUE, filename varchar(512),
  directory varchar(512), filesize INTEGER, fs_deleted INTEGER, needs_verification INTEGER);
CREATE TABLE LibraryHashes (
  directory_path VARCHAR(256) PRIMARY KEY, hash INTEGER, directory_deleted INTEGER,
  needs_verification INTEGER DEFAULT 0);
CREATE TABLE library (
  id INTEGER PRIMARY KEY AUTOINCREMENT, artist varchar(64), title varchar(64), album varchar(64),
  year varchar(16), genre varchar(64), tracknumber varchar(3),
  location INTEGER REFERENCES track_locations(location), comment varchar(256), url varchar(256),
  duration FLOAT, bitrate INTEGER, samplerate INTEGER, cuepoint INTEGER, bpm FLOAT,
  wavesummaryhex BLOB, channels INTEGER, datetime_added DEFAULT CURRENT_TIMESTAMP,
  mixxx_deleted INTEGER, played INTEGER, header_parsed INTEGER DEFAULT 0,
  filetype varchar(8) DEFAULT '?', replaygain FLOAT DEFAULT 0, timesplayed INTEGER DEFAULT 0,
  rating INTEGER DEFAULT 0, key varchar(8) DEFAULT '', beats BLOB, beats_version TEXT,
  composer varchar(64) DEFAULT '', bpm_lock INTEGER DEFAULT 0, beats_sub_version TEXT DEFAULT '',
  keys BLOB, keys_version TEXT, keys_sub_version TEXT, key_id INTEGER DEFAULT 0,
  grouping TEXT DEFAULT '', album_artist TEXT DEFAULT '', coverart_source INTEGER DEFAULT 0,
  coverart_type INTEGER DEFAULT 0, coverart_location TEXT DEFAULT '', coverart_hash INTEGER DEFAULT 0,
  replaygain_peak REAL DEFAULT -1.0, tracktotal TEXT DEFAULT '//', color INTEGER,
  coverart_color INTEGER, coverart_digest BLOB, last_played_at DATETIME DEFAULT NULL,
  source_synchronized_ms INTEGER DEFAULT NULL);
CREATE TABLE Playlists (
  id INTEGER PRIMARY KEY, name varchar(48), position INTEGER, hidden INTEGER DEFAULT 0 NOT NULL,
  date_created datetime, date_modified datetime, locked INTEGER DEFAULT 0);
CREATE TABLE PlaylistTracks (
  id INTEGER PRIMARY KEY, playlist_id INTEGER REFERENCES Playlists(id),
  track_id INTEGER REFERENCES library(id), position INTEGER, pl_datetime_added);
CREATE TABLE cues (
  id INTEGER PRIMARY KEY AUTOINCREMENT, track_id INTEGER NOT NULL REFERENCES library(id),
  type INTEGER DEFAULT 0 NOT NULL, position INTEGER DEFAULT -1 NOT NULL,
  length INTEGER DEFAULT 0 NOT NULL, hotcue INTEGER DEFAULT -1 NOT NULL,
  label TEXT DEFAULT '' NOT NULL, color INTEGER DEFAULT 4294901760 NOT NULL);
CREATE TABLE crates (
  id INTEGER PRIMARY KEY AUTOINCREMENT, name varchar(48) UNIQUE NOT NULL, count INTEGER DEFAULT 0,
  show INTEGER DEFAULT 1, locked INTEGER DEFAULT 0, autodj_source INTEGER DEFAULT 0);
CREATE TABLE crate_tracks (
  crate_id INTEGER NOT NULL REFERENCES crates(id), track_id INTEGER NOT NULL REFERENCES library(id),
  UNIQUE (crate_id, track_id));
CREATE TABLE directories (directory TEXT UNIQUE);
CREATE TABLE track_analysis (
  id INTEGER PRIMARY KEY AUTOINCREMENT, track_id INTEGER NOT NULL REFERENCES track_locations(id),
  type varchar(512), description varchar(1024), version varchar(512),
  created DEFAULT CURRENT_TIMESTAMP, data_checksum varchar(512));
CREATE TABLE itunes_library (
  id INTEGER PRIMARY KEY, artist varchar(48), title varchar(48), album varchar(48), year varchar(16),
  genre varchar(32), tracknumber varchar(3), location varchar(512), comment varchar(60),
  duration INTEGER, bitrate INTEGER, bpm INTEGER, rating INTEGER, grouping TEXT DEFAULT '',
  album_artist TEXT DEFAULT '');
CREATE TABLE itunes_playlists (id INTEGER PRIMARY KEY, name varchar(100) UNIQUE);
CREATE TABLE itunes_playlist_tracks (
  id INTEGER PRIMARY KEY AUTOINCREMENT, playlist_id INTEGER REFERENCES itunes_playlist(id),
  track_id INTEGER REFERENCES itunes_library(id), position INTEGER DEFAULT 0);
CREATE TABLE rhythmbox_library (
  id INTEGER PRIMARY KEY AUTOINCREMENT, artist varchar(48), title varchar(48), album varchar(48),
  year varchar(16), genre varchar(32), tracknumber varchar(3), location varchar(512) UNIQUE,
  comment varchar(60), duration INTEGER, bitrate INTEGER, bpm FLOAT, key varchar(6), rating INTEGER);
CREATE TABLE rhythmbox_playlists (id INTEGER PRIMARY KEY AUTOINCREMENT, name varchar(100) UNIQUE);
CREATE TABLE rhythmbox_playlist_tracks (
  id INTEGER PRIMARY KEY AUTOINCREMENT, playlist_id INTEGER REFERENCES rhythmbox_playlist(id),
  track_id INTEGER REFERENCES rhythmbox_library(id), position INTEGER DEFAULT 0);
CREATE TABLE traktor_library (
  id INTEGER PRIMARY KEY AUTOINCREMENT, artist varchar(48), title varchar(48), album varchar(48),
  year varchar(16), genre varchar(32), tracknumber varchar(3), location varchar(512) UNIQUE,
  comment varchar(60), duration INTEGER, bitrate INTEGER, bpm FLOAT, key varchar(6), rating INTEGER);
CREATE TABLE traktor_playlists (id INTEGER PRIMARY KEY, name varchar(100) UNIQUE);
CREATE TABLE traktor_playlist_tracks (
  id INTEGER PRIMARY KEY AUTOINCREMENT, playlist_id INTEGER REFERENCES traktor_playlist(id),
  track_id INTEGER REFERENCES traktor_library(id), position INTEGER DEFAULT 0);
CREATE INDEX idx_PlaylistTracks_playlist_id_track_id ON PlaylistTracks (playlist_id, track_id);
CREATE INDEX idx_PlaylistTracks_track_id ON PlaylistTracks (track_id);
CREATE INDEX idx_crate_tracks_track_id ON crate_tracks (track_id);
CREATE INDEX track_analysis_track_id_index ON track_analysis (track_id);
INSERT INTO settings (name, value) VALUES
  ('mixxx.schema.version', '39'), ('mixxx.schema.last_used_version', '39'),
  ('mixxx.schema.min_compatible_version', '3');
";

/// Mixxx's palette defaults for a cue or loop that arrives without a colour (its own
/// `kDefaultCueColor` and `kDefaultLoopColor`); the `color` column cannot be empty.
const DEFAULT_CUE_COLOR: i64 = 0xFF8C00;
const DEFAULT_LOOP_COLOR: i64 = 0xF2F2FF;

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

type FlatList<'a> = (String, &'a Vec<String>, &'a Option<Map<String, Value>>);

/// Folders have no Mixxx home: a playlist in a folder is named `Folder / Playlist`.
fn flatten<'a>(cs: &'a [Collection], prefix: &str, out: &mut Vec<FlatList<'a>>) {
    for c in cs {
        match c {
            Collection::Folder { name, children, .. } => {
                flatten(children, &format!("{prefix}{name} / "), out)
            }
            Collection::Playlist {
                name, tracks, ext, ..
            } => out.push((format!("{prefix}{name}"), tracks, ext)),
            _ => {}
        }
    }
}

struct Prepared<'a> {
    track: &'a Track,
    info: FileInfo,
    rate: Option<u32>,
}

fn write_db(doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String> {
    let mut skipped = Vec::new();
    let mut written = Vec::new();
    let mut prepared: Vec<Prepared> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    for (i, t) in doc.tracks.iter().enumerate() {
        let Some(path) = t.identity.path_hints.as_ref().and_then(|p| p.first()) else {
            skipped.push(Note {
                what: name_of(t),
                why: "no audio path in identity.path_hints".into(),
            });
            continue;
        };
        match ctx.info(Path::new(path)) {
            Ok(info) if !seen_paths.insert(info.path.clone()) => skipped.push(Note {
                what: name_of(t),
                why: "Mixxx holds one track per audio file and this file is already written as another track".into(),
            }),
            Ok(info) => {
                            let rate = t
                    .audio
                    .as_ref()
                    .and_then(|a| a.sample_rate)
                    .or_else(|| file_rate(&info.path, info.container));
                written.push(i);
                prepared.push(Prepared {
                    track: t,
                    info,
                    rate,
                });
            }
            Err(why) => skipped.push(Note {
                what: name_of(t),
                why,
            }),
        }
    }

    // Mixxx track ids: keep the ones Mixxx gave when they are unique and in order (so reading
    // back gives the same order), else number the tracks 1, 2, 3 ...
    let ext_ids: Vec<Option<i64>> = prepared
        .iter()
        .map(|p| {
            block(&p.track.ext)
                .and_then(|b| b.get("track_id"))
                .and_then(Value::as_str)
                .and_then(|s| s.parse().ok())
                .filter(|v: &i64| *v >= 1)
        })
        .collect();
    let keep = ext_ids.iter().all(Option::is_some) && ext_ids.windows(2).all(|w| w[0] < w[1]);
    let mx_ids: Vec<i64> = if keep {
        ext_ids.iter().map(|i| i.unwrap_or(0)).collect()
    } else {
        (1..=prepared.len() as i64).collect()
    };
    let by_core: HashMap<&str, i64> = prepared
        .iter()
        .zip(&mx_ids)
        .map(|(p, &id)| (p.track.id.as_str(), id))
        .collect();
    let by_ext: HashMap<String, i64> = prepared
        .iter()
        .zip(&mx_ids)
        .filter_map(|(p, &id)| {
            let e = block(&p.track.ext)?.get("track_id")?.as_str()?;
            Some((e.to_string(), id))
        })
        .collect();

    let mut conn = Connection::open(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let e = |err: rusqlite::Error| format!("{}: {err}", output.display());
    conn.execute_batch(
        "PRAGMA foreign_keys = OFF; PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;",
    )
    .map_err(e)?;
    let tx = conn.transaction().map_err(e)?;
    tx.execute_batch(SCHEMA).map_err(e)?;
    for (p, &mid) in prepared.iter().zip(&mx_ids) {
        insert_track(&tx, p, mid).map_err(e)?;
    }

    // Playlists and crates.
    let mut flat = Vec::new();
    flatten(doc.collections.as_deref().unwrap_or(&[]), "", &mut flat);
    let (mut next_pl, mut next_crate) = (1i64, 1i64);
    let mut crate_names: HashSet<String> = HashSet::new();
    for (name, tracks, ext) in flat {
        let b = block(ext);
        let ids_of: Vec<i64> = tracks
            .iter()
            .filter_map(|t| by_core.get(t.as_str()).copied())
            .collect();
        if b.and_then(|b| b.get("kind")).and_then(Value::as_str) == Some("crate") {
            let mut n = name.clone();
            let mut k = 2;
            while !crate_names.insert(n.clone()) {
                n = format!("{name} ({k})");
                k += 1;
            }
            let uniq: Vec<i64> = {
                let mut seen = HashSet::new();
                ids_of.into_iter().filter(|i| seen.insert(*i)).collect()
            };
            let geti = |k: &str, d: i64| {
                b.and_then(|b| b.get(k))
                    .and_then(Value::as_i64)
                    .unwrap_or(d)
            };
            tx.execute(
                "INSERT INTO crates (id, name, count, show, locked, autodj_source) VALUES (?,?,?,?,?,?)",
                params![next_crate, n, uniq.len() as i64, geti("show", 1), geti("locked", 0), geti("autodj_source", 0)],
            )
            .map_err(e)?;
            for t in uniq {
                tx.execute(
                    "INSERT INTO crate_tracks (crate_id, track_id) VALUES (?,?)",
                    params![next_crate, t],
                )
                .map_err(e)?;
            }
            next_crate += 1;
        } else {
            insert_playlist(&tx, next_pl, &name, 0, b, &ids_of).map_err(e)?;
            next_pl += 1;
        }
    }
    let hidden = block(&doc.ext)
        .and_then(|b| b.get("hidden_playlists"))
        .and_then(Value::as_array);
    for h in hidden.into_iter().flatten() {
        let ids_of: Vec<i64> = h
            .get("tracks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|s| by_ext.get(s).copied())
            .collect();
        let ext = Map::from_iter(
            ["locked", "date_created", "date_modified"]
                .iter()
                .filter_map(|k| h.get(*k).map(|v| (k.to_string(), v.clone()))),
        );
        insert_playlist(
            &tx,
            next_pl,
            h.get("name").and_then(Value::as_str).unwrap_or(""),
            h.get("hidden").and_then(Value::as_i64).unwrap_or(1),
            Some(&ext),
            &ids_of,
        )
        .map_err(e)?;
        next_pl += 1;
    }
    tx.commit().map_err(e)?;
    drop(conn);
    Ok(WriteOutcome {
        written,
        skipped,
        approximated: Vec::new(),
    })
}

fn insert_playlist(
    tx: &rusqlite::Transaction,
    id: i64,
    name: &str,
    hidden: i64,
    ext: Option<&Map<String, Value>>,
    tracks: &[i64],
) -> rusqlite::Result<()> {
    let g = |k: &str| ext.and_then(|b| b.get(k)).map_or(Sql::Null, sql_of);
    tx.execute(
        "INSERT INTO Playlists (id, name, position, hidden, date_created, date_modified, locked) VALUES (?,?,?,?,?,?,?)",
        params![id, name, id, hidden, g("date_created"), g("date_modified"), ext.and_then(|b| b.get("locked")).and_then(Value::as_i64).unwrap_or(0)],
    )?;
    for (i, t) in tracks.iter().enumerate() {
        tx.execute(
            "INSERT INTO PlaylistTracks (playlist_id, track_id, position) VALUES (?,?,?)",
            params![id, t, i as i64 + 1],
        )?;
    }
    Ok(())
}

fn insert_track(tx: &rusqlite::Transaction, p: &Prepared, mid: i64) -> rusqlite::Result<()> {
    let t = p.track;
    let ext = block(&t.ext);
    let attrs = ext.and_then(|b| b.get("attrs")).and_then(Value::as_object);
    let blobs = ext.and_then(|b| b.get("blobs")).and_then(Value::as_object);
    let raw = ext.and_then(|b| b.get("raw")).and_then(Value::as_object);
    let md = t.metadata.clone().unwrap_or_default();
    let an = t.analysis.as_ref();
    let path = p.info.path.to_string_lossy().into_owned();

    tx.execute(
        "INSERT INTO track_locations (id, location, filename, directory, filesize, fs_deleted, needs_verification) VALUES (?,?,?,?,?,0,0)",
        params![mid, path, path_name(&path), path_dir(&path), p.info.size_bytes as i64],
    )?;

    // Tags: the original text when it still means the same value, else the canonical text.
    let rawtxt = |k: &str| raw.and_then(|m| m.get(k)).and_then(Value::as_str);
    let join = |v: &Option<Vec<String>>| v.as_ref().filter(|v| !v.is_empty()).map(|v| v.join(", "));
    let tn = rawtxt("tracknumber")
        .filter(|r| parse_count(r).map_or(md.track_number.is_none(), |v| v == md.track_number))
        .map(String::from)
        .or(md.track_number.map(|n| n.to_string()))
        .unwrap_or_default();
    let tt = rawtxt("tracktotal")
        .filter(|r| parse_count(r).map_or(md.track_total.is_none(), |v| v == md.track_total))
        .map(String::from)
        .or(md.track_total.map(|n| n.to_string()))
        .unwrap_or_default();
    let year_pair = (md.year, md.release_date.clone());
    let year = rawtxt("year")
        .filter(|r| parse_year(r).map_or(year_pair == (None, None), |y| y == year_pair))
        .map(String::from)
        .or(year_text(&year_pair))
        .unwrap_or_default();
    let added = md.date_added.as_deref().and_then(|d| {
        let canon = stamp_text(d)?;
        Some(
            rawtxt("datetime_added")
                .filter(|r| parse_stamp(r).as_deref() == Some(d))
                .map(String::from)
                .unwrap_or(canon),
        )
    });

    // Key.
    let (key_id, key_text) = an
        .and_then(|a| a.key.as_ref())
        .and_then(|k| key_to_id(&k.value))
        .map_or((0u32, None), |(i, s)| (i, Some(s)));
    let keys_blob = match &key_text {
        Some(text) => Some(encode_key_map(key_id, text)),
        None => blobs
            .and_then(|b| b.get("keys"))
            .and_then(Value::as_str)
            .and_then(unb64),
    };

    // Grid, cues.
    let mut beats: Option<(String, Vec<u8>)> = None;
    let mut bpm = 0.0;
    if let (Some(g), Some(rate)) = (an.and_then(|a| a.grid.as_ref()), p.rate) {
        beats = encode_grid(g, rate);
        bpm = openanalysis::grid::display_bpm(g, None).unwrap_or(0.0);
    }
    if beats.is_none() {
        bpm = an.and_then(|a| a.tempo.as_ref()).map_or(0.0, |t| t.bpm);
        if let Some(b) = blobs
            .and_then(|b| b.get("beats"))
            .and_then(Value::as_str)
            .and_then(unb64)
        {
            let v = attrs
                .and_then(|a| a.get("beats_version"))
                .and_then(Value::as_str)
                .unwrap_or("");
            beats = Some((v.to_string(), b));
        }
    }
    if let Some(b) = attrs.and_then(|a| a.get("bpm")).and_then(Value::as_f64) {
        bpm = b;
    }
    let locked = an.and_then(|a| a.grid.as_ref()).and_then(|g| g.locked) == Some(true)
        || attrs
            .and_then(|a| a.get("bpm_lock"))
            .and_then(Value::as_i64)
            == Some(1);

    let mut cue_rows: Vec<(i64, f64, f64, i64, String, i64)> = Vec::new();
    if let Some(rate) = p.rate {
        for c in t.cues.iter().flatten() {
            let cue_ext = block(&c.ext);
            let start = match cue_ext
                .and_then(|b| b.get("position"))
                .and_then(Value::as_f64)
            {
                Some(raw_pos) if c.time == 0.0 => raw_pos,
                _ => from_gapless(c.time, rate) * 2.0,
            };
            let label = c.name.clone().unwrap_or_default();
            let col = c.color.as_deref().and_then(colour_code);
            match (c.kind, c.role.as_deref(), c.slot) {
                (CueKind::Loop, _, slot) => {
                    let len = (from_gapless(c.end.unwrap_or(c.time), rate) * 2.0)
                        - from_gapless(c.time, rate) * 2.0;
                    cue_rows.push((
                        4,
                        start,
                        len,
                        slot.map_or(-1, i64::from),
                        label,
                        col.unwrap_or(DEFAULT_LOOP_COLOR),
                    ));
                }
                (CueKind::Cue, Some("load"), slot) => {
                    cue_rows.push((2, start, 0.0, -1, String::new(), DEFAULT_CUE_COLOR));
                    if let Some(s) = slot {
                        cue_rows.push((
                            1,
                            start,
                            0.0,
                            i64::from(s),
                            label,
                            col.unwrap_or(DEFAULT_CUE_COLOR),
                        ));
                    }
                }
                (CueKind::Cue, _, Some(s)) => {
                    cue_rows.push((
                        1,
                        start,
                        0.0,
                        i64::from(s),
                        label,
                        col.unwrap_or(DEFAULT_CUE_COLOR),
                    ));
                }
                // Memory cues and fade points have no place in Mixxx.
                // Also covers any cue kind a later spec adds.
                _ => {}
            }
        }
    }
    for o in ext
        .and_then(|b| b.get("cues_other"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let g = |k: &str| o.get(k);
        cue_rows.push((
            g("type").and_then(Value::as_i64).unwrap_or(0),
            g("position").and_then(Value::as_f64).unwrap_or(-1.0),
            g("length").and_then(Value::as_f64).unwrap_or(0.0),
            g("hotcue").and_then(Value::as_i64).unwrap_or(-1),
            g("label").and_then(Value::as_str).unwrap_or("").to_string(),
            g("color")
                .and_then(Value::as_i64)
                .unwrap_or(DEFAULT_CUE_COLOR),
        ));
    }
    let main_pos = cue_rows.iter().find(|c| c.0 == 2).map_or(-1.0, |c| c.1);

    // Columns: mapped ones first, then `attrs` and `blobs` for the rest.
    let mut cols: Vec<(&str, Sql)> = vec![
        ("id", Sql::Integer(mid)),
        ("artist", opt(join(&md.artists))),
        ("title", opt(md.title.clone())),
        ("album", opt(md.album.clone())),
        (
            "album_artist",
            Sql::Text(md.album_artist.clone().unwrap_or_default()),
        ),
        ("year", Sql::Text(year)),
        ("genre", opt(join(&md.genres))),
        ("tracknumber", Sql::Text(tn)),
        ("tracktotal", Sql::Text(tt)),
        ("location", Sql::Integer(mid)),
        ("comment", opt(md.comment.clone())),
        (
            "samplerate",
            p.rate.map_or(Sql::Null, |r| Sql::Integer(i64::from(r))),
        ),
        (
            "channels",
            t.audio
                .as_ref()
                .and_then(|a| a.channels)
                .map_or(Sql::Null, |c| Sql::Integer(i64::from(c))),
        ),
        ("cuepoint", Sql::Real(main_pos)),
        ("bpm", Sql::Real(bpm)),
        ("datetime_added", opt(added)),
        ("mixxx_deleted", Sql::Integer(0)),
        (
            "timesplayed",
            Sql::Integer(md.play_count.unwrap_or(0) as i64),
        ),
        ("rating", Sql::Integer(md.rating.map_or(0, i64::from))),
        ("bpm_lock", Sql::Integer(i64::from(locked))),
        ("key", Sql::Text(key_text.clone().unwrap_or_default())),
        ("key_id", Sql::Integer(i64::from(key_id))),
        (
            "color",
            md.color
                .as_deref()
                .and_then(colour_code)
                .map_or(Sql::Null, Sql::Integer),
        ),
    ];
    if let Some((v, b)) = &beats {
        cols.push(("beats_version", Sql::Text(v.clone())));
        cols.push(("beats", Sql::Blob(b.clone())));
    }
    if let Some(b) = keys_blob {
        cols.push(("keys_version", Sql::Text(KEY_MAP_VERSION.into())));
        cols.push(("keys", Sql::Blob(b)));
    }
    for (k, v) in attrs.into_iter().flatten() {
        if ATTR_COLUMNS.contains(&k.as_str()) {
            cols.push((
                ATTR_COLUMNS[ATTR_COLUMNS.iter().position(|c| c == k).unwrap_or(0)],
                sql_of(v),
            ));
        } else if k == "rating" && md.rating.is_none() {
            cols.retain(|(n, _)| *n != "rating");
            cols.push(("rating", sql_of(v)));
        } else if k == "key" && key_text.is_none() {
            cols.retain(|(n, _)| *n != "key");
            cols.push(("key", sql_of(v)));
        }
    }
    for (k, v) in blobs.into_iter().flatten() {
        if let Some(c) = BLOB_COLUMNS.iter().find(|c| **c == k) {
            if *c != "keys" {
                if let Some(b) = v.as_str().and_then(unb64) {
                    cols.push((c, Sql::Blob(b)));
                }
            }
        }
    }
    let names: Vec<&str> = cols.iter().map(|c| c.0).collect();
    let sql = format!(
        "INSERT INTO library ({}) VALUES ({})",
        names.join(", "),
        vec!["?"; names.len()].join(", ")
    );
    tx.execute(
        &sql,
        rusqlite::params_from_iter(cols.into_iter().map(|c| c.1)),
    )?;
    for (ty, pos, len, hot, label, color) in cue_rows {
        tx.execute(
            "INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (?,?,?,?,?,?,?)",
            params![mid, ty, pos, len, hot, label, color],
        )?;
    }
    Ok(())
}

fn opt(s: Option<String>) -> Sql {
    s.map_or(Sql::Null, Sql::Text)
}

/// The grid as Mixxx stores it: a `BeatGrid` for one marker, else a `BeatMap` with every beat
/// up to the final marker and one more after it, so the final tempo is on record.
fn encode_grid(g: &Grid, rate: u32) -> Option<(String, Vec<u8>)> {
    let frame = |t: f64| -> Option<i64> {
        let f = from_gapless(t, rate).round();
        (0.0..=i32::MAX as f64).contains(&f).then_some(f as i64)
    };
    let m = &g.markers;
    let last = m.last()?;
    if m.len() == 1 {
        return Some((
            BEAT_GRID_VERSION.into(),
            encode_beat_grid(frame(last.time)?, last.bpm?),
        ));
    }
    let mut frames: Vec<i64> = Vec::new();
    for w in m.windows(2) {
        let n = w[0].beats_to_next?;
        for j in 0..n {
            frames.push(frame(
                w[0].time + j as f64 * (w[1].time - w[0].time) / n as f64,
            )?);
        }
    }
    frames.push(frame(last.time)?);
    frames.push(frame(last.time + 60.0 / last.bpm?)?);
    frames.dedup();
    Some((BEAT_MAP_VERSION.into(), encode_beat_map(&frames)))
}
