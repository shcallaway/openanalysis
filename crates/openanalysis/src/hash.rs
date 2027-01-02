//! `audio_sha256`: the SHA-256 of the audio payload only (spec section 3.2), so
//! rewriting ID3, Vorbis comment, RIFF `LIST` or MP4 `ilst` tags never changes it.
//!
//! Per container (detected from the file's bytes, never from its extension):
//! - MP3: from the first valid MPEG frame header after any ID3v2 tag(s) and padding (a
//!   Xing/Info/VBRI frame included), up to but not including any trailing ID3v1, APEv2 or
//!   Lyrics3 tag.
//! - FLAC: the bytes after the last metadata block.
//! - WAV: the `data` chunk payload. AIFF/AIFF-C: every `SSND` byte after its 8-byte header
//!   (offset and block size), whatever the `offset` field says.
//! - MP4/M4A: the samples of the first audio track (see [`hash_mp4`]).

use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Why a file has no `audio_sha256`.
#[derive(Debug)]
pub enum HashError {
    Io(io::Error),
    /// Not one of MP3, FLAC, WAV, AIFF, MP4/M4A. Writers omit `audio_sha256` for these.
    Unsupported(String),
    /// Recognised container, but the structure is broken or truncated.
    Malformed(String),
}

impl fmt::Display for HashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HashError::Io(e) => write!(f, "{e}"),
            HashError::Unsupported(m) => write!(f, "unsupported container: {m}"),
            HashError::Malformed(m) => write!(f, "malformed file: {m}"),
        }
    }
}

impl std::error::Error for HashError {}

impl From<io::Error> for HashError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            HashError::Malformed("unexpected end of file".into())
        } else {
            HashError::Io(e)
        }
    }
}

type Result<T> = std::result::Result<T, HashError>;

fn bad<T>(msg: &str) -> Result<T> {
    Err(HashError::Malformed(msg.into()))
}

/// SHA-256 (lowercase hex) of the audio payload of the file at `path`.
pub fn audio_sha256(path: impl AsRef<Path>) -> Result<String> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; 12];
    let n = read_up_to(&mut f, &mut head)?;
    let head = &head[..n];
    let mut h = Sha256::new();
    if head.len() >= 12
        && (&head[..4] == b"RIFF" || &head[..4] == b"RF64")
        && &head[8..12] == b"WAVE"
    {
        hash_wav(&mut f, len, &mut h)?;
    } else if head.len() >= 12 && &head[..4] == b"FORM" && matches!(&head[8..12], b"AIFF" | b"AIFC")
    {
        hash_aiff(&mut f, len, &mut h)?;
    } else if head.len() >= 8 && &head[4..8] == b"ftyp" {
        hash_mp4(&mut f, len, &mut h)?;
    } else if let Some(name) = uncovered_container(head) {
        // Without this the MP3 scan below finds a frame-header lookalike in their bytes.
        return Err(HashError::Unsupported(name.into()));
    } else {
        // ID3v2 may prefix FLAC and MP3 alike; look past it.
        let start = skip_id3v2(&mut f, len)?;
        f.seek(SeekFrom::Start(start))?;
        let mut m = [0u8; 4];
        let n = read_up_to(&mut f, &mut m)?;
        if n == 4 && &m == b"fLaC" {
            hash_flac(&mut f, start + 4, len, &mut h)?;
        } else {
            hash_mp3(&mut f, start, len, &mut h)?;
        }
    }
    Ok(hex(&h.finalize()))
}

/// The name of a known audio container that spec section 3.2 does not cover, from the
/// file's first bytes.
fn uncovered_container(head: &[u8]) -> Option<&'static str> {
    const MAGICS: [(&[u8], &str); 7] = [
        (b"OggS", "Ogg"),
        (b"DSD ", "DSF"),
        (b"FRM8", "DSDIFF"),
        (b"wvpk", "WavPack"),
        (b"MAC ", "Monkey's Audio"),
        (b"\x30\x26\xB2\x75", "ASF/WMA"),
        (b"\x1A\x45\xDF\xA3", "Matroska/WebM"),
    ];
    MAGICS
        .iter()
        .find(|(magic, _)| head.starts_with(magic))
        .map(|(_, name)| *name)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_up_to(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let r = f.read(&mut buf[n..])?;
        if r == 0 {
            break;
        }
        n += r;
    }
    Ok(n)
}

