//! Reads the audio file once: container, hashes and the header case the timeline needs.

use openanalysis::hash::{audio_sha256, HashError};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// What the file's header says about codec priming. Each adapter maps this to its own
/// offset against `gapless-v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderCase {
    /// WAV, FLAC, AIFF, Ogg and anything else with no trimming defined.
    NoTrimming,
    /// MP3 whose Xing/Info frame carries a trusted LAME extension.
    Mp3TrustedLame,
    /// MP3 with no Xing/Info frame, or one without a trusted extension.
    Mp3Untrusted,
    /// MP4 with an edit list: the first non-empty entry's `media_time`.
    Mp4EditList(u32),
    /// MP4 with no edit list and an `iTunSMPB` atom: its priming field.
    Mp4ITunSmpb(u32),
    /// MP4 with neither.
    Mp4Plain,
}

#[derive(Debug, Clone)]
pub struct FileInfo {
    /// The path the file was found at (may differ from the one asked for).
    pub path: PathBuf,
    /// `mp3`, `flac`, `wav`, `aiff`, `mp4`, `ogg` or `other`.
    pub container: &'static str,
    pub audio_sha256: Option<String>,
    pub file_sha256: Option<String>,
    pub size_bytes: u64,
    pub case: HeaderCase,
    /// MP3 only: the first frame is a Xing, Info or VBRI header, not audio.
    pub mp3_header_frame: bool,
    /// MP3 only: the sample rate in the first frame header.
    pub sample_rate: Option<u32>,
}

/// Per-run state: where to look for audio and what has been read already, so the
/// read-back that measures the loss report does not hash the library twice.
#[derive(Default)]
pub struct Ctx {
    /// When set, a file that is not at its recorded path is looked up by file name here.
    pub rebase_dir: Option<PathBuf>,
    /// The folder of the document being written: a stored waveform's `path` is relative to it.
    pub doc_dir: Option<PathBuf>,
    /// Where a reader puts the stored waveform files it makes (and the folder their `path`
    /// is relative to). `None`: the reader makes none.
    pub waveform_dir: Option<PathBuf>,
    /// Waveform sections the caller computed, by track `id`. They win over the stored waveform.
    pub waveform_override: HashMap<String, crate::rbusb::stick::Waveforms>,
    cache: HashMap<PathBuf, Result<FileInfo, String>>,
}

impl Ctx {
    pub fn new(rebase_dir: Option<PathBuf>) -> Self {
        Ctx {
            rebase_dir,
            doc_dir: None,
            waveform_dir: None,
            waveform_override: HashMap::new(),
            cache: HashMap::new(),
        }
    }

    /// Records what is known about a file this run wrote, so reading it back does not hash it again.
    pub fn prime(&mut self, path: &Path, info: FileInfo) {
        self.cache.insert(path.to_path_buf(), Ok(info));
    }

    pub fn info(&mut self, path: &Path) -> Result<FileInfo, String> {
        if let Some(hit) = self.cache.get(path) {
            return hit.clone();
        }
        let r = self.probe_resolved(path);
        self.cache.insert(path.to_path_buf(), r.clone());
        r
    }

    fn probe_resolved(&self, path: &Path) -> Result<FileInfo, String> {
        let found = resolve(path, self.rebase_dir.as_deref())
            .ok_or_else(|| format!("audio file not found: {}", path.display()))?;
        probe(&found)
    }
}

