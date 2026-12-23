//! Byte-level splicing of Serato's items into an audio file's own tag area.
//!
//! Nothing here parses a tag into fields and writes it back. Each container is cut into
//! raw pieces (ID3 frames, FLAC metadata blocks and comment entries, MP4 atoms); the pieces
//! that are not Serato's are copied byte for byte, so a tag that other software cannot parse
//! (a bad APE tag, a TDRC with a stray NUL, a truncated POPM) is carried along untouched, and
//! the ID3 version stays what it was. A write returns the new file as a list of [`Piece`]s:
//! fresh bytes and ranges of the source, so the audio is streamed across and never held.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

pub type Res<T> = Result<T, String>;

/// The new file: fresh bytes, and ranges of the source copied as they are.
pub enum Piece {
    Bytes(Vec<u8>),
    Range(u64, u64),
}

/// A name plus a digest of raw bytes, for comparing everything that is not Serato's.
#[derive(Debug, Clone, PartialEq)]
pub struct Print {
    pub name: String,
    pub hash: String,
}

fn print(name: impl Into<String>, bytes: &[u8]) -> Print {
    Print {
        name: name.into(),
        hash: hex8(&Sha256::digest(bytes)),
    }
}

fn hex8(d: &[u8]) -> String {
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// A digest of `start..end` of the file (streamed).
fn print_range(f: &mut File, name: &str, start: u64, end: u64) -> Res<Print> {
    print_ranges(f, name, &[(start, end)])
}

/// One digest of several ranges of the file, in order.
fn print_ranges(f: &mut File, name: &str, ranges: &[(u64, u64)]) -> Res<Print> {
    let mut h = Sha256::new();
    let mut total = 0;
    let mut buf = vec![0u8; 1 << 20];
    for &(start, end) in ranges {
        f.seek(SeekFrom::Start(start)).map_err(io)?;
        let mut left = end.saturating_sub(start);
        total += left;
        while left > 0 {
            let n = (left as usize).min(buf.len());
            f.read_exact(&mut buf[..n]).map_err(io)?;
            h.update(&buf[..n]);
            left -= n as u64;
        }
    }
    Ok(Print {
        name: format!("{name} ({total} bytes)"),
        hash: hex8(&h.finalize()),
    })
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

fn len_of(f: &File) -> Res<u64> {
    Ok(f.metadata().map_err(io)?.len())
}

fn read_at(f: &mut File, pos: u64, n: u64) -> Res<Vec<u8>> {
    f.seek(SeekFrom::Start(pos)).map_err(io)?;
    let mut v = vec![0u8; n as usize];
    f.read_exact(&mut v).map_err(io)?;
    Ok(v)
}

/// Writes the pieces to `out`, reading ranges from `src`.
pub fn assemble(src: &mut File, pieces: &[Piece], out: &mut File) -> Res<()> {
    let mut buf = vec![0u8; 1 << 20];
    for p in pieces {
        match p {
            Piece::Bytes(b) => out.write_all(b).map_err(io)?,
            Piece::Range(s, e) => {
                src.seek(SeekFrom::Start(*s)).map_err(io)?;
                let mut left = e - s;
                while left > 0 {
                    let n = (left as usize).min(buf.len());
                    src.read_exact(&mut buf[..n]).map_err(io)?;
                    out.write_all(&buf[..n]).map_err(io)?;
                    left -= n as u64;
                }
            }
        }
    }
    Ok(())
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// The ID3 items the adapter writes, as raw payloads. `None` removes the item.
pub struct Wanted<'a> {
    pub markers2: &'a Option<Vec<u8>>,
    pub markers_: &'a Option<Vec<u8>>,
    pub beatgrid: &'a Option<Vec<u8>>,
}

// ---- ID3v2 -------------------------------------------------------------------------------

/// One frame exactly as it sits in the tag: header (id, size, flags) and body.
#[derive(Debug, Clone)]
struct Frame {
    id: Vec<u8>,
    flags: [u8; 2],
    /// The bytes of the whole frame, header included.
    raw: Vec<u8>,
}

#[derive(Debug)]
pub struct Id3 {
    version: u8,
    revision: u8,
    flags: u8,
    /// The extended header, kept as it was.
    ext: Vec<u8>,
    frames: Vec<Frame>,
    /// Bytes the frame walk could not follow (a frame with a size that runs past the tag).
    tail: Vec<u8>,
    padding: usize,
    /// Length of the whole tag in the file: header, body and footer.
    pub total: u64,
    /// Serato frames found by scanning `tail`, when the walk stopped early.
    scanned: Vec<(String, Vec<u8>)>,
}

fn synchsafe(b: &[u8]) -> Option<u32> {
    if b[..4].iter().any(|&x| x & 0x80 != 0) {
        return None;
    }
    Some(((b[0] as u32) << 21) | ((b[1] as u32) << 14) | ((b[2] as u32) << 7) | b[3] as u32)
}

fn synchsafe_bytes(n: u32) -> [u8; 4] {
    [
        (n >> 21) as u8 & 0x7f,
        (n >> 14) as u8 & 0x7f,
        (n >> 7) as u8 & 0x7f,
        n as u8 & 0x7f,
    ]
}

fn unsync(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() + 16);
    for (i, &c) in b.iter().enumerate() {
        out.push(c);
        if c == 0xFF && (i + 1 == b.len() || b[i + 1] & 0xE0 == 0xE0 || b[i + 1] == 0) {
            out.push(0);
        }
    }
    out
}

fn deunsync(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        out.push(b[i]);
        if b[i] == 0xFF && b.get(i + 1) == Some(&0) {
            i += 1;
        }
        i += 1;
    }
    out
}

