#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]
//! Stored detail waveforms (spec section 10a) and the Rekordbox waveform sections made
//! from them.
//!
//! Translation only: every function here reshapes bytes that something else measured. Nothing
//! reads audio and nothing is analysed. The stored form is `points x 4` bytes (`all`, `low`,
//! `mid`, `high`, peak amplitude on a linear byte scale, 150 points per second). Rekordbox
//! keeps coarser values in five sections, so going to a stick quantises and resamples, and
//! coming back is only as exact as the stick:
//!
//! - Height is 5 bits (PWAV, PWV3, PWV5), 4 bits (PWV2) or 7 bits (PWV4); each colour band
//!   in PWV5 is 3 bits. Reading a stick back therefore gives values on those coarse steps,
//!   and writing them again gives the same bytes.
//! - PWAV (400 columns), PWV2 (100) and PWV4 (1200) take the largest value of every band over
//!   the points a column covers, so a peak never disappears.
//! - Whiteness (PWAV, PWV3, PWV4) is the share of `mid` and `high` in the three bands. It is a
//!   display value Rekordbox derives its own way, so it can differ from what Rekordbox made.
//! - Only PWV5 (150 points per second, 3-bit colour per band) can be read back into a stored
//!   waveform; a stick with no PWV5 yields none. The newer PWV6/PWV7 sections are not read.

use crate::rbusb::stick::Waveforms;
use openanalysis::{Track, WaveformDetail};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

/// Points per second of a stored detail waveform (spec section 10a).
pub const RATE: u32 = 150;
/// Bytes per point: `all`, `low`, `mid`, `high`.
pub const BANDS: usize = 4;

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The stored waveform of `track`, read from the file its block points at (relative to
/// `doc_dir`). `Ok(None)`: the track has no block. `Err(why)`: it has one that cannot be
/// used (stale, missing, wrong length or hash), so the caller treats the track as having none.
pub fn read_stored(doc_dir: Option<&Path>, track: &Track) -> Result<Option<Vec<u8>>, String> {
    let Some(block) = track
        .analysis
        .as_ref()
        .and_then(|a| a.waveform_detail.as_ref())
    else {
        return Ok(None);
    };
    if track.identity.audio_sha256.as_deref() != Some(block.audio_sha256.as_str()) {
        return Err("stored waveform is for other audio (stale audio_sha256): not used".into());
    }
    let dir = doc_dir.ok_or("stored waveform: the document's folder is unknown, file not found")?;
    let path = dir.join(&block.path);
    let bytes =
        std::fs::read(&path).map_err(|e| format!("stored waveform {}: {e}", path.display()))?;
    if bytes.len() as u64 != block.points * BANDS as u64 {
        return Err(format!(
            "stored waveform {} has {} bytes, the document says {} points: not used",
            path.display(),
            bytes.len(),
            block.points
        ));
    }
    if sha256_hex(&bytes) != block.sha256 {
        return Err(format!(
            "stored waveform {} does not match its sha256: not used",
            path.display()
        ));
    }
    Ok(Some(bytes))
}

fn q(v: u8, max: u32) -> u32 {
    (u32::from(v) * max + 127) / 255
}

/// Share of `mid` and `high` in the three bands, 0..=max (integer maths, so it is exact and
/// deterministic).
fn whiteness(low: u8, mid: u8, high: u8, max: u32) -> u32 {
    let total = u32::from(low) + u32::from(mid) + u32::from(high);
    if total == 0 {
        return 0;
    }
    ((u32::from(mid) + u32::from(high)) * max * 2 + total) / (2 * total)
}

type Point = [u8; BANDS];

fn points(detail: &[u8]) -> Vec<Point> {
    detail
        .chunks_exact(BANDS)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect()
}

/// `n` columns over `pts`: each takes the largest value of every band over its points.
fn columns(pts: &[Point], n: usize) -> Vec<Point> {
    (0..n)
        .map(|j| {
            let mut out = [0u8; BANDS];
            if !pts.is_empty() {
                let lo = (j * pts.len() / n).min(pts.len() - 1);
                let hi = ((j + 1) * pts.len() / n).clamp(lo + 1, pts.len());
                for p in &pts[lo..hi] {
                    for (o, v) in out.iter_mut().zip(p) {
                        *o = (*o).max(*v);
                    }
                }
            }
            out
        })
        .collect()
}

fn mono(p: &Point) -> u8 {
    let h = q(p[0], 31);
    let w = whiteness(p[1], p[2], p[3], 7);
    u8::try_from(h | (w << 5)).unwrap_or(u8::MAX)
}

/// The five Rekordbox waveform sections of a stored detail waveform.
pub fn pack(detail: &[u8]) -> Waveforms {
    let pts = points(detail);
    let pwav = columns(&pts, 400).iter().map(mono).collect();
    let pwv2 = columns(&pts, 100)
        .iter()
        .map(|p| u8::try_from(q(p[0], 15)).unwrap_or(15))
        .collect();
    let pwv3 = pts.iter().map(mono).collect();
    let mut pwv4 = Vec::with_capacity(1200 * 6);
    for p in columns(&pts, 1200) {
        let w = u8::try_from(whiteness(p[1], p[2], p[3], 127)).unwrap_or(127);
        pwv4.extend_from_slice(&[
            w,
            w / 2,
            u8::try_from(q(p[0], 127)).unwrap_or(127),
            u8::try_from(q(p[1], 127)).unwrap_or(127),
            u8::try_from(q(p[2], 127)).unwrap_or(127),
            u8::try_from(q(p[3], 127)).unwrap_or(127),
        ]);
    }
    let mut pwv5 = Vec::with_capacity(pts.len() * 2);
    for p in &pts {
        // Rekordbox's layout (crate-digger, rekordcrate, pyrekordbox): one big-endian word,
        // red bits 15-13, green 12-10, blue 9-7, height 6-2, bits 1-0 zero.
        let v = (q(p[1], 7) << 13) | (q(p[2], 7) << 10) | (q(p[3], 7) << 7) | (q(p[0], 31) << 2);
        pwv5.extend_from_slice(&u16::try_from(v).unwrap_or(u16::MAX).to_be_bytes());
    }
    Waveforms {
        pwav,
        pwv2,
        pwv3,
        pwv4,
        pwv5,
    }
}

fn widen(v: u32, max: u32) -> u8 {
    u8::try_from((v * 255 + max / 2) / max).unwrap_or(u8::MAX)
}

/// A stored detail waveform from a stick's PWV5 section (2 bytes per point, one big-endian
/// word: red = `low` bits 15-13, green = `mid` bits 12-10, blue = `high` bits 9-7, height =
/// `all` bits 6-2).
pub fn unpack_pwv5(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 * BANDS);
    for c in data.chunks_exact(2) {
        let v = u32::from(u16::from_be_bytes([c[0], c[1]]));
        out.extend_from_slice(&[
            widen((v >> 2) & 31, 31),
            widen((v >> 13) & 7, 7),
            widen((v >> 10) & 7, 7),
            widen((v >> 7) & 7, 7),
        ]);
    }
    out
}

