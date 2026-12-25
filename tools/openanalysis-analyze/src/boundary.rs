//! Where a decoder puts time zero, compared with the spec's `gapless-v1` clock.
//!
//! The analyzer decodes with symphonia 0.5.5 (gapless on). The openanalysis timing
//! vectors (P0b, P4) measured it against the spec clock: it matches for WAV,
//! FLAC, AIFF and MP3 with a LAME extension symphonia trusts, and runs late
//! (positive offset) for every other MP3 (529 samples, or the signalled delay
//! plus 529 when only the spec trusts the extension or an ID3 `iTunSMPB` gives
//! the priming) and for all AAC/M4A (+ the file's priming: 1024 from
//! ffmpeg, 2112 from Apple). symphonia exposes neither the edit list nor
//! `iTunSMPB`, so this module reads them from the file itself.
//!
//! `decoder_time = spec_time + offset / sample_rate`. The analyzer subtracts the offset
//! from every position it measures on the decoder's clock before writing it.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// MP3 decoder delay the spec removes from a file with no tag (spec section 4).
const MP3_DECODER_DELAY: u32 = 529;
/// A moov box bigger than this is not read: it would be a corrupt or hostile file.
const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;

/// The offset for one file.
#[derive(Debug, Clone, PartialEq)]
pub struct Offset {
    /// Samples, at the file's own sample rate.
    pub samples: u32,
    /// A sample rate the container itself states (the MP4 media timescale), for
    /// callers that have no `sample_rate_hz` for the track.
    pub sample_rate: Option<u32>,
    /// The timeline's length in seconds when the file signals one (spec section 4:
    /// an edit list, an `iTunSMPB` valid-sample count). `None`: take the decoded length.
    pub length_secs: Option<f64>,
    /// The same length in samples at the stream's own rate (MP3 `iTunSMPB`), when the file
    /// signals it that way.
    pub length_samples: Option<u64>,
    /// Samples the spec removes at the end that symphonia leaves in (the padding of a LAME
    /// extension symphonia ignores, less the decoder delay).
    pub end_trim: u32,
    /// Which row of the P0b table applied, for the import log.
    pub class: &'static str,
}

impl Offset {
    fn zero(class: &'static str) -> Self {
        Offset {
            samples: 0,
            sample_rate: None,
            length_secs: None,
            length_samples: None,
            end_trim: 0,
            class,
        }
    }
}

/// Offset of the file at `path`. Blocking: call from `spawn_blocking`.
pub fn decoder_offset(path: &Path) -> Result<Offset> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; 12];
    let n = read_up_to(&mut f, &mut head)?;
    let head = &head[..n];
    if head.len() >= 12
        && (&head[..4] == b"RIFF" || &head[..4] == b"RF64")
        && &head[8..12] == b"WAVE"
    {
        return Ok(Offset::zero("wav"));
    }
    if head.len() >= 12 && &head[..4] == b"FORM" && matches!(&head[8..12], b"AIFF" | b"AIFC") {
        return Ok(Offset::zero("aiff"));
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return mp4_offset(&mut f, len);
    }
    if head.len() >= 4 && &head[..4] == b"OggS" {
        return Ok(Offset::zero("ogg"));
    }
    // MP3 or FLAC, possibly behind an ID3v2 tag.
    let start = skip_id3v2(&mut f, len)?;
    f.seek(SeekFrom::Start(start))?;
    let mut magic = [0u8; 4];
    let n = read_up_to(&mut f, &mut magic)?;
    if n == 4 && &magic == b"fLaC" {
        return Ok(Offset::zero("flac"));
    }
    mp3_offset(&mut f, start, len)
}

/// Encoder strings the spec (and symphonia) take as a LAME extension.
const LAME_LIKE: [&[u8; 4]; 3] = [b"LAME", b"Lavf", b"Lavc"];
/// LAME extension layout, from the encoder string: delay/padding at +21, tag CRC at +34.
const LAME_DELAY_AT: usize = 21;
const LAME_CRC_AT: usize = 34;