fn valid_id(id: &[u8]) -> bool {
    !id.is_empty()
        && id
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Length of a frame header: 6 bytes in ID3v2.2 (3-byte id, 3-byte size), else 10.
fn frame_header(version: u8) -> usize {
    if version == 2 {
        6
    } else {
        10
    }
}

/// Where a frame ends: tries the size the version says first, then the other reading, and
/// takes the one after which a frame, padding or the end of the tag follows.
fn frame_size(body: &[u8], pos: usize, version: u8) -> Option<usize> {
    let hl = frame_header(version);
    let idl = if version == 2 { 3 } else { 4 };
    let order: [Option<usize>; 2] = if version == 2 {
        let s = &body[pos + 3..pos + 6];
        [
            Some(((s[0] as usize) << 16) | ((s[1] as usize) << 8) | s[2] as usize),
            None,
        ]
    } else {
        let raw = &body[pos + 4..pos + 8];
        let plain = be32(raw) as usize;
        let safe = synchsafe(raw).map(|s| s as usize);
        if version == 4 {
            [safe, Some(plain)]
        } else {
            [Some(plain), safe]
        }
    };
    let fits = |size: usize| -> bool {
        let end = pos + hl + size;
        if end > body.len() {
            return false;
        }
        let rest = &body[end..];
        rest.len() < hl || rest[0] == 0 || valid_id(&rest[..idl])
    };
    order.into_iter().flatten().find(|&s| fits(s))
}

/// (description, data) of a Latin-1 or UTF-8 `GEOB` body.
fn geob_desc(b: &[u8]) -> Option<(String, Vec<u8>)> {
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

impl Id3 {
    /// Cuts a whole tag (header first) into raw frames. Errors only when the header itself
    /// cannot be read; a frame the walk cannot follow ends it, and the rest is kept as is.
    pub fn parse(buf: &[u8]) -> Res<Id3> {
        if buf.len() < 10 || &buf[..3] != b"ID3" {
            return Err("not an ID3v2 tag".into());
        }
        let (version, revision, flags) = (buf[3], buf[4], buf[5]);
        if !matches!(version, 2..=4) {
            return Err(format!(
                "ID3v2.{version} tags are not supported (only 2.2, 2.3 and 2.4)"
            ));
        }
        if version == 2 && buf[5] & 0x40 != 0 {
            return Err("a compressed ID3v2.2 tag is not supported".into());
        }
        let size = synchsafe(&buf[6..10]).ok_or("the ID3 tag size is not sync-safe")? as usize;
        let footer = version == 4 && flags & 0x10 != 0;
        if buf.len() < 10 + size {
            return Err("the ID3 tag runs past the end of the file".into());
        }
        let total = (10 + size + if footer { 10 } else { 0 }) as u64;
        let mut body = buf[10..10 + size].to_vec();
        if version < 4 && flags & 0x80 != 0 {
            body = deunsync(&body);
        }
        let mut pos = 0;
        let mut ext = Vec::new();
        if version >= 3 && flags & 0x40 != 0 && body.len() >= 4 {
            let n = if version == 4 {
                synchsafe(&body[..4]).unwrap_or(0) as usize
            } else {
                be32(&body[..4]) as usize + 4
            };
            if n >= 4 && n <= body.len() {
                ext = body[..n].to_vec();
                pos = n;
            }
        }
        let mut frames = Vec::new();
        let (mut tail, mut padding) = (Vec::new(), 0);
        let hl = frame_header(version);
        let idl = if version == 2 { 3 } else { 4 };
        while pos < body.len() {
            if body[pos] == 0 || pos + hl > body.len() || !valid_id(&body[pos..pos + idl]) {
                let rest = &body[pos..];
                if rest.iter().all(|&c| c == 0) {
                    padding = rest.len();
                } else {
                    tail = rest.to_vec();
                }
                break;
            }
            let Some(sz) = frame_size(&body, pos, version) else {
                tail = body[pos..].to_vec();
                break;
            };
            let end = pos + hl + sz;
            frames.push(Frame {
                id: body[pos..pos + idl].to_vec(),
                flags: if version == 2 {
                    [0, 0]
                } else {
                    [body[pos + 8], body[pos + 9]]
                },
                raw: body[pos..end].to_vec(),
            });
            pos = end;
        }
        let mut tag = Id3 {
            version,
            revision,
            flags,
            ext,
            frames,
            tail,
            padding,
            total,
            scanned: Vec::new(),
        };
        tag.scanned = tag.scan_tail();
        Ok(tag)
    }

    /// Serato frames inside bytes the walk could not follow: a `GEOB` with a plausible size
    /// whose description starts with "Serato ".
    fn scan_tail(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let t = &self.tail;
        let mut i = 0;
        while i + 10 <= t.len() {
            if &t[i..i + 4] == b"GEOB" {
                let raw = &t[i + 4..i + 8];
                let sizes = [Some(be32(raw) as usize), synchsafe(raw).map(|s| s as usize)];
                for sz in sizes.into_iter().flatten() {
                    if i + 10 + sz <= t.len() {
                        if let Some((n, d)) = geob_desc(&t[i + 10..i + 10 + sz]) {
                            if n.starts_with("Serato ") {
                                out.push((n, d));
                                break;
                            }
                        }
                    }
                }
            }
            i += 1;
        }
        out
    }

    /// (description, data) of a frame if it is a readable `GEOB`.
    fn geob(&self, f: &Frame) -> Option<(String, Vec<u8>)> {
        if f.id
            != if self.version == 2 {
                &b"GEO"[..]
            } else {
                &b"GEOB"[..]
            }
        {
            return None;
        }
        let mut body = &f.raw[frame_header(self.version)..];
        let b = f.flags[1];
        let (grouping, compressed, encrypted, unsynced, dli) = if self.version == 2 {
            (false, false, false, false, false)
        } else if self.version == 4 {
            (
                b & 0x40 != 0,
                b & 0x08 != 0,
                b & 0x04 != 0,
                b & 0x02 != 0,
                b & 0x01 != 0,
            )
        } else {
            (b & 0x20 != 0, b & 0x80 != 0, b & 0x40 != 0, false, false)
        };
        if compressed || encrypted {
            return None;
        }
        if grouping {
            body = body.get(1..)?;
        }
        if dli {
            body = body.get(4..)?;
        }
        let owned;
        if unsynced || (self.version == 4 && self.flags & 0x80 != 0) {
            owned = deunsync(body);
            body = &owned;
        }
        geob_desc(body)
    }

    /// The Serato items this tag holds, as (description, data).
    pub fn serato_items(&self) -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<_> = self.frames.iter().filter_map(|f| self.geob(f)).collect();
        out.extend(self.scanned.iter().cloned());
        out.retain(|(n, _)| n.starts_with("Serato "));
        out
    }

    fn is_managed(&self, f: &Frame) -> bool {
        self.geob(f).is_some_and(|(n, _)| {
            matches!(
                n.as_str(),
                "Serato Markers2" | "Serato Markers_" | "Serato BeatGrid"
            )
        })
    }

    fn new_frame(&self, name: &str, data: &[u8]) -> Vec<u8> {
        let mut body = vec![0u8];
        body.extend_from_slice(super::files::MIME.as_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        body.extend_from_slice(data);
        let mut flags = [0u8, 0u8];
        if self.version == 4 && self.flags & 0x80 != 0 {
            body = unsync(&body);
            flags[1] |= 0x02;
        }
        let mut f = if self.version == 2 {
            b"GEO".to_vec()
        } else {
            b"GEOB".to_vec()
        };
        match self.version {
            2 => f.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]),
            4 => f.extend_from_slice(&synchsafe_bytes(body.len() as u32)),
            _ => f.extend_from_slice(&(body.len() as u32).to_be_bytes()),
        }
        if self.version != 2 {
            f.extend_from_slice(&flags);
        }
        f.extend_from_slice(&body);
        f
    }

    /// The tag with Serato's managed frames replaced, every other frame as it was.
    pub fn with_items(&self, w: &Wanted) -> Res<Vec<u8>> {
        let mut body = self.ext.clone();
        for f in self.frames.iter().filter(|f| !self.is_managed(f)) {
            body.extend_from_slice(&f.raw);
        }
        for (name, data) in [
            ("Serato Markers2", w.markers2),
            ("Serato Markers_", w.markers_),
            ("Serato BeatGrid", w.beatgrid),
        ] {
            if let Some(d) = data {
                body.extend_from_slice(&self.new_frame(name, d));
            }
        }
        body.extend_from_slice(&self.tail);
        body.extend(std::iter::repeat_n(0u8, self.padding));
        if self.version < 4 && self.flags & 0x80 != 0 {
            body = unsync(&body);
        }
        if body.len() >= 1 << 28 {
            return Err("the ID3 tag would be larger than 256 MB".into());
        }
        let mut out = b"ID3".to_vec();
        out.extend_from_slice(&[self.version, self.revision, self.flags]);
        out.extend_from_slice(&synchsafe_bytes(body.len() as u32));
        out.extend_from_slice(&body);
        if self.version == 4 && self.flags & 0x10 != 0 {
            let mut foot = b"3DI".to_vec();
            foot.extend_from_slice(&out[3..10]);
            out.extend_from_slice(&foot);
        }
        Ok(out)
    }

    /// A tag with only Serato's frames (a file that had none), as ID3v2.3.
    pub fn fresh(w: &Wanted) -> Res<Vec<u8>> {
        Id3 {
            version: 3,
            revision: 0,
            flags: 0,
            ext: Vec::new(),
            frames: Vec::new(),
            tail: Vec::new(),
            padding: 0,
            total: 0,
            scanned: Vec::new(),
        }
        .with_items(w)
    }

    /// Everything in the tag that is not one of Serato's managed frames.
    pub fn others(&self) -> Vec<Print> {
        let mut v = Vec::new();
        if !self.ext.is_empty() {
            v.push(print("id3 extended header", &self.ext));
        }
        for (i, f) in self
            .frames
            .iter()
            .filter(|f| !self.is_managed(f))
            .enumerate()
        {
            v.push(print(
                format!("{} #{i}", String::from_utf8_lossy(&f.id)),
                &f.raw,
            ));
        }
        if !self.tail.is_empty() {
            v.push(print("unreadable rest of the tag", &self.tail));
        }
        // The version only matters when the tag holds something besides Serato's frames.
        if !v.is_empty() {
            v.insert(
                0,
                print("id3 header", &[self.version, self.revision, self.flags]),
            );
        }
        v
    }
}

