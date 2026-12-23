//! Serato's items inside an audio file, read and written with lofty.
//!
//! The same payload bytes sit in every container: ID3v2 `GEOB` frames (MP3, AIFF), Vorbis
//! comments (FLAC) and `com.serato.dj` freeform atoms (MP4). `Items` holds the payloads
//! without the wrapper. Only the items the adapter manages are ever replaced; everything
//! else in the tag is left to lofty untouched, and the caller checks that it was.

use super::payload::{b64_decode, b64_encode, wrap72};
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::id3::v2::{BinaryFrame, Frame, FrameId, Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::OggPictureStorage;
use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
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

const MIME: &str = "application/octet-stream";

/// Which containers can be written (the rest are skipped and listed).
pub fn writable(container: &str) -> bool {
    matches!(container, "mp3" | "aiff" | "flac" | "mp4")
}

fn read_opts() -> ParseOptions {
    ParseOptions::new()
        .read_properties(false)
        .implicit_conversions(false)
}

fn err(path: &Path, e: impl std::error::Error) -> String {
    let mut msg = format!("{}: {e}", path.display());
    let mut cause = e.source();
    while let Some(c) = cause {
        msg.push_str(&format!(": {c}"));
        cause = c.source();
    }
    msg
}

fn open(path: &Path) -> Result<File, String> {
    File::open(path).map_err(|e| err(path, e))
}

/// A tag item reduced to a name and a hash of everything in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub name: String,
    hash: String,
}

impl Item {
    fn new(name: &str, content: &str) -> Self {
        Item {
            name: name.to_string(),
            hash: hash_of(content),
        }
    }
}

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

fn hash_of(s: &str) -> String {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish())
}

// ---- GEOB (ID3v2) ---------------------------------------------------------------------

const GEOB_NAMES: [(&str, usize); 6] = [
    ("Serato Markers2", 0),
    ("Serato Markers_", 1),
    ("Serato BeatGrid", 2),
    ("Serato Autotags", 3),
    ("Serato Analysis", 4),
    ("Serato Overview", 5),
];

fn geob_bytes(name: &str, data: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8];
    b.extend_from_slice(MIME.as_bytes());
    b.push(0);
    b.push(0);
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    b.extend_from_slice(data);
    b
}

/// (descriptor, data) of a Latin-1 or UTF-8 `GEOB` frame.
fn geob_parse(b: &[u8]) -> Option<(String, Vec<u8>)> {
    if b.len() < 4 || !matches!(b[0], 0 | 3) {
        return None;
    }
    let mut p = 1;
    let mut fields = Vec::new();
    for _ in 0..3 {
        let n = b.get(p..)?.iter().position(|&c| c == 0)?;
        fields.push(String::from_utf8_lossy(&b[p..p + n]).into_owned());
        p += n + 1;
    }
    Some((fields.pop()?, b[p..].to_vec()))
}

fn geob_name(f: &Frame<'_>) -> Option<(String, Vec<u8>)> {
    match f {
        Frame::Binary(bf) if f.id_str() == "GEOB" => geob_parse(&bf.data),
        _ => None,
    }
}

fn is_managed_geob(f: &Frame<'_>) -> bool {
    geob_name(f).is_some_and(|(n, _)| {
        matches!(
            n.as_str(),
            "Serato Markers2" | "Serato Markers_" | "Serato BeatGrid"
        )
    })
}