/// LAME tag CRC: CRC-16/ARC over the frame up to the CRC field.
fn lame_crc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// The priming value of an `iTunSMPB` comment in an MP3's ID3v2 tag, as iTunes
/// writes it (latin-1, UTF-8 or UTF-16 text): the second hex value.
fn id3_itunsmpb(id3: &[u8]) -> Option<(u32, Option<u64>)> {
    let ascii = b"iTunSMPB";
    let wide: Vec<u8> = ascii.iter().flat_map(|&b| [b, 0]).collect();
    let after = match id3.windows(ascii.len()).position(|w| w == ascii) {
        Some(at) => at + ascii.len(),
        None => id3.windows(wide.len()).position(|w| w == wide.as_slice())? + wide.len(),
    };
    let tail = id3.get(after..(after + 240).min(id3.len()))?;
    let text: String = tail
        .iter()
        .filter(|b| b.is_ascii_hexdigit() || **b == b' ')
        .map(|&b| char::from(b))
        .collect();
    let mut fields = text.split_whitespace();
    let priming = u32::from_str_radix(fields.nth(1)?, 16).ok()?;
    let valid = fields.nth(1).and_then(|v| u64::from_str_radix(v, 16).ok());
    Some((priming, valid))
}

/// No LAME extension the spec trusts: an ID3 `iTunSMPB` gives the priming, else 529.
fn mp3_untagged(id3: &[u8], class: &'static str) -> Offset {
    match id3_itunsmpb(id3) {
        Some((priming, valid)) => Offset {
            samples: priming + MP3_DECODER_DELAY,
            sample_rate: None,
            length_secs: None,
            length_samples: valid,
            end_trim: 0,
            class: "mp3 with ID3 iTunSMPB",
        },
        None => Offset {
            samples: MP3_DECODER_DELAY,
            sample_rate: None,
            length_secs: None,
            length_samples: None,
            end_trim: 0,
            class,
        },
    }
}

fn read_up_to(f: &mut File, buf: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = f.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

/// Offset just past any ID3v2 tag(s) at the start of the file.
fn skip_id3v2(f: &mut File, len: u64) -> Result<u64> {
    let mut pos = 0u64;
    loop {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 10];
        if read_up_to(f, &mut h)? < 10 || &h[..3] != b"ID3" {
            return Ok(pos);
        }
        let size = (u64::from(h[6] & 0x7f) << 21)
            | (u64::from(h[7] & 0x7f) << 14)
            | (u64::from(h[8] & 0x7f) << 7)
            | u64::from(h[9] & 0x7f);
        let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
        pos += 10 + size + footer;
        if pos >= len {
            return Ok(len);
        }
    }
}