/// Reads the ID3v2 tag at `pos` (if there is one) from a file with `avail` bytes from there.
fn read_id3_at(f: &mut File, pos: u64, avail: u64) -> Res<Option<Id3>> {
    if avail < 10 {
        return Ok(None);
    }
    let head = read_at(f, pos, 10)?;
    if &head[..3] != b"ID3" {
        return Ok(None);
    }
    let size = synchsafe(&head[6..10]).ok_or("the ID3 tag size is not sync-safe")? as u64;
    let footer = if head[3] == 4 && head[5] & 0x10 != 0 {
        10
    } else {
        0
    };
    let n = (10 + size + footer).min(avail);
    let buf = read_at(f, pos, n)?;
    Ok(Some(Id3::parse(&buf)?))
}

fn nothing_wanted(w: &Wanted) -> bool {
    w.markers2.is_none() && w.markers_.is_none() && w.beatgrid.is_none()
}

// ---- MP3 ---------------------------------------------------------------------------------

pub fn mp3_items(f: &mut File) -> Res<Vec<(String, Vec<u8>)>> {
    let len = len_of(f)?;
    Ok(read_id3_at(f, 0, len)?
        .map(|t| t.serato_items())
        .unwrap_or_default())
}

pub fn mp3_splice(f: &mut File, w: &Wanted) -> Res<Vec<Piece>> {
    let len = len_of(f)?;
    match read_id3_at(f, 0, len)? {
        Some(tag) => Ok(vec![
            Piece::Bytes(tag.with_items(w)?),
            Piece::Range(tag.total, len),
        ]),
        None if nothing_wanted(w) => Ok(vec![Piece::Range(0, len)]),
        None => Ok(vec![Piece::Bytes(Id3::fresh(w)?), Piece::Range(0, len)]),
    }
}