/// The path as given, then Unicode-normalised spellings of it, then (with a rebase
/// directory) the same file name in that directory.
fn resolve(path: &Path, rebase: Option<&Path>) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if let Some(s) = path.to_str() {
        for alt in [s.nfc().collect::<String>(), s.nfd().collect::<String>()] {
            let p = PathBuf::from(alt);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let name = path.file_name()?;
    let p = rebase?.join(name);
    p.is_file().then_some(p)
}

fn probe(path: &Path) -> Result<FileInfo, String> {
    let e = |err: io::Error| format!("{}: {err}", path.display());
    let mut f = File::open(path).map_err(e)?;
    let size_bytes = f.metadata().map_err(e)?.len();
    let mut head = [0u8; 12];
    let n = read_up_to(&mut f, &mut head).map_err(e)?;
    let head = &head[..n];
    let container = sniff(head);
    let (mp3_header_frame, sample_rate) = if container == "mp3" {
        mp3_frame_facts(&mut f).map_err(e)?
    } else {
        (false, None)
    };
    let case = match container {
        "mp3" => mp3_case(&mut f).map_err(e)?,
        "mp4" => mp4_case(&mut f, size_bytes).map_err(e)?,
        _ => HeaderCase::NoTrimming,
    };
    let (mut audio, mut file) = (None, None);
    if container == "other" || container == "ogg" {
        file = Some(file_sha256(&mut f).map_err(e)?);
    } else {
        match audio_sha256(path) {
            Ok(h) => audio = Some(h),
            Err(HashError::Unsupported(_)) => file = Some(file_sha256(&mut f).map_err(e)?),
            Err(err) => return Err(format!("{}: {err}", path.display())),
        }
    }
    Ok(FileInfo {
        path: path.to_path_buf(),
        container,
        audio_sha256: audio,
        file_sha256: file,
        size_bytes,
        case,
        mp3_header_frame,
        sample_rate,
    })
}

fn sniff(h: &[u8]) -> &'static str {
    if h.len() >= 12 && (&h[..4] == b"RIFF" || &h[..4] == b"RF64") && &h[8..12] == b"WAVE" {
        "wav"
    } else if h.len() >= 12 && &h[..4] == b"FORM" && matches!(&h[8..12], b"AIFF" | b"AIFC") {
        "aiff"
    } else if h.starts_with(b"fLaC") {
        "flac"
    } else if h.len() >= 8 && &h[4..8] == b"ftyp" {
        "mp4"
    } else if h.starts_with(b"OggS") {
        "ogg"
    } else if h.starts_with(b"ID3") || (h.len() >= 2 && h[0] == 0xFF && h[1] & 0xE0 == 0xE0) {
        "mp3"
    } else {
        "other"
    }
}

fn read_up_to(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = f.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

fn file_sha256(f: &mut File) -> io::Result<String> {
    f.seek(SeekFrom::Start(0))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn crc16_arc(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= b as u16;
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

/// The bytes from the first MPEG audio frame header on (after any ID3v2 tags).
fn first_frame(f: &mut File) -> io::Result<Option<Vec<u8>>> {
    let mut pos = 0u64;
    loop {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 10];
        if read_up_to(f, &mut h)? < 10 || &h[..3] != b"ID3" {
            break;
        }
        let size =
            ((h[6] as u64) << 21) | ((h[7] as u64) << 14) | ((h[8] as u64) << 7) | h[9] as u64;
        pos += 10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 };
    }
    f.seek(SeekFrom::Start(pos))?;
    let mut buf = vec![0u8; 8192];
    let n = read_up_to(f, &mut buf)?;
    buf.truncate(n);
    let s = (0..buf.len().saturating_sub(4)).find(|&i| is_frame_header(&buf[i..i + 4]));
    Ok(s.map(|s| buf[s..].to_vec()))
}

/// MP3: does the first frame hold a Xing/Info/VBRI header (which some players treat as
/// silence), and what is the sample rate in the frame header?
fn mp3_frame_facts(f: &mut File) -> io::Result<(bool, Option<u32>)> {
    let Some(frame) = first_frame(f)? else {
        return Ok((false, None));
    };
    let version = (frame[1] >> 3) & 3;
    let base = [44100u32, 48000, 32000]
        .get(((frame[2] >> 2) & 3) as usize)
        .copied();
    let rate = base.map(|r| match version {
        3 => r,
        2 => r / 2,
        _ => r / 4,
    });
    let mono = (frame[3] >> 6) & 3 == 3;
    let crc = if frame[1] & 1 == 0 { 2 } else { 0 };
    let side = match (version == 3, mono) {
        (true, true) => 17,
        (true, false) => 32,
        (false, true) => 9,
        (false, false) => 17,
    };
    let x = 4 + crc + side;
    let xing = frame.len() >= x + 4 && matches!(&frame[x..x + 4], b"Xing" | b"Info");
    let vbri = frame.len() >= 4 + crc + 32 + 4 && &frame[4 + crc + 32..4 + crc + 36] == b"VBRI";
    Ok((xing || vbri, rate))
}

/// MP3: is there a Xing/Info frame with a LAME extension the spec trusts (section 4)?
fn mp3_case(f: &mut File) -> io::Result<HeaderCase> {
    let Some(frame) = first_frame(f)? else {
        return Ok(HeaderCase::Mp3Untrusted);
    };
    let frame = &frame[..];
    let mpeg1 = (frame[1] >> 3) & 3 == 3;
    let mono = (frame[3] >> 6) & 3 == 3;
    let crc = if frame[1] & 1 == 0 { 2 } else { 0 };
    let side = match (mpeg1, mono) {
        (true, true) => 17,
        (true, false) => 32,
        (false, true) => 9,
        (false, false) => 17,
    };
    let x = 4 + crc + side;
    if frame.len() < x + 8 || !matches!(&frame[x..x + 4], b"Xing" | b"Info") {
        return Ok(HeaderCase::Mp3Untrusted);
    }
    let flags = be32(&frame[x + 4..]);
    let mut p = x + 8;
    for (bit, len) in [(1, 4), (2, 4), (4, 100), (8, 4)] {
        if flags & bit != 0 {
            p += len;
        }
    }
    if frame.len() < p + 36 {
        return Ok(HeaderCase::Mp3Untrusted);
    }
    let enc = &frame[p..p + 9];
    let named = enc.starts_with(b"LAME") || enc.starts_with(b"Lavf") || enc.starts_with(b"Lavc");
    let crc_ok = crc16_arc(&frame[..p + 34]) == u16::from_be_bytes([frame[p + 34], frame[p + 35]]);
    Ok(if named || crc_ok {
        HeaderCase::Mp3TrustedLame
    } else {
        HeaderCase::Mp3Untrusted
    })
}

fn is_frame_header(h: &[u8]) -> bool {
    h[0] == 0xFF
        && h[1] & 0xE0 == 0xE0
        && (h[1] >> 3) & 3 != 1
        && (h[1] >> 1) & 3 != 0
        && h[2] >> 4 != 0xF
        && (h[2] >> 2) & 3 != 3
}

/// Child boxes of `buf` as (type, payload).
fn boxes(buf: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p + 8 <= buf.len() {
        let mut size = be32(&buf[p..]) as usize;
        let kind = [buf[p + 4], buf[p + 5], buf[p + 6], buf[p + 7]];
        let mut head = 8;
        if size == 1 && p + 16 <= buf.len() {
            size = u64::from_be_bytes(buf[p + 8..p + 16].try_into().unwrap()) as usize;
            head = 16;
        } else if size == 0 {
            size = buf.len() - p;
        }
        if size < head || p + size > buf.len() {
            break;
        }
        out.push((kind, &buf[p + head..p + size]));
        p += size;
    }
    out
}

fn child<'a>(buf: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(buf)
        .into_iter()
        .find(|(k, _)| k == kind)
        .map(|(_, b)| b)
}