/// The block for a stored waveform whose file holds `bytes`, at `path` (relative to the document).
pub fn block(
    path: String,
    bytes: &[u8],
    audio_sha256: String,
    source: openanalysis::Source,
) -> WaveformDetail {
    let mut b = WaveformDetail::new(
        RATE,
        (bytes.len() / BANDS) as u64,
        ["all", "low", "mid", "high"].map(String::from).to_vec(),
        "u8".into(),
        path,
        sha256_hex(bytes),
        audio_sha256,
    );
    b.source = Some(source);
    b
}

/// Writes `bytes` as `<audio file name>.oa.waveform` in `dir` and returns the file name. A
/// file already there with other bytes (two tracks with the same file name) is kept, and the
/// new one gets the first 8 hex digits of its hash in its name.
pub fn store(dir: &Path, audio_file_name: &str, bytes: &[u8]) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut name = format!("{audio_file_name}.oa.waveform");
    let taken = |n: &str| std::fs::read(dir.join(n)).ok().filter(|old| old != bytes);
    if taken(&name).is_some() {
        name = format!("{audio_file_name}.{}.oa.waveform", &sha256_hex(bytes)[..8]);
    }
    std::fs::write(dir.join(&name), bytes)
        .map_err(|e| format!("{}: {e}", dir.join(&name).display()))?;
    Ok(name)
}

/// `to` as a path relative to the directory `from` (both absolute and normalised).
pub fn relative(from: &Path, to: &Path) -> PathBuf {
    let f: Vec<Component> = from.components().collect();
    let t: Vec<Component> = to.components().collect();
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..f.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    out
}