/// Feed `len` bytes starting at `start` into the hasher.
fn feed(f: &mut File, start: u64, len: u64, h: &mut Sha256) -> Result<()> {
    f.seek(SeekFrom::Start(start))?;
    let mut left = len;
    let mut buf = vec![0u8; 1 << 16];
    while left > 0 {
        let want = left.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..want])?;
        h.update(&buf[..want]);
        left -= want as u64;
    }
    Ok(())
}

fn read_at(f: &mut File, pos: u64, n: usize) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(pos))?;
    let mut v = vec![0u8; n];
    f.read_exact(&mut v)?;
    Ok(v)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

// ---------------------------------------------------------------- MP3 / FLAC

/// Offset just past any ID3v2 tag(s) at the start of the file.
fn skip_id3v2(f: &mut File, len: u64) -> Result<u64> {
    let mut pos = 0;
    while pos + 10 <= len {
        let h = read_at(f, pos, 10)?;
        if &h[..3] != b"ID3" || h[3] == 0xFF || h[6..10].iter().any(|b| b & 0x80 != 0) {
            break;
        }
        let size =
            ((h[6] as u64) << 21) | ((h[7] as u64) << 14) | ((h[8] as u64) << 7) | h[9] as u64;
        let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
        pos += 10 + size + footer;
    }
    if pos > len {
        return bad("ID3v2 tag runs past the end of the file");
    }
    Ok(pos)
}

/// Is `h` a plausible MPEG audio frame header?
fn is_frame_header(h: &[u8]) -> bool {
    h.len() >= 4
        && h[0] == 0xFF
        && h[1] & 0xE0 == 0xE0
        && (h[1] >> 3) & 3 != 1 // reserved version
        && (h[1] >> 1) & 3 != 0 // reserved layer
        && h[2] >> 4 != 0xF // bad bitrate
        && (h[2] >> 2) & 3 != 3 // reserved sample rate
}

/// End offset of the audio: strips trailing ID3v1, APEv2 and Lyrics3 tags (any order).
fn mp3_end(f: &mut File, start: u64, len: u64) -> Result<u64> {
    let mut end = len;
    loop {
        let before = end;
        if end >= start + 128 && read_at(f, end - 128, 3)? == b"TAG" {
            end -= 128;
        }
        // Lyrics3v2: "...LYRICS200" preceded by a 6-digit decimal size of the block.
        if end >= start + 15 && read_at(f, end - 9, 9)? == b"LYRICS200" {
            let size: u64 = String::from_utf8_lossy(&read_at(f, end - 15, 6)?)
                .trim()
                .parse()
                .unwrap_or(0);
            if size > 0 && end >= start + 15 + size {
                end -= 15 + size;
            }
        } else if end >= start + 9 && read_at(f, end - 9, 9)? == b"LYRICSEND" {
            // Lyrics3v1 has no length: search back for "LYRICSBEGIN".
            let tail = (end - start).min(1 << 20);
            let buf = read_at(f, end - tail, tail as usize)?;
            if let Some(i) = buf.windows(11).rposition(|w| w == b"LYRICSBEGIN") {
                end = end - tail + i as u64;
            }
        }
        // APEv2 footer (32 bytes); its size counts the items and the footer, not the header.
        if end >= start + 32 {
            let ft = read_at(f, end - 32, 32)?;
            if &ft[..8] == b"APETAGEX" {
                let size = le32(&ft[12..]) as u64;
                let has_header = le32(&ft[20..]) & (1 << 31) != 0;
                let total = size + if has_header { 32 } else { 0 };
                if total >= 32 && end >= start + total {
                    end -= total;
                }
            }
        }
        if end == before {
            return Ok(end);
        }
    }
}