/// MP4: edit list on the first audio track, else `iTunSMPB`, else nothing.
fn mp4_case(f: &mut File, len: u64) -> io::Result<HeaderCase> {
    let mut pos = 0u64;
    let mut moov = None;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 16];
        let n = read_up_to(f, &mut h)?;
        if n < 8 {
            break;
        }
        let (mut size, mut head) = (be32(&h) as u64, 8u64);
        if size == 1 && n == 16 {
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
            head = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < head {
            break;
        }
        if &h[4..8] == b"moov" {
            f.seek(SeekFrom::Start(pos + head))?;
            let mut b = vec![0u8; (size - head) as usize];
            f.read_exact(&mut b)?;
            moov = Some(b);
            break;
        }
        pos += size;
    }
    let Some(moov) = moov else {
        return Ok(HeaderCase::Mp4Plain);
    };
    let audio_trak = boxes(&moov)
        .into_iter()
        .filter(|(k, _)| k == b"trak")
        .find(|(_, t)| {
            child(t, b"mdia")
                .and_then(|m| child(m, b"hdlr"))
                .is_some_and(|h| h.len() >= 12 && &h[8..12] == b"soun")
        });
    if let Some((_, trak)) = audio_trak {
        if let Some(elst) = child(trak, b"edts").and_then(|e| child(e, b"elst")) {
            if let Some(media_time) = first_nonempty_edit(elst) {
                return Ok(HeaderCase::Mp4EditList(media_time));
            }
        }
    }
    Ok(match itunsmpb_priming(&moov) {
        Some(p) => HeaderCase::Mp4ITunSmpb(p),
        None => HeaderCase::Mp4Plain,
    })
}

fn first_nonempty_edit(elst: &[u8]) -> Option<u32> {
    let version = *elst.first()?;
    let count = be32(elst.get(4..8)?) as usize;
    let mut p = 8;
    for _ in 0..count {
        let (media_time, next) = if version == 1 {
            let b = elst.get(p + 8..p + 16)?;
            (i64::from_be_bytes(b.try_into().ok()?), p + 20)
        } else {
            let b = elst.get(p + 4..p + 8)?;
            (i32::from_be_bytes(b.try_into().ok()?) as i64, p + 12)
        };
        if media_time >= 0 {
            return u32::try_from(media_time).ok();
        }
        p = next;
    }
    None
}

fn itunsmpb_priming(moov: &[u8]) -> Option<u32> {
    let key = b"iTunSMPB";
    let at = moov.windows(key.len()).position(|w| w == key)?;
    let tail = &moov[at + key.len()..(at + key.len() + 256).min(moov.len())];
    let text: String = tail
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                ' '
            }
        })
        .collect();
    let fields: Vec<&str> = text
        .split_whitespace()
        .filter(|t| t.len() == 8 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .collect();
    u32::from_str_radix(fields.get(1)?, 16).ok()
}
