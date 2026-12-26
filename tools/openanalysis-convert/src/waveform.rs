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
//! - PWV5 (150 points per second) and PWV7 (the `.2EX` 3-band detail) can be read back into a
//!   stored waveform; a stick with no PWV5 yields none. PWV7, when present, gives the bands at
//!   full precision; PWV5's colour is a display value derived from them and is not read as
//!   bands then. PWV6 (a preview) is not read.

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

/// `n` columns over `pts`: the mean and the largest value of every band over the points a
/// column covers, as `(mean, max)` per band. Same windows as [`columns`].
fn windows(pts: &[Point], n: usize) -> Vec<([f64; BANDS], [f64; BANDS])> {
    (0..n)
        .map(|j| {
            let mut sum = [0f64; BANDS];
            let mut max = [0f64; BANDS];
            let mut count = 0f64;
            if !pts.is_empty() {
                let lo = (j * pts.len() / n).min(pts.len() - 1);
                let hi = ((j + 1) * pts.len() / n).clamp(lo + 1, pts.len());
                count = (hi - lo) as f64;
                for p in &pts[lo..hi] {
                    for i in 0..BANDS {
                        sum[i] += f64::from(p[i]);
                        max[i] = max[i].max(f64::from(p[i]));
                    }
                }
            }
            let mean = sum.map(|v| if count > 0.0 { v / count } else { 0.0 });
            (mean, max)
        })
        .collect()
}

fn byte(v: f64, top: u8) -> u8 {
    v.round().clamp(0.0, f64::from(top)) as u8
}

/// Scale a byte (0..=255) to 0..=127 for a colour-preview or 3-band value.
fn to127(v: f64) -> f64 {
    v * 127.0 / 255.0
}

/// One PWV4 column (colour preview, 6 bytes) from the windowed bands. Rekordbox computes
/// these from the audio with a method that is not published; this is a least-squares fit to
/// the 22 tracks of `fixtures/rekordbox-golden` (heights in 5 bits, bands in 0..=127), so
/// the values follow the same shape and range as Rekordbox's but are not equal to them.
/// Bytes: 0 and 2 follow the height, 1 is its complement-like partner, 3-5 are the low, mid
/// and high band.
fn pwv4_column(mean: &[f64; BANDS], max: &[f64; BANDS]) -> [u8; 6] {
    let (hm, hx) = (mean[0] * 31.0 / 255.0, max[0] * 31.0 / 255.0);
    let (m, x) = (mean.map(to127), max.map(to127));
    [
        byte(28.278 + 2.775 * hx + 0.835 * hm, 127),
        byte(221.057 - 2.914 * hx + 0.058 * hm, 255),
        byte(26.301 + 3.163 * hx + 0.536 * hm, 127),
        byte(-1.956 - 0.097 * m[1] + 1.020 * x[1], 127),
        byte(0.175 + 0.023 * m[2] + 0.169 * x[2], 127),
        byte(-0.011 + 0.026 * m[3] + 0.584 * x[3], 127),
    ]
}

/// One PWV6 column (3-band preview, 3 bytes), fitted the same way as [`pwv4_column`].
fn pwv6_column(mean: &[f64; BANDS], max: &[f64; BANDS]) -> [u8; 3] {
    let (m, x) = (mean.map(to127), max.map(to127));
    [
        byte(7.487 + 0.357 * m[1] - 0.027 * x[1], 127),
        byte(7.584 + 0.481 * m[2] - 0.082 * x[2], 127),
        byte(0.426 + 0.834 * m[3] + 0.143 * x[3], 127),
    ]
}

/// The PWV5 colour (red, green, blue, 3 bits each) of a point. Rekordbox derives it from
/// the share of each band with a method that is not published; this is a least-squares fit
/// to the golden corpus on the bands' ratios to the loudest one (mean error about 0.4 of
/// one step of 7). A point with no energy is white, as Rekordbox draws silence.
fn pwv5_colour(p: &Point) -> (u32, u32, u32) {
    let (a, b, c) = (f64::from(p[1]), f64::from(p[2]), f64::from(p[3]));
    let m = a.max(b).max(c);
    if m == 0.0 {
        return (7, 7, 7);
    }
    let (a, b, c) = (a / m, b / m, c / m);
    let step = |v: f64| u32::from(byte(v, 7));
    (
        step(4.04 + 3.86 * a - 2.02 * b + 1.39 * c),
        step(4.87 - 6.04 * a + 3.32 * b + 0.21 * c),
        step(2.78 - 2.47 * a - 0.44 * b + 8.68 * c),
    )
}

/// The Rekordbox waveform sections of a stored detail waveform.
pub fn pack(detail: &[u8]) -> Waveforms {
    let pts = points(detail);
    let pwav = columns(&pts, 400).iter().map(mono).collect();
    let pwv2 = columns(&pts, 100)
        .iter()
        .map(|p| u8::try_from(q(p[0], 15)).unwrap_or(15))
        .collect();
    let pwv3 = pts.iter().map(mono).collect();
    let mut pwv4 = Vec::with_capacity(1200 * 6);
    let mut pwv6 = Vec::with_capacity(1200 * 3);
    for (mean, max) in windows(&pts, 1200) {
        pwv4.extend_from_slice(&pwv4_column(&mean, &max));
        pwv6.extend_from_slice(&pwv6_column(&mean, &max));
    }
    let mut pwv5 = Vec::with_capacity(pts.len() * 2);
    let mut pwv7 = Vec::with_capacity(pts.len() * 3);
    for p in &pts {
        // Rekordbox's layout (crate-digger, rekordcrate, pyrekordbox): one big-endian word,
        // red bits 15-13, green 12-10, blue 9-7, height 6-2, bits 1-0 zero.
        let (r, g, b) = pwv5_colour(p);
        let v = (r << 13) | (g << 10) | (b << 7) | (q(p[0], 31) << 2);
        pwv5.extend_from_slice(&u16::try_from(v).unwrap_or(u16::MAX).to_be_bytes());
        // The 3-band detail waveform (CDJ-3000): low, mid, high on 0..=127.
        pwv7.extend_from_slice(&[
            u8::try_from(q(p[1], 127)).unwrap_or(127),
            u8::try_from(q(p[2], 127)).unwrap_or(127),
            u8::try_from(q(p[3], 127)).unwrap_or(127),
        ]);
    }
    Waveforms {
        pwav,
        pwv2,
        pwv3,
        pwv4,
        pwv5,
        pwv6,
        pwv7,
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

/// A stored detail waveform from a stick's PWV5 and, when the `.2EX` file has one, its PWV7.
/// PWV7 holds the three bands on 0..=127 at full precision, so it gives `low`, `mid` and
/// `high`; PWV5 gives `all` (its colour is a derived display value, not the bands). Without a
/// PWV7 of the same length, everything comes from PWV5 as in [`unpack_pwv5`].
pub fn unpack_detail(pwv5: &[u8], pwv7: Option<&[u8]>) -> Vec<u8> {
    let mut out = unpack_pwv5(pwv5);
    let Some(p7) = pwv7.filter(|p| p.len() == pwv5.len() / 2 * 3) else {
        return out;
    };
    for (o, c) in out.chunks_exact_mut(BANDS).zip(p7.chunks_exact(3)) {
        for (dst, v) in o[1..].iter_mut().zip(c) {
            *dst = widen(u32::from(*v).min(127), 127);
        }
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
