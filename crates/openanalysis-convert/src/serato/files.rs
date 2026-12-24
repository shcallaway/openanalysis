//! Serato's items inside an audio file, read and written at the byte level.
//!
//! The same payload bytes sit in every container: ID3v2 `GEOB` frames (MP3, AIFF, and WAV's
//! `id3 ` chunk), Vorbis comments (FLAC) and `com.serato.dj` freeform atoms (MP4). `Items`
//! holds the payloads without the wrapper. Only the items the adapter manages are replaced;
//! every other byte of the tag is spliced across as it was (see `splice`), and the caller
//! checks that it was.

use super::payload::{b64_decode, b64_encode, wrap72};
use super::splice::{self, Piece, Print, Wanted};
use std::fs::File;
use std::path::Path;

/// The payloads of the Serato items, without the container's wrapper.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Items {
    pub markers2: Option<Vec<u8>>,
    pub markers_: Option<Vec<u8>>,
    pub beatgrid: Option<Vec<u8>>,
    pub autotags: Option<Vec<u8>>,
    pub analysis: Option<Vec<u8>>,
}

impl Items {
    /// The items the adapter writes (the rest stay as the source had them).
    pub fn managed(&self) -> [&Option<Vec<u8>>; 3] {
        [&self.markers2, &self.markers_, &self.beatgrid]
    }
}

pub(super) const MIME: &str = "application/octet-stream";

/// Which containers can be written (the rest are skipped and listed).
pub fn writable(container: &str) -> bool {
    matches!(container, "mp3" | "aiff" | "wav" | "flac" | "mp4")
}