pub fn mp3_others(f: &mut File) -> Res<Vec<Print>> {
    let len = len_of(f)?;
    let (mut v, start) = match read_id3_at(f, 0, len)? {
        Some(t) => (t.others(), t.total),
        None => (Vec::new(), 0),
    };
    v.push(print_range(f, "audio and trailers", start, len)?);
    Ok(v)
}

// ---- RIFF (WAV) and IFF (AIFF) -----------------------------------------------------------

struct Chunk {
    start: u64,
    id: [u8; 4],
    size: u64,
    /// End including the pad byte (if the file has it).
    end: u64,
}

struct Riff {
    /// End of the form as its size field says, clamped to the file.
    form_end: u64,
    chunks: Vec<Chunk>,
}

fn riff_open(f: &mut File, le: bool) -> Res<Riff> {
    let len = len_of(f)?;
    if len < 12 {
        return Err("file too short".into());
    }
    let head = read_at(f, 0, 12)?;
    if &head[..4] != if le { b"RIFF" } else { b"FORM" } {
        return Err("not a RIFF/IFF file".into());
    }
    let size = if le {
        le32(&head[4..8])
    } else {
        be32(&head[4..8])
    } as u64;
    let form_end = (8 + size).min(len);
    let mut chunks = Vec::new();
    let mut pos = 12;
    while pos + 8 <= form_end {
        let h = read_at(f, pos, 8)?;
        let sz = if le { le32(&h[4..8]) } else { be32(&h[4..8]) } as u64;
        let data_end = pos + 8 + sz;
        if data_end > form_end {
            // A truncated last chunk: nothing after it can be told apart.
            break;
        }
        let end = (data_end + (sz & 1)).min(len);
        chunks.push(Chunk {
            start: pos,
            id: [h[0], h[1], h[2], h[3]],
            size: sz,
            end,
        });
        pos = end;
    }
    Ok(Riff { form_end, chunks })
}

fn riff_id3(r: &Riff) -> Option<&Chunk> {
    r.chunks.iter().find(|c| c.id.eq_ignore_ascii_case(b"ID3 "))
}

/// The tag in the ID3 chunk and whatever follows it inside the chunk.
fn riff_tag(f: &mut File, r: &Riff) -> Res<Option<(Id3, Vec<u8>)>> {
    let Some(c) = riff_id3(r) else {
        return Ok(None);
    };
    let buf = read_at(f, c.start + 8, c.size)?;
    if buf.len() < 3 || &buf[..3] != b"ID3" {
        return Err("the ID3 chunk does not hold an ID3 tag".into());
    }
    let tag = Id3::parse(&buf)?;
    let extra = buf[(tag.total as usize).min(buf.len())..].to_vec();
    Ok(Some((tag, extra)))
}

pub fn riff_items(f: &mut File, le: bool) -> Res<Vec<(String, Vec<u8>)>> {
    let r = riff_open(f, le)?;
    Ok(riff_tag(f, &r)?
        .map(|(t, _)| t.serato_items())
        .unwrap_or_default())
}