/// MP3 (spec section 4). The spec trusts a LAME extension whose encoder string
/// begins with LAME/Lavf/Lavc or whose tag CRC is valid; symphonia trusts it only
/// with one of those strings and, for `LAME` or a CRC-protected frame, a valid
/// CRC. The offset is 0 when symphonia trims what the spec trims, the
/// extension's delay plus 529 when only the spec trusts it (re-tagged
/// `Lame3.100` files), otherwise an ID3 `iTunSMPB` priming plus 529 (iTunes
/// MP3s), else 529.
fn mp3_offset(f: &mut File, start: u64, len: u64) -> Result<Offset> {
    const SCAN: u64 = 64 * 1024;
    let mut id3 = vec![0u8; start.min(MAX_MOOV_BYTES) as usize];
    f.seek(SeekFrom::Start(0))?;
    let n = read_up_to(f, &mut id3)?;
    id3.truncate(n);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; SCAN.min(len.saturating_sub(start)) as usize];
    let n = read_up_to(f, &mut buf)?;
    buf.truncate(n);
    for i in 0..buf.len().saturating_sub(4) {
        let Some(frame) = Mp3Frame::parse(&buf[i..i + 4]) else {
            continue;
        };
        let tag_at = i + 4 + if frame.crc { 2 } else { 0 } + frame.side_info;
        let Some(tag) = buf.get(tag_at..) else {
            break;
        };
        if tag.len() >= 8 && (&tag[..4] == b"Xing" || &tag[..4] == b"Info") {
            let flags = u32::from_be_bytes([tag[4], tag[5], tag[6], tag[7]]);
            let mut at = 8usize;
            if flags & 1 != 0 {
                at += 4;
            }
            if flags & 2 != 0 {
                at += 4;
            }
            if flags & 4 != 0 {
                at += 100;
            }
            if flags & 8 != 0 {
                at += 4;
            }
            let Some(ext) = tag.get(at..at + LAME_CRC_AT + 2) else {
                return Ok(mp3_untagged(&id3, "mp3, Xing tag without LAME extension"));
            };
            let lame_like = LAME_LIKE.iter().any(|s| ext[..4] == s[..]);
            let stored = u16::from_be_bytes([ext[LAME_CRC_AT], ext[LAME_CRC_AT + 1]]);
            let crc_ok = lame_crc(&buf[i..tag_at + at + LAME_CRC_AT]) == stored;
            let symphonia_trusts = lame_like && (crc_ok || !(frame.crc || &ext[..4] == b"LAME"));
            if symphonia_trusts {
                return Ok(Offset::zero("mp3 with LAME extension"));
            }
            if lame_like || crc_ok {
                let d = &ext[LAME_DELAY_AT..LAME_DELAY_AT + 2];
                let delay = (u32::from(d[0]) << 4) | (u32::from(d[1]) >> 4);
                let padding = (u32::from(ext[LAME_DELAY_AT + 1] & 0x0f) << 8)
                    | u32::from(ext[LAME_DELAY_AT + 2]);
                return Ok(Offset {
                    samples: delay + MP3_DECODER_DELAY,
                    sample_rate: None,
                    length_secs: None,
                    length_samples: None,
                    end_trim: padding.saturating_sub(MP3_DECODER_DELAY),
                    class: "mp3, LAME extension symphonia ignores",
                });
            }
            return Ok(mp3_untagged(&id3, "mp3, Xing tag without LAME extension"));
        }
        // The first real frame has no tag: a headerless MP3.
        return Ok(mp3_untagged(&id3, "mp3 without tag"));
    }
    Err(Error::Invalid("no MPEG audio frame found".into()))
}

struct Mp3Frame {
    crc: bool,
    side_info: usize,
}

impl Mp3Frame {
    /// A Layer III frame header, or None.
    fn parse(h: &[u8]) -> Option<Mp3Frame> {
        if h[0] != 0xFF || h[1] & 0xE0 != 0xE0 {
            return None;
        }
        let version = (h[1] >> 3) & 3; // 3 = MPEG1, 2 = MPEG2, 0 = MPEG2.5, 1 = reserved
        let layer = (h[1] >> 1) & 3; // 1 = Layer III
        if version == 1 || layer != 1 {
            return None;
        }
        let bitrate = h[2] >> 4;
        let rate = (h[2] >> 2) & 3;
        if bitrate == 0 || bitrate == 15 || rate == 3 {
            return None;
        }
        let mono = (h[3] >> 6) & 3 == 3;
        let side_info = match (version == 3, mono) {
            (true, true) => 17,
            (true, false) => 32,
            (false, true) => 9,
            (false, false) => 17,
        };
        Some(Mp3Frame {
            crc: h[1] & 1 == 0,
            side_info,
        })
    }
}

/// One box header: (type, payload start, payload end), clamped to `end`.
fn box_at(buf: &[u8], at: usize, end: usize) -> Option<([u8; 4], usize, usize)> {
    let head = buf.get(at..at + 8)?;
    let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
    let kind = [head[4], head[5], head[6], head[7]];
    let (header, size) = match size32 {
        0 => (8usize, (end - at) as u64),
        1 => {
            let big = buf.get(at + 8..at + 16)?;
            (16usize, u64::from_be_bytes(big.try_into().ok()?))
        }
        n => (8usize, n),
    };
    if size < header as u64 {
        return None;
    }
    let stop = at.checked_add(usize::try_from(size).ok()?)?.min(end);
    Some((kind, at + header, stop))
}

