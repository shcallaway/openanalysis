//! Reading a file's own tags (ID3v1/v2, Vorbis comments, MP4 atoms, RIFF INFO) into the
//! spec's existing `metadata` fields (section 11), `identity.isrc` and
//! `identity.musicbrainz_recording_id`.
//!
//! Read only: the file is opened for reading and never written. A tag that cannot be read or
//! holds nothing usable gives `None`; it never fails the analysis. Values that do not map to a
//! spec field (lyrics, cover art, sort orders, vendor frames) are dropped, not parked in `ext`.

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::id3::v2::{Frame, FrameId, Id3v2Tag};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{AtomData, AtomIdent, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag};
use std::borrow::Cow;
use std::fs::File;
use std::path::Path;

/// What one file's tags say, in spec terms. Every field is absent when the tags do not hold a
/// usable value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileTags {
    pub title: Option<String>,
    pub artists: Option<Vec<String>>,
    pub remixers: Option<Vec<String>>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genres: Option<Vec<String>>,
    pub label: Option<String>,
    pub year: Option<u32>,
    /// RFC 3339 full-date, only when the tag holds a whole date.
    pub release_date: Option<String>,
    pub track_number: Option<u32>,
    pub track_total: Option<u32>,
    pub disc_number: Option<u32>,
    pub disc_total: Option<u32>,
    pub comment: Option<String>,
    /// 1 to 5; unrated is `None`.
    pub rating: Option<u8>,
    /// The tag's tempo value, nothing measured.
    pub bpm: Option<f64>,
    pub isrc: Option<String>,
    pub musicbrainz_recording_id: Option<String>,
}