fn hash_mp3(f: &mut File, start: u64, len: u64, h: &mut Sha256) -> Result<()> {
    // The first frame normally starts right after the tag; tolerate padding by scanning
    // for the first valid frame header.
    let scan = (len - start).min(1 << 20);
    let buf = read_at(f, start, scan as usize)?;
    let Some(off) = (0..buf.len().saturating_sub(3)).find(|&i| is_frame_header(&buf[i..i + 4]))
    else {
        return Err(HashError::Unsupported("no MPEG audio frame found".into()));
    };
    let audio_start = start + off as u64;
    let end = mp3_end(f, audio_start, len)?;
    if end <= audio_start {
        return bad("no audio left after the tags");
    }
    feed(f, audio_start, end - audio_start, h)
}

fn hash_flac(f: &mut File, mut pos: u64, len: u64, h: &mut Sha256) -> Result<()> {
    loop {
        let b = read_at(f, pos, 4)?;
        let last = b[0] & 0x80 != 0;
        let size = ((b[1] as u64) << 16) | ((b[2] as u64) << 8) | b[3] as u64;
        pos += 4 + size;
        if pos > len {
            return bad("FLAC metadata block runs past the end of the file");
        }
        if last {
            break;
        }
    }
    feed(f, pos, len - pos, h)
}

// ---------------------------------------------------------------- WAV / AIFF

fn hash_wav(f: &mut File, len: u64, h: &mut Sha256) -> Result<()> {
    let rf64 = read_at(f, 0, 4)? == b"RF64";
    let mut ds64_data: Option<u64> = None;
    let mut pos = 12;
    while pos + 8 <= len {
        let c = read_at(f, pos, 8)?;
        let mut size = le32(&c[4..]) as u64;
        let body = pos + 8;
        if &c[..4] == b"ds64" && rf64 {
            let d = read_at(f, body, 16)?;
            ds64_data = Some(u64::from_le_bytes(d[8..16].try_into().unwrap()));
        }
        if &c[..4] == b"data" {
            if rf64 && size == 0xFFFF_FFFF {
                size = ds64_data.unwrap_or(len - body);
            }
            // A streamed file may claim more than it has: hash what is there.
            let size = size.min(len - body);
            return feed(f, body, size, h);
        }
        pos = body + size + (size & 1);
    }
    bad("WAV has no data chunk")
}

fn hash_aiff(f: &mut File, len: u64, h: &mut Sha256) -> Result<()> {
    let mut pos = 12;
    while pos + 8 <= len {
        let c = read_at(f, pos, 8)?;
        let size = be32(&c[4..]) as u64;
        let body = pos + 8;
        if &c[..4] == b"SSND" {
            if size < 8 {
                return bad("AIFF SSND chunk shorter than its 8-byte header");
            }
            let size = size.min(len - body);
            // Skip the 8-byte header (offset + blockSize), per the spec wording.
            return feed(f, body + 8, size - 8, h);
        }
        pos = body + size + (size & 1);
    }
    bad("AIFF has no SSND chunk")
}

// ---------------------------------------------------------------- MP4 / M4A

struct BoxHdr {
    kind: [u8; 4],
    body: u64,
    end: u64,
}

fn box_at(f: &mut File, pos: u64, limit: u64) -> Result<BoxHdr> {
    let h = read_at(f, pos, 8)?;
    let mut size = be32(&h) as u64;
    let mut body = pos + 8;
    if size == 1 {
        size = be64(&read_at(f, pos + 8, 8)?);
        body += 8;
    } else if size == 0 {
        size = limit - pos;
    }
    if size < body - pos || pos + size > limit {
        return bad("MP4 box runs past its parent");
    }
    Ok(BoxHdr {
        kind: h[4..8].try_into().unwrap(),
        body,
        end: pos + size,
    })
}

fn children(f: &mut File, start: u64, end: u64) -> Result<Vec<BoxHdr>> {
    let mut v = Vec::new();
    let mut pos = start;
    while pos + 8 <= end {
        let b = box_at(f, pos, end)?;
        pos = b.end;
        v.push(b);
    }
    Ok(v)
}

fn find<'a>(v: &'a [BoxHdr], kind: &[u8; 4]) -> Option<&'a BoxHdr> {
    v.iter().find(|b| &b.kind == kind)
}