fn children(buf: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    let mut at = start;
    while at + 8 <= end {
        let Some((kind, from, stop)) = box_at(buf, at, end) else {
            break;
        };
        out.push((kind, from, stop));
        if stop <= at {
            break;
        }
        at = stop;
    }
    out
}

fn find(buf: &[u8], start: usize, end: usize, kind: &[u8; 4]) -> Option<(usize, usize)> {
    children(buf, start, end)
        .into_iter()
        .find(|(k, _, _)| k == kind)
        .map(|(_, from, stop)| (from, stop))
}

fn be32(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(buf.get(at..at + 4)?.try_into().ok()?))
}

fn be64(buf: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(buf.get(at..at + 8)?.try_into().ok()?))
}

/// M4A/MP4: the priming the decoder leaves in. The edit list wins (its first
/// non-empty entry's `media_time`), then `iTunSMPB`, else nothing.
fn mp4_offset(f: &mut File, len: u64) -> Result<Offset> {
    // Find the moov box among the top-level boxes without reading mdat.
    let mut pos = 0u64;
    let mut moov: Option<Vec<u8>> = None;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 16];
        let n = read_up_to(f, &mut h)?;
        if n < 8 {
            break;
        }
        let size32 = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        let (header, size) = match size32 {
            0 => (8u64, len - pos),
            1 if n >= 16 => (16u64, u64::from_be_bytes(h[8..16].try_into().unwrap())),
            n => (8u64, n),
        };
        if size < header {
            break;
        }
        if &h[4..8] == b"moov" {
            let body = size - header;
            if body > MAX_MOOV_BYTES {
                return Err(Error::Invalid("moov box too large".into()));
            }
            f.seek(SeekFrom::Start(pos + header))?;
            let mut v = vec![0u8; body.min(len - pos - header) as usize];
            f.read_exact(&mut v)?;
            moov = Some(v);
            break;
        }
        pos += size;
    }
    let moov = moov.ok_or_else(|| Error::Invalid("mp4 has no moov box".into()))?;

    // First audio track: its media timescale and edit list.
    let mut timescale: Option<u32> = None;
    let mut elst_priming: Option<u64> = None; // media_time of the first non-empty edit
    let mut elst_length: Option<u64> = None; // its segment_duration, in movie timescale units
    let mut movie_timescale: Option<u32> = None;
    if let Some((mv, _)) = find(&moov, 0, moov.len(), b"mvhd") {
        let version = moov.get(mv).copied().unwrap_or(0);
        movie_timescale = if version == 1 {
            be32(&moov, mv + 20)
        } else {
            be32(&moov, mv + 12)
        };
    }
    let mut has_elst = false;
    for (kind, from, stop) in children(&moov, 0, moov.len()) {
        if &kind != b"trak" {
            continue;
        }
        let Some((mdia, mdia_end)) = find(&moov, from, stop, b"mdia") else {
            continue;
        };
        let is_audio = find(&moov, mdia, mdia_end, b"hdlr")
            .and_then(|(h, _)| moov.get(h + 8..h + 12))
            .is_some_and(|t| t == b"soun");
        if !is_audio {
            continue;
        }
        if let Some((m, _)) = find(&moov, mdia, mdia_end, b"mdhd") {
            let version = moov.get(m).copied().unwrap_or(0);
            timescale = if version == 1 {
                be32(&moov, m + 20)
            } else {
                be32(&moov, m + 12)
            };
        }
        if let Some((edts, edts_end)) = find(&moov, from, stop, b"edts") {
            if let Some((e, e_end)) = find(&moov, edts, edts_end, b"elst") {
                has_elst = true;
                let version = moov.get(e).copied().unwrap_or(0);
                let count = be32(&moov, e + 4).unwrap_or(0) as usize;
                let (stride, time_at) = if version == 1 { (20, 8) } else { (12, 4) };
                for i in 0..count.min(64) {
                    let at = e + 8 + i * stride;
                    if at + stride > e_end {
                        break;
                    }
                    let media_time: i64 = if version == 1 {
                        be64(&moov, at + time_at).map(|v| v as i64).unwrap_or(-1)
                    } else {
                        be32(&moov, at + time_at)
                            .map(|v| v as i32 as i64)
                            .unwrap_or(-1)
                    };
                    if media_time >= 0 {
                        elst_priming = Some(media_time as u64);
                        elst_length = if version == 1 {
                            be64(&moov, at)
                        } else {
                            be32(&moov, at).map(u64::from)
                        };
                        break;
                    }
                }
            }
        }
        break;
    }

    if has_elst {
        let samples = match (elst_priming, timescale) {
            (Some(t), Some(_)) => u32::try_from(t).unwrap_or(0),
            _ => 0,
        };
        let length_secs = match (elst_length, movie_timescale) {
            (Some(len), Some(ts)) if ts > 0 => Some(len as f64 / f64::from(ts)),
            _ => None,
        };
        return Ok(Offset {
            samples,
            sample_rate: timescale,
            length_secs,
            length_samples: None,
            end_trim: 0,
            class: "m4a, edit list",
        });
    }
    if let Some((samples, valid)) = itunsmpb(&moov) {
        let length_secs = match (valid, timescale) {
            (Some(v), Some(ts)) if ts > 0 => Some(v as f64 / f64::from(ts)),
            _ => None,
        };
        return Ok(Offset {
            samples,
            sample_rate: timescale,
            length_secs,
            length_samples: None,
            end_trim: 0,
            class: "m4a, iTunSMPB",
        });
    }
    Ok(Offset {
        samples: 0,
        sample_rate: timescale,
        length_secs: None,
        length_samples: None,
        end_trim: 0,
        class: "m4a, no priming signalled",
    })
}