fn err(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

fn open(path: &Path) -> Result<File, String> {
    File::open(path).map_err(|e| err(path, e))
}

/// A tag item reduced to a name and a digest of all its bytes.
pub type Item = Print;

/// What differs between two fingerprints, for the error message.
pub fn describe_diff(a: &[Item], b: &[Item]) -> String {
    let names = |v: &[Item]| v.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
    let (na, nb) = (names(a), names(b));
    if na != nb {
        let gone: Vec<_> = na.iter().filter(|n| !nb.contains(n)).collect();
        let new: Vec<_> = nb.iter().filter(|n| !na.contains(n)).collect();
        return format!(
            "items before {} after {}; gone {gone:?}, new {new:?}",
            na.len(),
            nb.len()
        );
    }
    let changed: Vec<_> = a
        .iter()
        .zip(b)
        .filter(|(x, y)| x.hash != y.hash)
        .map(|(x, _)| x.name.clone())
        .collect();
    format!("changed: {changed:?}")
}

const GEOB_NAMES: [(&str, usize); 5] = [
    ("Serato Markers2", 0),
    ("Serato Markers_", 1),
    ("Serato BeatGrid", 2),
    ("Serato Autotags", 3),
    ("Serato Analysis", 4),
];

fn id3_items(found: Vec<(String, Vec<u8>)>) -> Items {
    let mut it = Items::default();
    for (name, data) in found {
        let slot = match GEOB_NAMES.iter().find(|(n, _)| *n == name) {
            Some((_, 0)) => &mut it.markers2,
            Some((_, 1)) => &mut it.markers_,
            Some((_, 2)) => &mut it.beatgrid,
            Some((_, 3)) => &mut it.autotags,
            Some((_, 4)) => &mut it.analysis,
            _ => continue,
        };
        *slot = Some(data);
    }
    it
}

// ---- Vorbis comments (FLAC) and freeform atoms (MP4) ------------------------------------

/// `application/octet-stream\0\0<name>\0<data>`, base64 without padding.
fn wrapped_value(name: &str, data: &[u8], lines: bool) -> String {
    let mut b = MIME.as_bytes().to_vec();
    b.extend_from_slice(&[0, 0]);
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    b.extend_from_slice(data);
    let s = b64_encode(&b);
    if lines {
        wrap72(&s)
    } else {
        s
    }
}

fn unwrap_value(text: &str) -> Option<(String, Vec<u8>)> {
    let b = b64_decode(text).ok()?;
    let mime = b.iter().position(|&c| c == 0)?;
    if b.get(mime + 1) != Some(&0) {
        return None;
    }
    let rest = &b[mime + 2..];
    let n = rest.iter().position(|&c| c == 0)?;
    Some((
        String::from_utf8_lossy(&rest[..n]).into_owned(),
        rest[n + 1..].to_vec(),
    ))
}

const FLAC_KEYS: [(&str, usize); 4] = [
    ("SERATO_MARKERS_V2", 0),
    ("SERATO_BEATGRID", 2),
    ("SERATO_AUTOGAIN", 3),
    ("SERATO_ANALYSIS", 4),
];

fn flac_items(found: Vec<(String, Vec<u8>)>) -> Items {
    let mut it = Items::default();
    for (key, slot) in FLAC_KEYS {
        // The first comment with the key, as a Vorbis reader would pick it.
        let Some((_, v)) = found.iter().find(|(k, _)| k == key) else {
            continue;
        };
        let Some((_, data)) = unwrap_value(&String::from_utf8_lossy(v)) else {
            continue;
        };
        match slot {
            0 => it.markers2 = Some(data),
            2 => it.beatgrid = Some(data),
            3 => it.autotags = Some(data),
            _ => it.analysis = Some(data),
        }
    }
    it
}

fn mp4_items(found: Vec<(String, Vec<u8>)>) -> Items {
    let get = |n: &str| {
        let (_, v) = found.iter().find(|(k, _)| k == n)?;
        unwrap_value(&String::from_utf8_lossy(v)).map(|x| x.1)
    };
    Items {
        markers2: get("markersv2"),
        markers_: get("markers"),
        beatgrid: get("beatgrid"),
        autotags: get("autgain"),
        analysis: None,
    }
}

// ---- per-container entry points ---------------------------------------------------------

pub fn read_items(path: &Path, container: &str) -> Result<Items, String> {
    let mut f = open(path)?;
    let r = match container {
        "mp3" => splice::mp3_items(&mut f).map(id3_items),
        "aiff" => splice::riff_items(&mut f, false).map(id3_items),
        "wav" => splice::riff_items(&mut f, true).map(id3_items),
        "flac" => splice::flac_items(&mut f).map(flac_items),
        "mp4" => splice::mp4_items(&mut f).map(mp4_items),
        _ => Ok(Items::default()),
    };
    r.map_err(|e| err(path, e))
}

/// Writes the file at `dst`: `src` with the managed Serato items replaced by `it` and every
/// other byte of the tag as it was. `src` is never changed.
pub fn write_items(src: &Path, dst: &Path, container: &str, it: &Items) -> Result<(), String> {
    let mut f = open(src)?;
    let flac_keys = |it: &Items| {
        [
            (
                "SERATO_MARKERS_V2",
                it.markers2
                    .as_ref()
                    .map(|d| wrapped_value("Serato Markers2", d, true)),
            ),
            (
                "SERATO_BEATGRID",
                it.beatgrid
                    .as_ref()
                    .map(|d| wrapped_value("Serato BeatGrid", d, true)),
            ),
        ]
    };
    let pieces: Result<Vec<Piece>, String> = match container {
        "mp3" | "aiff" | "wav" => {
            let w = Wanted {
                markers2: &it.markers2,
                markers_: &it.markers_,
                beatgrid: &it.beatgrid,
            };
            match container {
                "mp3" => splice::mp3_splice(&mut f, &w),
                "aiff" => splice::riff_splice(&mut f, false, &w),
                _ => splice::riff_splice(&mut f, true, &w),
            }
        }
        "flac" => splice::flac_splice(&mut f, &flac_keys(it)),
        "mp4" => {
            let wrap = |n: &'static str, d: &Option<Vec<u8>>, lines: bool| {
                (n, d.as_ref().map(|d| wrapped_value(label(n), d, lines)))
            };
            splice::mp4_splice(
                &mut f,
                &[
                    wrap("markersv2", &it.markers2, true),
                    wrap("markers", &it.markers_, true),
                    wrap("beatgrid", &it.beatgrid, false),
                ],
            )
        }
        other => Err(format!("cannot write {other} files")),
    };
    let pieces = pieces.map_err(|e| err(src, e))?;
    let mut out = File::create(dst).map_err(|e| err(dst, e))?;
    splice::assemble(&mut f, &pieces, &mut out).map_err(|e| err(dst, e))
}

fn label(atom: &str) -> &'static str {
    match atom {
        "markersv2" => "Serato Markers2",
        "markers" => "Serato Markers_",
        _ => "Serato BeatGrid",
    }
}

/// A digest per piece of the file that is not one of the managed Serato items, in order.
/// Two files with the same fingerprint have the same other tag bytes, the same audio and the
/// same trailers.
pub fn fingerprint(path: &Path, container: &str) -> Result<Vec<Item>, String> {
    let mut f = open(path)?;
    let r = match container {
        "mp3" => splice::mp3_others(&mut f),
        "aiff" => splice::riff_others(&mut f, false),
        "wav" => splice::riff_others(&mut f, true),
        "flac" => splice::flac_others(&mut f),
        "mp4" => splice::mp4_others(&mut f),
        _ => Ok(Vec::new()),
    };
    r.map_err(|e| err(path, e))
}