pub fn riff_splice(f: &mut File, le: bool, w: &Wanted) -> Res<Vec<Piece>> {
    let r = riff_open(f, le)?;
    let len = len_of(f)?;
    let (id, old, tag_bytes) = match (riff_tag(f, &r)?, riff_id3(&r)) {
        (Some((tag, extra)), Some(c)) => {
            let mut b = tag.with_items(w)?;
            b.extend_from_slice(&extra);
            (c.id, Some((c.start, c.end)), b)
        }
        _ if nothing_wanted(w) => return Ok(vec![Piece::Range(0, len)]),
        _ => (*if le { b"id3 " } else { b"ID3 " }, None, Id3::fresh(w)?),
    };
    let mut chunk = id.to_vec();
    let sz = tag_bytes.len() as u32;
    chunk.extend_from_slice(&if le {
        sz.to_le_bytes()
    } else {
        sz.to_be_bytes()
    });
    chunk.extend_from_slice(&tag_bytes);
    if tag_bytes.len() % 2 == 1 {
        chunk.push(0);
    }
    let old_len = old.map_or(0, |(s, e)| e - s) as i64;
    let form_size = (r.form_end - 8) as i64 + chunk.len() as i64 - old_len;
    if form_size > u32::MAX as i64 {
        return Err("the file would be larger than 4 GB".into());
    }
    let fs = form_size as u32;
    let fs_bytes = if le {
        fs.to_le_bytes()
    } else {
        fs.to_be_bytes()
    };
    let mut p = vec![Piece::Range(0, 4), Piece::Bytes(fs_bytes.to_vec())];
    match old {
        Some((s, e)) => p.extend([
            Piece::Range(8, s),
            Piece::Bytes(chunk),
            Piece::Range(e, len),
        ]),
        None => p.extend([
            Piece::Range(8, r.form_end),
            Piece::Bytes(chunk),
            Piece::Range(r.form_end, len),
        ]),
    }
    Ok(p)
}

pub fn riff_others(f: &mut File, le: bool) -> Res<Vec<Print>> {
    let r = riff_open(f, le)?;
    let len = len_of(f)?;
    let mut v = vec![print("form type", &read_at(f, 8, 4)?)];
    let mut rest = vec![(12, len)];
    if let Some(c) = riff_id3(&r) {
        rest = vec![(12, c.start), (c.end, len)];
    }
    if let Some((tag, extra)) = riff_tag(f, &r)? {
        v.extend(tag.others());
        if !extra.is_empty() {
            v.push(print("after the tag in its chunk", &extra));
        }
    }
    v.push(print_ranges(f, "everything but the ID3 chunk", &rest)?);
    Ok(v)
}

// ---- FLAC --------------------------------------------------------------------------------

struct FlacBlock {
    /// Position of the block header.
    start: u64,
    kind: u8,
    last: bool,
    len: u64,
}

struct Flac {
    /// Bytes before "fLaC" (an ID3 tag some files carry in front).
    magic: u64,
    blocks: Vec<FlacBlock>,
    audio: u64,
}

fn flac_parse(f: &mut File) -> Res<Flac> {
    let flen = len_of(f)?;
    let magic = read_id3_at(f, 0, flen)?.map_or(0, |t| t.total);
    if flen < magic + 4 || read_at(f, magic, 4)? != b"fLaC" {
        return Err("not a FLAC file".into());
    }
    let mut pos = magic + 4;
    let mut blocks = Vec::new();
    loop {
        if pos + 4 > flen {
            return Err("the FLAC metadata is truncated".into());
        }
        let h = read_at(f, pos, 4)?;
        let len = ((h[1] as u64) << 16) | ((h[2] as u64) << 8) | h[3] as u64;
        let last = h[0] & 0x80 != 0;
        if pos + 4 + len > flen {
            return Err("a FLAC metadata block runs past the end of the file".into());
        }
        blocks.push(FlacBlock {
            start: pos,
            kind: h[0] & 0x7f,
            last,
            len,
        });
        pos += 4 + len;
        if last {
            break;
        }
    }
    Ok(Flac {
        magic,
        blocks,
        audio: pos,
    })
}

/// A Vorbis comment block cut into raw entries.
struct Vorbis {
    vendor: Vec<u8>,
    entries: Vec<Vec<u8>>,
    /// Bytes after the declared entries, kept as they were.
    rest: Vec<u8>,
}

fn vorbis_parse(b: &[u8]) -> Res<Vorbis> {
    let bad = || "the Vorbis comment block is truncated".to_string();
    if b.len() < 4 {
        return Err(bad());
    }
    let vl = le32(b) as usize;
    let mut p = 4;
    let vendor = b.get(p..p + vl).ok_or_else(bad)?.to_vec();
    p += vl;
    let n = le32(b.get(p..p + 4).ok_or_else(bad)?) as usize;
    p += 4;
    let mut entries = Vec::new();
    for _ in 0..n {
        let Some(h) = b.get(p..p + 4) else { break };
        let l = le32(h) as usize;
        let Some(e) = b.get(p + 4..p + 4 + l) else {
            break;
        };
        entries.push(e.to_vec());
        p += 4 + l;
    }
    Ok(Vorbis {
        vendor,
        entries,
        rest: b[p..].to_vec(),
    })
}

fn entry_key(e: &[u8]) -> String {
    let k = e.iter().position(|&c| c == b'=').map_or(e, |i| &e[..i]);
    String::from_utf8_lossy(k).to_ascii_uppercase()
}