/// The priming and valid-sample fields of `iTunSMPB` (the second and fourth hex values).
fn itunsmpb(moov: &[u8]) -> Option<(u32, Option<u64>)> {
    let name = b"iTunSMPB";
    let at = moov.windows(name.len()).position(|w| w == name)?;
    let rest = &moov[at..];
    let data = rest.windows(4).position(|w| w == b"data")?;
    // data box: [size][data][type u32][locale u32][text...]; size sits 4 bytes before.
    let size = be32(rest, data.checked_sub(4)?)? as usize;
    let text_from = data + 4 + 8;
    let text_to = (data - 4 + size).min(rest.len());
    let text = std::str::from_utf8(rest.get(text_from..text_to)?).ok()?;
    let mut fields = text.split_whitespace();
    let priming = u32::from_str_radix(fields.nth(1)?, 16).ok()?;
    let valid = fields.nth(1).and_then(|v| u64::from_str_radix(v, 16).ok());
    Some((priming, valid))
}

/// The spec's `audio.container` value for the file at `path`, from its bytes.
pub fn container_of(path: &Path) -> Result<&'static str> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; 12];
    let n = read_up_to(&mut f, &mut head)?;
    let head = &head[..n];
    if head.len() >= 12
        && (&head[..4] == b"RIFF" || &head[..4] == b"RF64")
        && &head[8..12] == b"WAVE"
    {
        return Ok("wav");
    }
    if head.len() >= 12 && &head[..4] == b"FORM" && matches!(&head[8..12], b"AIFF" | b"AIFC") {
        return Ok("aiff");
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Ok("mp4");
    }
    if head.len() >= 4 && &head[..4] == b"OggS" {
        return Ok("ogg");
    }
    let start = skip_id3v2(&mut f, len)?;
    f.seek(SeekFrom::Start(start))?;
    let mut magic = [0u8; 4];
    let n = read_up_to(&mut f, &mut magic)?;
    if n == 4 && &magic == b"fLaC" {
        return Ok("flac");
    }
    Ok("mp3")
}