/// MP4/M4A (spec section 3.2): the samples of the first audio track (`soun`, in `trak`
/// order), in sample-table order. Other tracks and other `mdat` bytes are not hashed.
/// Fragmented MP4 (`moof`) is not covered: the spec has writers omit `audio_sha256`.
fn hash_mp4(f: &mut File, len: u64, h: &mut Sha256) -> Result<()> {
    let top = children(f, 0, len)?;
    let moov =
        find(&top, b"moov").ok_or_else(|| HashError::Malformed("MP4 has no moov box".into()))?;
    if top.iter().any(|b| &b.kind == b"moof") {
        return Err(HashError::Unsupported("fragmented MP4".into()));
    }
    for trak in children(f, moov.body, moov.end)?
        .iter()
        .filter(|b| &b.kind == b"trak")
    {
        let t = children(f, trak.body, trak.end)?;
        let Some(mdia) = find(&t, b"mdia") else {
            continue;
        };
        let m = children(f, mdia.body, mdia.end)?;
        let Some(hdlr) = find(&m, b"hdlr") else {
            continue;
        };
        // version/flags(4) + pre_defined(4) + handler_type(4)
        if read_at(f, hdlr.body + 8, 4)? != b"soun" {
            continue;
        }
        let minf = find(&m, b"minf")
            .ok_or_else(|| HashError::Malformed("audio track has no minf".into()))?;
        let mi = children(f, minf.body, minf.end)?;
        let stbl = find(&mi, b"stbl")
            .ok_or_else(|| HashError::Malformed("audio track has no stbl".into()))?;
        let boxes = children(f, stbl.body, stbl.end)?;
        return hash_samples(f, &boxes, h);
    }
    Err(HashError::Unsupported("MP4 has no audio track".into()))
}

fn hash_samples(f: &mut File, stbl: &[BoxHdr], h: &mut Sha256) -> Result<()> {
    let need = |k: &[u8; 4]| {
        find(stbl, k).ok_or_else(|| {
            HashError::Malformed(format!("stbl has no {}", String::from_utf8_lossy(k)))
        })
    };
    // stsz: version/flags(4), sample_size(4), count(4), then count x u32 if sample_size == 0.
    let stsz = need(b"stsz")?;
    let z = read_at(f, stsz.body, 12)?;
    let (fixed, count) = (be32(&z[4..]) as u64, be32(&z[8..]) as u64);
    let sizes = if fixed == 0 {
        read_at(f, stsz.body + 12, (count * 4) as usize)?
    } else {
        Vec::new()
    };
    let size_of = |i: u64| {
        if fixed != 0 {
            fixed
        } else {
            be32(&sizes[(i * 4) as usize..]) as u64
        }
    };
    // stsc: version/flags(4), n(4), then n x (first_chunk, samples_per_chunk, desc_index).
    let stsc = need(b"stsc")?;
    let n = be32(&read_at(f, stsc.body + 4, 4)?) as usize;
    let sc = read_at(f, stsc.body + 8, n * 12)?;
    let runs: Vec<(u64, u64)> = (0..n)
        .map(|i| (be32(&sc[i * 12..]) as u64, be32(&sc[i * 12 + 4..]) as u64))
        .collect();
    // Chunk offsets: stco (u32) or co64 (u64).
    let (offs, wide) = match find(stbl, b"stco") {
        Some(b) => (b, false),
        None => (need(b"co64")?, true),
    };
    let nchunks = be32(&read_at(f, offs.body + 4, 4)?) as usize;
    let w = if wide { 8 } else { 4 };
    let raw = read_at(f, offs.body + 8, nchunks * w)?;
    let mut sample = 0u64;
    for c in 0..nchunks {
        let off = if wide {
            be64(&raw[c * 8..])
        } else {
            be32(&raw[c * 4..]) as u64
        };
        let chunk_no = c as u64 + 1;
        let per = runs
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk_no)
            .map(|r| r.1)
            .unwrap_or(0);
        let mut bytes = 0;
        for i in 0..per {
            if sample + i >= count {
                return bad("stsc describes more samples than stsz");
            }
            bytes += size_of(sample + i);
        }
        sample += per;
        feed(f, off, bytes, h)?;
    }
    if sample != count {
        return bad("stsc and stsz disagree on the sample count");
    }
    Ok(())
}