fn id3_items(tag: &Id3v2Tag) -> Items {
    let mut it = Items::default();
    for f in tag.iter() {
        let Some((name, data)) = geob_name(f) else {
            continue;
        };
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

fn id3_apply(tag: &mut Id3v2Tag, it: &Items) {
    tag.retain(|f| !is_managed_geob(f));
    for (name, data) in [
        ("Serato Markers2", &it.markers2),
        ("Serato Markers_", &it.markers_),
        ("Serato BeatGrid", &it.beatgrid),
    ] {
        if let Some(d) = data {
            let id = FrameId::Valid("GEOB".into());
            tag.insert(Frame::Binary(BinaryFrame::new(id, geob_bytes(name, d))));
        }
    }
}

fn id3_fingerprint(tag: &Id3v2Tag) -> Vec<Item> {
    tag.iter()
        .filter(|f| !is_managed_geob(f))
        .map(|f| Item::new(f.id_str(), &format!("{f:?}")))
        .collect()
}

/// `keep_version`: write an ID3v2.3 tag as ID3v2.3 (lofty then re-expresses 2.4-only frames
/// such as TDRC the 2.3 way). Without it the tag is written as ID3v2.4, which keeps every
/// frame as it is.
fn id3_write_options(tag: &Id3v2Tag, keep_version: bool) -> WriteOptions {
    let mut w = WriteOptions::default();
    if keep_version && tag.original_version() == Id3v2Version::V3 {
        w = w.use_id3v23(true);
    }
    w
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

fn is_managed_flac(key: &str) -> bool {
    key.eq_ignore_ascii_case("SERATO_MARKERS_V2") || key.eq_ignore_ascii_case("SERATO_BEATGRID")
}

fn flac_items(vc: &lofty::ogg::tag::VorbisComments) -> Items {
    let mut it = Items::default();
    for (key, slot) in FLAC_KEYS {
        let Some(v) = vc.get(key) else { continue };
        let Some((_, data)) = unwrap_value(v) else {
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

fn flac_apply(vc: &mut lofty::ogg::tag::VorbisComments, it: &Items) {
    for (key, name, data) in [
        ("SERATO_MARKERS_V2", "Serato Markers2", &it.markers2),
        ("SERATO_BEATGRID", "Serato BeatGrid", &it.beatgrid),
    ] {
        let _ = vc.remove(key).count();
        if let Some(d) = data {
            vc.push(key.to_string(), wrapped_value(name, d, true));
        }
    }
}

const MEAN: &str = "com.serato.dj";

fn ident(name: &str) -> AtomIdent<'static> {
    AtomIdent::Freeform {
        mean: MEAN.into(),
        name: name.to_string().into(),
    }
}

fn atom_text(ilst: &Ilst, name: &str) -> Option<String> {
    let a = ilst.get(&ident(name))?;
    a.data().find_map(|d| match d {
        AtomData::UTF8(s) | AtomData::UTF16(s) => Some(s.clone()),
        AtomData::Unknown { data, .. } => String::from_utf8(data.clone()).ok(),
        _ => None,
    })
}

fn mp4_items(ilst: &Ilst) -> Items {
    let get = |n: &str| {
        atom_text(ilst, n)
            .and_then(|t| unwrap_value(&t))
            .map(|x| x.1)
    };
    Items {
        markers2: get("markersv2"),
        markers_: get("markers"),
        beatgrid: get("beatgrid"),
        autotags: get("autgain"),
        analysis: None,
    }
}

fn mp4_apply(ilst: &mut Ilst, it: &Items) {
    for (atom, name, data, lines) in [
        ("markersv2", "Serato Markers2", &it.markers2, true),
        ("markers", "Serato Markers_", &it.markers_, true),
        ("beatgrid", "Serato BeatGrid", &it.beatgrid, false),
    ] {
        let _ = ilst.remove(&ident(atom)).count();
        if let Some(d) = data {
            let v = wrapped_value(name, d, lines);
            ilst.insert(Atom::new(ident(atom), AtomData::UTF8(v)));
        }
    }
}

fn mp4_fingerprint(ilst: &Ilst) -> Vec<Item> {
    let managed = ["markersv2", "markers", "beatgrid"];
    ilst.into_iter()
        .filter(|a| match a.ident() {
            AtomIdent::Freeform { mean, name } => {
                !(mean.as_ref() == MEAN && managed.contains(&name.as_ref()))
            }
            _ => true,
        })
        .map(|a| Item::new(&format!("{:?}", a.ident()), &format!("{a:?}")))
        .collect()
}

// ---- per-container entry points ---------------------------------------------------------

pub fn read_items(path: &Path, container: &str) -> Result<Items, String> {
    let mut f = open(path)?;
    match container {
        "mp3" => {
            let m = MpegFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(m.id3v2().map(id3_items).unwrap_or_default())
        }
        "aiff" => {
            let a = AiffFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(a.id3v2().map(id3_items).unwrap_or_default())
        }
        "flac" => {
            let a = FlacFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(a.vorbis_comments().map(flac_items).unwrap_or_default())
        }
        "mp4" => {
            let a = Mp4File::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(a.ilst().map(mp4_items).unwrap_or_default())
        }
        _ => Ok(Items::default()),
    }
}

/// Replaces the managed items in the file at `path` (a copy) and saves it in place.
pub fn write_items(
    path: &Path,
    container: &str,
    it: &Items,
    keep_version: bool,
) -> Result<(), String> {
    let mut f = open(path)?;
    match container {
        "mp3" => {
            let mut m = MpegFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            let mut tag = m.id3v2().cloned().unwrap_or_default();
            id3_apply(&mut tag, it);
            let w = id3_write_options(&tag, keep_version);
            m.set_id3v2(tag);
            drop(f);
            m.save_to_path(path, w).map_err(|e| err(path, e))
        }
        "aiff" => {
            let mut a = AiffFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            let mut tag = a.id3v2().cloned().unwrap_or_default();
            id3_apply(&mut tag, it);
            let w = id3_write_options(&tag, keep_version);
            a.set_id3v2(tag);
            drop(f);
            a.save_to_path(path, w).map_err(|e| err(path, e))
        }
        "flac" => {
            let mut a = FlacFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            let mut vc = a.vorbis_comments().cloned().unwrap_or_default();
            flac_apply(&mut vc, it);
            a.set_vorbis_comments(vc);
            drop(f);
            a.save_to_path(path, WriteOptions::default())
                .map_err(|e| err(path, e))
        }
        "mp4" => {
            let mut a = Mp4File::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            let mut ilst = a.ilst().cloned().unwrap_or_default();
            mp4_apply(&mut ilst, it);
            a.set_ilst(ilst);
            drop(f);
            a.save_to_path(path, WriteOptions::default())
                .map_err(|e| err(path, e))
        }
        other => Err(format!("{}: cannot write {other} files", path.display())),
    }
}

/// A hash per tag item that is not one of the managed Serato items, in order. Two files
/// with the same fingerprint have the same other tags.
pub fn fingerprint(path: &Path, container: &str) -> Result<Vec<Item>, String> {
    let mut f = open(path)?;
    match container {
        "mp3" => {
            let m = MpegFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(m.id3v2().map(id3_fingerprint).unwrap_or_default())
        }
        "aiff" => {
            let a = AiffFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(a.id3v2().map(id3_fingerprint).unwrap_or_default())
        }
        "flac" => {
            let a = FlacFile::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            let mut out = Vec::new();
            if let Some(vc) = a.vorbis_comments() {
                out.push(Item::new("vendor", vc.vendor()));
                for (k, v) in vc.items().filter(|(k, _)| !is_managed_flac(k)) {
                    out.push(Item::new(
                        &k.to_ascii_uppercase(),
                        &format!("{}={v}", k.to_ascii_uppercase()),
                    ));
                }
            }
            for p in a.pictures() {
                out.push(Item::new("picture info", &format!("{:?}", p.1)));
                out.push(Item::new("picture", &format!("{:?}", p.0.data())));
            }
            Ok(out)
        }
        "mp4" => {
            let a = Mp4File::read_from(&mut f, read_opts()).map_err(|e| err(path, e))?;
            Ok(a.ilst().map(mp4_fingerprint).unwrap_or_default())
        }
        _ => Ok(Vec::new()),
    }
}