impl FileTags {
    /// Does the file's tags hold anything the spec has a place for?
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Read the tags of `path`. `None` when there are none or they are unreadable.
pub fn read_tags(path: &Path) -> Option<FileTags> {
    let tagged = Probe::open(path)
        .ok()?
        .options(ParseOptions::new().read_properties(false))
        .read()
        .ok()?;
    // The primary tag (ID3v2 for MP3) first, so it wins over a stale ID3v1 or APE trailer.
    let mut tags: Vec<&Tag> = Vec::new();
    if let Some(p) = tagged.primary_tag() {
        tags.push(p);
    }
    for t in tagged.tags() {
        if !tags.iter().any(|seen| seen.tag_type() == t.tag_type()) {
            tags.push(t);
        }
    }
    if tags.is_empty() {
        return None;
    }
    let mut out = merge(&tags);
    // lofty keeps ID3v2 POPM frames out of its generic tag, so read them from the ID3v2 tag.
    out.rating = out.rating.or_else(|| popm_rating(path, tagged.file_type()));
    if tagged.file_type() == FileType::Mp4 {
        mp4_supplement(path, &mut out);
    }
    (!out.is_empty()).then_some(out)
}

/// lofty's generic tag keeps one value of a multi-value MP4 atom and drops the integer `tmpo`
/// tempo, so read those from the `ilst` atoms: every `data` child of the artist and genre atoms,
/// and the tempo.
fn mp4_supplement(path: &Path, out: &mut FileTags) {
    let options = ParseOptions::new().read_properties(false);
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let Ok(mp4) = Mp4File::read_from(&mut file, options) else {
        return;
    };
    let Some(ilst) = mp4.ilst() else {
        return;
    };
    let values = |fourcc: [u8; 4]| -> Option<Vec<String>> {
        let atom = ilst.get(&AtomIdent::Fourcc(fourcc))?;
        let mut vals: Vec<String> = Vec::new();
        for d in atom.data() {
            if let AtomData::UTF8(t) | AtomData::UTF16(t) = d {
                for part in t.split('\0') {
                    let part = part.trim();
                    if !part.is_empty() && !vals.iter().any(|v| v == part) {
                        vals.push(part.to_string());
                    }
                }
            }
        }
        (!vals.is_empty()).then_some(vals)
    };
    for (fourcc, field) in [
        (*b"\xa9ART", &mut out.artists),
        (*b"\xa9gen", &mut out.genres),
    ] {
        if let Some(v) = values(fourcc) {
            if field.as_ref().is_none_or(|old| v.len() > old.len()) {
                *field = Some(v);
            }
        }
    }
    if out.bpm.is_none() {
        let tempo = ilst
            .get(&AtomIdent::Fourcc(*b"tmpo"))
            .and_then(|a| {
                a.data().find_map(|d| match d {
                    AtomData::SignedInteger(n) => Some(f64::from(*n)),
                    AtomData::UnsignedInteger(n) => Some(f64::from(*n)),
                    _ => None,
                })
            })
            .filter(|v| (20.0..=999.0).contains(v));
        out.bpm = tempo;
    }
}

fn merge(tags: &[&Tag]) -> FileTags {
    let first = |f: &dyn Fn(&Tag) -> Option<String>| tags.iter().find_map(|t| f(t));
    let first_list = |key: ItemKey| tags.iter().find_map(|t| list(t, &key));
    let date = tags.iter().find_map(|t| date_of(t)).unwrap_or_default();
    let (track_number, track_total) = pair(tags, |t| t.track(), |t| t.track_total());
    let (disc_number, disc_total) = pair(tags, |t| t.disk(), |t| t.disk_total());
    FileTags {
        title: first(&|t| clean(t.title().as_deref())),
        artists: first_list(ItemKey::TrackArtist),
        remixers: first_list(ItemKey::Remixer),
        album: first(&|t| clean(t.album().as_deref())),
        album_artist: first(&|t| clean(t.get_string(&ItemKey::AlbumArtist))),
        genres: first_list(ItemKey::Genre),
        label: first(&|t| clean(t.get_string(&ItemKey::Label))),
        year: date.year,
        release_date: date.release_date,
        track_number,
        track_total,
        disc_number,
        disc_total,
        comment: first(&|t| clean(t.comment().as_deref())),
        rating: tags.iter().find_map(|t| rating_of(t)),
        bpm: tags.iter().find_map(|t| bpm_of(t)),
        isrc: first(&|t| t.get_string(&ItemKey::Isrc).and_then(isrc)),
        musicbrainz_recording_id: first(&|t| {
            t.get_string(&ItemKey::MusicBrainzRecordingId)
                .and_then(uuid)
        }),
    }
}

/// Trimmed text; empty is absent. NUL bytes end a value (ID3 multi-value separator).
fn clean(s: Option<&str>) -> Option<String> {
    let s = s?.split('\0').next()?.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Every value of a multi-value item, in order, each trimmed, duplicates removed. Repeated
/// Vorbis fields and NUL-separated ID3 values are separate values; a value is never split on
/// commas or slashes (artist names contain them).
fn list(tag: &Tag, key: &ItemKey) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for raw in tag.get_strings(key) {
        for part in raw.split('\0') {
            let part = part.trim();
            if !part.is_empty() && !out.iter().any(|v| v == part) {
                out.push(part.to_string());
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A number and its total: from one tag only, so `3/12` and a separate total never mix tags.
/// Zero means absent, and a total below the number is dropped (spec section 15, rule 10).
fn pair(
    tags: &[&Tag],
    number: impl Fn(&Tag) -> Option<u32>,
    total: impl Fn(&Tag) -> Option<u32>,
) -> (Option<u32>, Option<u32>) {
    for t in tags {
        let n = number(t).filter(|&n| n > 0);
        let tot = total(t).filter(|&n| n > 0);
        if n.is_some() || tot.is_some() {
            return match (n, tot) {
                (Some(n), Some(tot)) if tot < n => (Some(n), None),
                other => other,
            };
        }
    }
    (None, None)
}

#[derive(Default)]
struct Date {
    year: Option<u32>,
    release_date: Option<String>,
}

/// A recording date or year tag. A full date fills `release_date` and `year` is its year; a
/// year (alone or with a month) fills `year` only (spec section 11).
fn date_of(tag: &Tag) -> Option<Date> {
    for key in [ItemKey::RecordingDate, ItemKey::Year] {
        let Some(text) = tag.get_string(&key) else {
            continue;
        };
        if let Some(d) = parse_date(text) {
            return Some(d);
        }
    }
    None
}

fn parse_date(text: &str) -> Option<Date> {
    let text = text.trim();
    let digits = |s: &str, n: usize| {
        (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let mut parts = text.get(..10.min(text.len()))?.split('-');
    let year = digits(parts.next()?, 4).filter(|&y| y > 0)?;
    let month = parts.next().and_then(|m| digits(m, 2));
    let day = parts.next().and_then(|d| digits(d, 2));
    let release_date = match (month, day) {
        (Some(m), Some(d)) if (1..=12).contains(&m) && (1..=days_in(year, m)).contains(&d) => {
            Some(format!("{year:04}-{m:02}-{d:02}"))
        }
        _ => None,
    };
    Some(Date {
        year: Some(year),
        release_date,
    })
}

fn days_in(year: u32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Stars from a text rating (Vorbis `RATING`, MP4): 1-5 stars, a 0-100 scale, or a 0-1 fraction.
fn rating_of(tag: &Tag) -> Option<u8> {
    match tag.get(&ItemKey::Popularimeter)?.value() {
        ItemValue::Text(t) => text_stars(t),
        _ => None,
    }
}

/// The first rated POPM frame of the file's ID3v2 tag (MP3, WAV, AIFF), as stars.
fn popm_rating(path: &Path, file_type: FileType) -> Option<u8> {
    let mut file = File::open(path).ok()?;
    let options = ParseOptions::new().read_properties(false);
    let id3: Id3v2Tag = match file_type {
        FileType::Mpeg => MpegFile::read_from(&mut file, options)
            .ok()?
            .id3v2()?
            .clone(),
        FileType::Wav => WavFile::read_from(&mut file, options)
            .ok()?
            .id3v2()?
            .clone(),
        FileType::Aiff => AiffFile::read_from(&mut file, options)
            .ok()?
            .id3v2()?
            .clone(),
        _ => return None,
    };
    match id3.get(&FrameId::Valid(Cow::Borrowed("POPM")))? {
        Frame::Popularimeter(p) => popm_stars(p.rating),
        _ => None,
    }
}

fn popm_stars(byte: u8) -> Option<u8> {
    match byte {
        0 => None,
        1..=31 => Some(1),
        32..=95 => Some(2),
        96..=159 => Some(3),
        160..=223 => Some(4),
        224..=255 => Some(5),
    }
}

fn text_stars(text: &str) -> Option<u8> {
    let v: f64 = text.trim().parse().ok()?;
    if !v.is_finite() || v <= 0.0 {
        return None;
    }
    let stars = if v <= 1.0 && text.contains('.') {
        (v * 5.0).round()
    } else if v <= 5.0 {
        v.round()
    } else {
        (v / 20.0).round()
    };
    Some(stars.clamp(1.0, 5.0) as u8)
}

/// The tag's tempo; the schema allows 20 to 999.
fn bpm_of(tag: &Tag) -> Option<f64> {
    [ItemKey::Bpm, ItemKey::IntegerBpm].iter().find_map(|k| {
        let v: f64 = tag.get_string(k)?.trim().replace(',', ".").parse().ok()?;
        ((20.0..=999.0).contains(&v)).then_some(v)
    })
}

/// A valid ISRC (hyphens allowed in the tag, none in the spec value), upper case.
fn isrc(text: &str) -> Option<String> {
    let s: String = text
        .trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let b = s.as_bytes();
    let ok = b.len() == 12
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..5].iter().all(u8::is_ascii_alphanumeric)
        && b[5..].iter().all(u8::is_ascii_digit);
    ok.then_some(s)
}

/// A UUID in the spec's lowercase form.
fn uuid(text: &str) -> Option<String> {
    let s = text.trim().to_ascii_lowercase();
    let groups: Vec<&str> = s.split('-').collect();
    let ok = groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()));
    ok.then_some(s)
}