fn flac_vorbis(f: &mut File, fl: &Flac) -> Res<Option<(usize, Vorbis)>> {
    for (i, b) in fl.blocks.iter().enumerate() {
        if b.kind == 4 {
            let body = read_at(f, b.start + 4, b.len)?;
            return Ok(Some((i, vorbis_parse(&body)?)));
        }
    }
    Ok(None)
}

/// (upper-case key, raw value) of every comment.
pub fn flac_items(f: &mut File) -> Res<Vec<(String, Vec<u8>)>> {
    let fl = flac_parse(f)?;
    let Some((_, v)) = flac_vorbis(f, &fl)? else {
        return Ok(Vec::new());
    };
    Ok(v.entries
        .iter()
        .filter_map(|e| {
            let i = e.iter().position(|&c| c == b'=')?;
            Some((entry_key(e), e[i + 1..].to_vec()))
        })
        .collect())
}

const FLAC_MANAGED: [&str; 2] = ["SERATO_MARKERS_V2", "SERATO_BEATGRID"];

pub fn flac_splice(f: &mut File, wrapped: &[(&str, Option<String>)]) -> Res<Vec<Piece>> {
    let fl = flac_parse(f)?;
    let len = len_of(f)?;
    let existing = flac_vorbis(f, &fl)?;
    let mut v = match &existing {
        Some((_, v)) => Vorbis {
            vendor: v.vendor.clone(),
            entries: v.entries.clone(),
            rest: v.rest.clone(),
        },
        None if wrapped.iter().all(|(_, d)| d.is_none()) => return Ok(vec![Piece::Range(0, len)]),
        None => Vorbis {
            vendor: b"openanalysis".to_vec(),
            entries: Vec::new(),
            rest: Vec::new(),
        },
    };
    v.entries
        .retain(|e| !FLAC_MANAGED.contains(&entry_key(e).as_str()));
    for (key, val) in wrapped {
        if let Some(val) = val {
            v.entries.push(format!("{key}={val}").into_bytes());
        }
    }
    let mut body = (v.vendor.len() as u32).to_le_bytes().to_vec();
    body.extend_from_slice(&v.vendor);
    body.extend_from_slice(&(v.entries.len() as u32).to_le_bytes());
    for e in &v.entries {
        body.extend_from_slice(&(e.len() as u32).to_le_bytes());
        body.extend_from_slice(e);
    }
    body.extend_from_slice(&v.rest);
    if body.len() >= 1 << 24 {
        return Err("the Vorbis comment block would be larger than 16 MB".into());
    }
    let block = |last: bool| {
        let mut b = vec![4 | if last { 0x80 } else { 0 }];
        b.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        b.extend_from_slice(&body);
        b
    };
    Ok(match existing {
        Some((i, _)) => {
            let b = &fl.blocks[i];
            vec![
                Piece::Range(0, b.start),
                Piece::Bytes(block(b.last)),
                Piece::Range(b.start + 4 + b.len, len),
            ]
        }
        None => {
            // After STREAMINFO, which is always the first block.
            let first = &fl.blocks[0];
            let end = first.start + 4 + first.len;
            let hdr = read_at(f, first.start, 1)?[0] & 0x7f;
            vec![
                Piece::Range(0, first.start),
                Piece::Bytes(vec![hdr]),
                Piece::Range(first.start + 1, end),
                Piece::Bytes(block(first.last)),
                Piece::Range(end, len),
            ]
        }
    })
}

pub fn flac_others(f: &mut File) -> Res<Vec<Print>> {
    let fl = flac_parse(f)?;
    let len = len_of(f)?;
    let mut v = Vec::new();
    if fl.magic > 0 {
        v.push(print_range(f, "ID3 tag before fLaC", 0, fl.magic)?);
    }
    for (i, b) in fl.blocks.iter().enumerate() {
        let body = read_at(f, b.start + 4, b.len)?;
        if b.kind == 4 {
            let vc = vorbis_parse(&body)?;
            v.push(print("vorbis vendor", &vc.vendor));
            for e in vc
                .entries
                .iter()
                .filter(|e| !FLAC_MANAGED.contains(&entry_key(e).as_str()))
            {
                v.push(print(format!("comment {}", entry_key(e)), e));
            }
            v.push(print("vorbis rest", &vc.rest));
        } else {
            v.push(print(
                format!("block {i} type {} ({} bytes)", b.kind, b.len),
                &body,
            ));
        }
    }
    v.push(print_range(f, "audio", fl.audio, len)?);
    Ok(v)
}

// ---- MP4 ---------------------------------------------------------------------------------

#[derive(Clone)]
struct Atom {
    kind: [u8; 4],
    start: usize,
    /// Header length: 8, or 16 with a 64-bit size.
    hdr: usize,
    end: usize,
}

impl Atom {
    fn body(&self) -> usize {
        self.start + self.hdr
    }
}

fn atoms_in(b: &[u8], from: usize, to: usize) -> Vec<Atom> {
    let mut out = Vec::new();
    let mut p = from;
    while p + 8 <= to {
        let mut size = be32(&b[p..p + 4]) as usize;
        let kind = [b[p + 4], b[p + 5], b[p + 6], b[p + 7]];
        let mut hdr = 8;
        if size == 1 && p + 16 <= to {
            size = u64::from_be_bytes(b[p + 8..p + 16].try_into().expect("8 bytes")) as usize;
            hdr = 16;
        } else if size == 0 {
            size = to - p;
        }
        if size < hdr || p + size > to {
            break;
        }
        out.push(Atom {
            kind,
            start: p,
            hdr,
            end: p + size,
        });
        p += size;
    }
    out
}

fn find(v: &[Atom], kind: &[u8; 4]) -> Option<Atom> {
    v.iter().find(|a| &a.kind == kind).cloned()
}

const SERATO_MEAN: &str = "com.serato.dj";
const MP4_MANAGED: [&str; 3] = ["markersv2", "markers", "beatgrid"];

/// (mean, name, text) of a `----` atom.
fn freeform(b: &[u8], a: &Atom) -> Option<(String, String, Vec<u8>)> {
    let kids = atoms_in(b, a.body(), a.end);
    let text = |k: &[u8; 4], skip: usize| {
        let x = find(&kids, k)?;
        b.get(x.body() + skip..x.end).map(|s| s.to_vec())
    };
    let mean = String::from_utf8_lossy(&text(b"mean", 4)?).into_owned();
    let name = String::from_utf8_lossy(&text(b"name", 4)?).into_owned();
    Some((mean, name, text(b"data", 8)?))
}

fn is_managed_atom(m: &[u8], a: &Atom) -> bool {
    &a.kind == b"----"
        && freeform(m, a)
            .is_some_and(|(mean, n, _)| mean == SERATO_MEAN && MP4_MANAGED.contains(&n.as_str()))
}

fn atom_bytes(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn freeform_atom(name: &str, text: &str) -> Vec<u8> {
    let mut mean = vec![0u8; 4];
    mean.extend_from_slice(SERATO_MEAN.as_bytes());
    let mut nm = vec![0u8; 4];
    nm.extend_from_slice(name.as_bytes());
    let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
    data.extend_from_slice(text.as_bytes());
    let mut body = atom_bytes(b"mean", &mean);
    body.extend(atom_bytes(b"name", &nm));
    body.extend(atom_bytes(b"data", &data));
    atom_bytes(b"----", &body)
}

/// Reads `moov` into memory: (start and end in the file, bytes).
fn read_moov(f: &mut File) -> Res<(u64, u64, Vec<u8>)> {
    let len = len_of(f)?;
    let mut pos = 0;
    while pos + 8 <= len {
        let h = read_at(f, pos, 16.min(len - pos))?;
        let mut size = be32(&h[..4]) as u64;
        if size == 1 && h.len() >= 16 {
            size = u64::from_be_bytes(h[8..16].try_into().expect("8 bytes"));
        } else if size == 0 {
            size = len - pos;
        }
        if size < 8 || pos + size > len {
            return Err("an MP4 atom runs past the end of the file".into());
        }
        if &h[4..8] == b"moov" {
            if be32(&h[..4]) == 1 {
                return Err("a 64-bit moov atom is not supported".into());
            }
            return Ok((pos, pos + size, read_at(f, pos, size)?));
        }
        pos += size;
    }
    Err("no moov atom".into())
}

/// `moov > udta > meta > ilst`, as far as the file has it.
struct Loc {
    udta: Option<Atom>,
    meta: Option<Atom>,
    ilst: Option<Atom>,
}

fn locate(m: &[u8]) -> Loc {
    let udta = find(&atoms_in(m, 8, m.len()), b"udta");
    let meta = udta
        .as_ref()
        .and_then(|u| find(&atoms_in(m, u.body(), u.end), b"meta"));
    // `meta` is a full atom: four bytes of version and flags come before its children.
    let ilst = meta
        .as_ref()
        .and_then(|a| find(&atoms_in(m, a.body() + 4, a.end), b"ilst"));
    Loc { udta, meta, ilst }
}

fn ilst_children(m: &[u8]) -> Vec<Atom> {
    locate(m)
        .ilst
        .map(|i| atoms_in(m, i.body(), i.end))
        .unwrap_or_default()
}

/// (name, text) of every Serato freeform atom.
pub fn mp4_items(f: &mut File) -> Res<Vec<(String, Vec<u8>)>> {
    let (_, _, m) = read_moov(f)?;
    Ok(ilst_children(&m)
        .iter()
        .filter(|a| &a.kind == b"----")
        .filter_map(|a| freeform(&m, a))
        .filter(|(mean, _, _)| mean == SERATO_MEAN)
        .map(|(_, name, text)| (name, text))
        .collect())
}

fn splice_at(m: &[u8], s: usize, e: usize, with: &[u8]) -> Vec<u8> {
    let mut v = m[..s].to_vec();
    v.extend_from_slice(with);
    v.extend_from_slice(&m[e..]);
    v
}

/// Adds `delta` to the 32-bit size of the atom starting at `at`.
fn grow(m: &mut [u8], at: usize, delta: i64) -> Res<()> {
    let old = be32(&m[at..at + 4]);
    if old <= 1 {
        return Err("an MP4 atom above the tags has a 64-bit or open-ended size".into());
    }
    m[at..at + 4].copy_from_slice(&((old as i64 + delta) as u32).to_be_bytes());
    Ok(())
}

/// Adds `delta` to every chunk offset that points at or past `from` (the old end of moov).
fn patch_offsets(m: &mut [u8], s: usize, e: usize, from: u64, delta: i64) -> Res<()> {
    let kids = atoms_in(m, s, e);
    for a in kids {
        match &a.kind {
            b"trak" | b"mdia" | b"minf" | b"stbl" => {
                patch_offsets(m, a.body(), a.end, from, delta)?
            }
            b"stco" | b"co64" => {
                let wide = &a.kind == b"co64";
                let w = if wide { 8 } else { 4 };
                let n = be32(&m[a.body() + 4..a.body() + 8]) as usize;
                let base = a.body() + 8;
                if base + n * w > a.end {
                    return Err("a chunk offset table is truncated".into());
                }
                for i in 0..n {
                    let p = base + i * w;
                    let v = if wide {
                        u64::from_be_bytes(m[p..p + 8].try_into().expect("8 bytes"))
                    } else {
                        be32(&m[p..p + 4]) as u64
                    };
                    if v >= from {
                        let nv = (v as i64 + delta) as u64;
                        if wide {
                            m[p..p + 8].copy_from_slice(&nv.to_be_bytes());
                        } else if nv > u32::MAX as u64 {
                            return Err("a chunk offset no longer fits 32 bits".into());
                        } else {
                            m[p..p + 4].copy_from_slice(&(nv as u32).to_be_bytes());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn meta_atom(ilst: &[u8]) -> Vec<u8> {
    let mut h = vec![0u8; 8];
    h.extend_from_slice(b"mdirappl");
    h.extend_from_slice(&[0u8; 9]);
    let mut body = vec![0u8; 4];
    body.extend(atom_bytes(b"hdlr", &h));
    body.extend_from_slice(ilst);
    atom_bytes(b"meta", &body)
}

pub fn mp4_splice(f: &mut File, wrapped: &[(&str, Option<String>)]) -> Res<Vec<Piece>> {
    let len = len_of(f)?;
    let (mstart, mend, m) = read_moov(f)?;
    let mut children: Vec<u8> = ilst_children(&m)
        .iter()
        .filter(|a| !is_managed_atom(&m, a))
        .flat_map(|a| m[a.start..a.end].to_vec())
        .collect();
    for (name, val) in wrapped {
        if let Some(v) = val {
            children.extend(freeform_atom(name, v));
        }
    }
    let ilst = atom_bytes(b"ilst", &children);
    let loc = locate(&m);
    let mut nm;
    match (&loc.udta, &loc.meta, &loc.ilst) {
        (Some(u), Some(me), Some(il)) => {
            let d = ilst.len() as i64 - (il.end - il.start) as i64;
            nm = splice_at(&m, il.start, il.end, &ilst);
            grow(&mut nm, me.start, d)?;
            grow(&mut nm, u.start, d)?;
            grow(&mut nm, 0, d)?;
        }
        (Some(u), Some(me), None) => {
            nm = splice_at(&m, me.end, me.end, &ilst);
            let d = ilst.len() as i64;
            grow(&mut nm, me.start, d)?;
            grow(&mut nm, u.start, d)?;
            grow(&mut nm, 0, d)?;
        }
        (Some(u), None, _) => {
            let meta = meta_atom(&ilst);
            nm = splice_at(&m, u.end, u.end, &meta);
            grow(&mut nm, u.start, meta.len() as i64)?;
            grow(&mut nm, 0, meta.len() as i64)?;
        }
        _ => {
            let udta = atom_bytes(b"udta", &meta_atom(&ilst));
            nm = splice_at(&m, m.len(), m.len(), &udta);
            grow(&mut nm, 0, udta.len() as i64)?;
        }
    }
    let delta = nm.len() as i64 - m.len() as i64;
    if delta != 0 {
        let end = nm.len();
        patch_offsets(&mut nm, 8, end, mend, delta)?;
    }
    Ok(vec![
        Piece::Range(0, mstart),
        Piece::Bytes(nm),
        Piece::Range(mend, len),
    ])
}

/// Leaves of the moov tree, except Serato's managed atoms, chunk offsets and the `hdlr` of
/// a `meta` (the parts a write may change).
fn moov_leaves(m: &[u8], s: usize, e: usize, path: &str, out: &mut Vec<Print>) {
    for a in atoms_in(m, s, e) {
        let k = String::from_utf8_lossy(&a.kind).into_owned();
        let here = format!("{path}/{k}");
        match &a.kind {
            b"trak" | b"mdia" | b"minf" | b"stbl" | b"dinf" | b"edts" | b"udta" => {
                moov_leaves(m, a.body(), a.end, &here, out)
            }
            b"meta" => moov_leaves(m, a.body() + 4, a.end, &here, out),
            b"ilst" => {
                for c in atoms_in(m, a.body(), a.end) {
                    if !is_managed_atom(m, &c) {
                        out.push(print(
                            format!("{here}/{}", String::from_utf8_lossy(&c.kind)),
                            &m[c.start..c.end],
                        ));
                    }
                }
            }
            b"stco" | b"co64" => {
                out.push(print(format!("{here} (count)"), &m[a.body()..a.body() + 8]))
            }
            b"hdlr" if path.ends_with("/meta") => {}
            _ => out.push(print(here, &m[a.start..a.end])),
        }
    }
}

pub fn mp4_others(f: &mut File) -> Res<Vec<Print>> {
    let len = len_of(f)?;
    let (mstart, mend, m) = read_moov(f)?;
    let mut v = vec![print_range(f, "before moov", 0, mstart)?];
    moov_leaves(&m, 8, m.len(), "moov", &mut v);
    v.push(print_range(f, "after moov", mend, len)?);
    Ok(v)
}
