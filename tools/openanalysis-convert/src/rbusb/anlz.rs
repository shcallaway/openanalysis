//! ANLZ (.DAT/.EXT) writer.
//!
//! Section inventory and constants mirror Rekordbox 7.2 golden exports:
//! - `.2EX`:  PPTH, PWV7, PWV6, PWVC (the CDJ-3000's 3-band waveforms)
//! - `.DAT`:  PPTH, PVBR, PQTZ, PWAV, PWV2, PCOB(hot), PCOB(memory)
//! - `.EXT`:  PPTH, PWV3, PCOB(hot), PCOB(memory), PCO2(hot), PCO2(memory),
//!   PQT2, PWV5, PWV4, PVB2 (FLAC only), PSSI
//!
//!
//! Cue placement mirrors Rekordbox 7.2 golden exports (M4): the `.DAT`
//! carries populated classic `PCOB` lists, the `.EXT` keeps its `PCOB`
//! lists empty and carries the extended `PCO2` lists. Entries are written
//! in descending-time order; memory cues chain prev/next indices while hot
//! cues leave both at `0xffff`.
//!
//! All values are big-endian.

use crate::rbusb::error::RbError;

/// The device-relative ANLZ directory for an audio path, as the PLAYER
/// derives it — e.g. `/PIONEER/USBANLZ/P013/00020F3F`.
///
/// XDJ hardware ignores the PDB's `analyze_path` string and recomputes the
/// ANLZ location from the audio path itself: a rolling hash over UTF-16
/// code units (`h = (h·0x5BC9 + c)·0x93B5 + c`, wrapping u32) mod 200003;
/// the 8-hex-digit directory is the hash, and the `P{XXX}` bucket packs
/// hash bits [0, 2, 6, 7, 9, 13, 16] (constants from rekordbox
/// disassembly, rhythmbox-to-pioneer-xdj-exporter PIONEER.md; bit mapping
/// derived and verified against all 22 golden-fixture pairs — writing ANLZ
/// anywhere else means no waveforms/grids on the deck).
pub fn anlz_rel_dir_for(device_audio_path: &str) -> String {
    let mut h: u32 = 0;
    for cu in device_audio_path.encode_utf16() {
        let cu = u32::from(cu);
        h = h
            .wrapping_mul(0x5BC9)
            .wrapping_add(cu)
            .wrapping_mul(0x93B5)
            .wrapping_add(cu);
    }
    let h = h % 200003;
    let p = (h & 1)
        | ((h >> 2) & 1) << 1
        | ((h >> 6) & 1) << 2
        | ((h >> 7) & 1) << 3
        | ((h >> 9) & 1) << 4
        | ((h >> 13) & 1) << 5
        | ((h >> 16) & 1) << 6;
    format!("/PIONEER/USBANLZ/P{p:03X}/{h:08X}")
}

/// One beat of a beatgrid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beat {
    /// Position inside the bar, 1–4 (1 = downbeat).
    pub beat_number: u16,
    /// Tempo at this beat in centi-BPM.
    pub tempo: u16,
    /// Beat time in milliseconds.
    pub time_ms: u32,
}

/// A classic cue-list entry (`PCPT`, 56 bytes, inside `PCOB`).
///
/// Field values and constants mirror Rekordbox 7.2 golden exports: `status`
/// is 0 for every golden cue, hot cues leave both order fields at `0xffff`,
/// memory cues chain file-order indices (prev, next) with `0xffff` at the
/// ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    /// 0 = memory cue, otherwise the 1-based hot cue slot (1 = A).
    pub hot_cue: u32,
    pub status: u32,
    /// Index of the previous cue in the list order (`0xffff` = none).
    pub order_first: u16,
    /// Index of the next cue in the list order (`0xffff` = none).
    pub order_last: u16,
    /// 1 = point cue, 2 = loop.
    pub cue_type: u8,
    pub time_ms: u32,
    /// Loop end in ms; `0xffff_ffff` for point cues.
    pub loop_time_ms: u32,
}

/// An extended cue-list entry (`PCP2`, 88 bytes + comment, inside `PCO2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtendedCue {
    /// 0 = memory cue, otherwise the 1-based hot cue slot (1 = A).
    pub hot_cue: u32,
    /// 1 = point cue, 2 = loop.
    pub cue_type: u8,
    pub time_ms: u32,
    /// Loop end in ms; `0xffff_ffff` for point cues.
    pub loop_time_ms: u32,
    /// Memory-cue color id; golden writes 0.
    pub color_id: u8,
    /// Beat-loop fraction (numerator, denominator); (0, 0) for point cues.
    pub loop_numerator: u16,
    pub loop_denominator: u16,
    /// Cue name, written as UTF-16BE with a trailing NUL. Empty = unnamed.
    pub comment: String,
    /// Hot-cue color: palette index + RGB. Golden writes index 0 with a
    /// populated RGB for hot cues, all zeros for memory cues.
    pub hot_cue_color_index: u8,
    pub hot_cue_color_rgb: (u8, u8, u8),
    /// Trailing 40 bytes Rekordbox writes after the color. Zero for fresh
    /// cues; preserved verbatim so golden files round-trip byte-identical.
    pub unknown_tail: [u8; 40],
}

impl ExtendedCue {
    /// A fresh entry with golden-default constants and a zero tail.
    pub fn new(hot_cue: u32, cue_type: u8, time_ms: u32, loop_time_ms: u32) -> Self {
        Self {
            hot_cue,
            cue_type,
            time_ms,
            loop_time_ms,
            color_id: 0,
            loop_numerator: 0,
            loop_denominator: 0,
            comment: String::new(),
            hot_cue_color_index: 0,
            hot_cue_color_rgb: (0, 0, 0),
            unknown_tail: [0u8; 40],
        }
    }
}

/// A track's cue lists in file order, ready to drop into [`DatContent`]
/// (classic) and [`ExtContent`] (extended).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CueList {
    pub hot: Vec<Cue>,
    pub memory: Vec<Cue>,
    pub hot_ext: Vec<ExtendedCue>,
    pub memory_ext: Vec<ExtendedCue>,
}

/// Everything needed to write a `.DAT` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatContent {
    /// Device-absolute audio path, e.g. `/Contents/Artist/Album/x.mp3`.
    pub path: String,
    /// 401-entry VBR seek table: byte offsets at positions 0..=400 (fence
    /// posts of 400 intervals; the last entry is ≈ the file size).
    /// All zeros is valid (Rekordbox writes zeros for CBR files).
    pub vbr: Vec<u32>,
    pub beats: Vec<Beat>,
    /// `(PWAV, PWV2)`: 400 monochrome preview columns (height 0-31 | whiteness<<5) and 100
    /// tiny ones (height 0-15). `None` writes no waveform sections.
    pub waveforms: Option<(Vec<u8>, Vec<u8>)>,
    /// Classic hot-cue list, already in file order (descending time).
    pub hot_cues: Vec<Cue>,
    /// Classic memory-cue list, already in file order (descending time).
    pub memory_cues: Vec<Cue>,
}

/// Everything needed to write an `.EXT` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtContent {
    pub path: String,
    /// `(PWV3, PWV4, PWV5)`: monochrome detail columns (150 per second, 1 byte each), 1200
    /// color preview columns × 6 bytes, and color detail columns (150 per second × 2
    /// bytes). `None` writes no waveform sections.
    pub waveforms: Option<(Vec<u8>, Vec<u8>, Vec<u8>)>,
    /// Extended hot-cue list, already in file order (descending time).
    pub hot_cues: Vec<ExtendedCue>,
    /// Extended memory-cue list, already in file order (descending time).
    pub memory_cues: Vec<ExtendedCue>,
    /// The beat grid again, for `PQT2` (the same entries as the `.DAT` file's `PQTZ`), with
    /// each beat's sub-millisecond part in thousandths of a ms (`beat_fractions`, one per
    /// beat; empty means all zero). Empty `beats` writes no `PQT2`.
    pub beats: Vec<Beat>,
    pub beat_fractions: Vec<u16>,
    /// The FLAC seek index for `PVB2`; `None` for any other audio.
    pub flac_seek: Option<crate::rbusb::flac_seek::FlacSeek>,
    /// Phrase-structure entries (PSSI); empty writes no section. Golden
    /// evidence: Rekordbox 7.2 writes PSSI last in the EXT.
    pub phrases: Vec<PhraseEntry>,
    /// Last grid beat number, for the PSSI header (ignored when `phrases`
    /// is empty).
    pub phrases_end_beat: u16,
}

fn be16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}
fn be32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// Build one section: magic + head_size + total_size + head_rest + content.
fn section(magic: &[u8; 4], head_rest: &[u8], content: &[u8]) -> Vec<u8> {
    let head_size = 12 + head_rest.len();
    let total = head_size + content.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(magic);
    be32(&mut out, head_size as u32);
    be32(&mut out, total as u32);
    out.extend_from_slice(head_rest);
    out.extend_from_slice(content);
    out
}

fn ppth(path: &str) -> Vec<u8> {
    let units: Vec<u16> = path.encode_utf16().collect();
    let len = ((units.len() + 1) * 2) as u32;
    let mut head = Vec::new();
    be32(&mut head, len);
    let mut content = Vec::with_capacity(len as usize);
    for u in &units {
        be16(&mut content, *u);
    }
    be16(&mut content, 0); // trailing NUL
    section(b"PPTH", &head, &content)
}

fn pvbr(table: &[u32]) -> Vec<u8> {
    assert_eq!(table.len(), 401, "PVBR needs exactly 401 entries");
    let mut head = Vec::new();
    be32(&mut head, 0); // unknown1
    let mut content = Vec::with_capacity(1604);
    for v in table {
        be32(&mut content, *v);
    }
    section(b"PVBR", &head, &content)
}

fn pqtz(beats: &[Beat]) -> Vec<u8> {
    let mut head = Vec::new();
    be32(&mut head, 0); // unknown1
    be32(&mut head, 0x0008_0000); // unknown2 (constant in rb7.2 exports)
    be32(&mut head, beats.len() as u32);
    let mut content = Vec::with_capacity(beats.len() * 8);
    for b in beats {
        be16(&mut content, b.beat_number);
        be16(&mut content, b.tempo);
        be32(&mut content, b.time_ms);
    }
    section(b"PQTZ", &head, &content)
}

fn pwav(data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len(), 400, "PWAV is fixed at 400 columns");
    let mut head = Vec::new();
    be32(&mut head, data.len() as u32);
    be32(&mut head, 0x0001_0000);
    section(b"PWAV", &head, data)
}

fn pwv2(data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len(), 100, "PWV2 is fixed at 100 columns");
    let mut head = Vec::new();
    be32(&mut head, data.len() as u32);
    be32(&mut head, 0x0001_0000);
    section(b"PWV2", &head, data)
}

/// `PCOB` list-type constants.
pub const CUE_LIST_HOT: u32 = 1;
pub const CUE_LIST_MEMORY: u32 = 0;
/// `cue_type` values.
pub const CUE_TYPE_POINT: u8 = 1;
pub const CUE_TYPE_LOOP: u8 = 2;
/// `loop_time_ms` for point cues.
pub const NO_LOOP: u32 = 0xffff_ffff;

/// One 56-byte `PCPT` entry.
fn pcpt(c: &Cue) -> Vec<u8> {
    let mut head = Vec::new();
    be32(&mut head, c.hot_cue);
    be32(&mut head, c.status);
    be32(&mut head, 0x0001_0000); // constant in rb7.2 exports
    be16(&mut head, c.order_first);
    be16(&mut head, c.order_last);
    let mut content = Vec::with_capacity(28);
    content.push(c.cue_type);
    content.push(0); // unknown
    be16(&mut content, 0x03e8); // constant in rb7.2 exports
    be32(&mut content, c.time_ms);
    be32(&mut content, c.loop_time_ms);
    content.extend_from_slice(&[0u8; 16]);
    section(b"PCPT", &head, &content)
}

/// Classic cue list. `list_type`: [`CUE_LIST_HOT`] or [`CUE_LIST_MEMORY`].
/// Golden `memory_count`: `0xffff_ffff` everywhere except a non-empty
/// memory list, which writes 1.
fn pcob(list_type: u32, cues: &[Cue]) -> Vec<u8> {
    let mut head = Vec::new();
    be32(&mut head, list_type);
    be16(&mut head, 0); // unknown
    be16(&mut head, cues.len() as u16);
    let memory_count = if list_type == CUE_LIST_MEMORY && !cues.is_empty() {
        1
    } else {
        0xffff_ffff
    };
    be32(&mut head, memory_count);
    let mut content = Vec::new();
    for c in cues {
        content.extend_from_slice(&pcpt(c));
    }
    section(b"PCOB", &head, &content)
}

/// One `PCP2` entry (88 bytes + UTF-16BE comment).
fn pcp2_entry(c: &ExtendedCue) -> Vec<u8> {
    let units: Vec<u16> = c.comment.encode_utf16().collect();
    // Empty comments are written with len 0 and no trailing NUL (golden).
    let len_comment = if units.is_empty() {
        0
    } else {
        (units.len() + 1) * 2
    };
    let total = 44 + len_comment + 44;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"PCP2");
    be32(&mut out, 16); // head_size
    be32(&mut out, total as u32);
    be32(&mut out, c.hot_cue);
    out.push(c.cue_type);
    out.push(0); // unknown
    be16(&mut out, 0x03e8); // constant in rb7.2 exports
    be32(&mut out, c.time_ms);
    be32(&mut out, c.loop_time_ms);
    out.push(c.color_id);
    out.push(1); // constant in rb7.2 exports
    be16(&mut out, 0); // unknown
    be32(&mut out, 0); // unknown
    be16(&mut out, c.loop_numerator);
    be16(&mut out, c.loop_denominator);
    be32(&mut out, len_comment as u32);
    for u in &units {
        be16(&mut out, *u);
    }
    if !units.is_empty() {
        be16(&mut out, 0); // trailing NUL
    }
    out.push(c.hot_cue_color_index);
    out.push(c.hot_cue_color_rgb.0);
    out.push(c.hot_cue_color_rgb.1);
    out.push(c.hot_cue_color_rgb.2);
    out.extend_from_slice(&c.unknown_tail);
    debug_assert_eq!(out.len(), total);
    out
}

/// Extended cue list.
fn pco2(list_type: u32, cues: &[ExtendedCue]) -> Vec<u8> {
    let mut head = Vec::new();
    be32(&mut head, list_type);
    be16(&mut head, cues.len() as u16);
    be16(&mut head, 0); // unknown
    let mut content = Vec::new();
    for c in cues {
        content.extend_from_slice(&pcp2_entry(c));
    }
    section(b"PCO2", &head, &content)
}

/// Empty classic cue list (the `.EXT` file always writes these).
fn pcob_empty(list_type: u32) -> Vec<u8> {
    pcob(list_type, &[])
}

fn pwv3(data: &[u8]) -> Vec<u8> {
    let mut head = Vec::new();
    be32(&mut head, 1); // entry size
    be32(&mut head, data.len() as u32);
    be32(&mut head, 0x0096_0000);
    section(b"PWV3", &head, data)
}

fn pwv4(data: &[u8]) -> Vec<u8> {
    assert_eq!(
        data.len(),
        1200 * 6,
        "PWV4 is fixed at 1200 columns x 6 bytes"
    );
    let mut head = Vec::new();
    be32(&mut head, 6); // entry size
    be32(&mut head, 1200);
    be32(&mut head, 0);
    section(b"PWV4", &head, data)
}

/// `PQT2`, the extended beat grid: the first and last beat as `PQTZ` writes them, the beat
/// count, a checksum (the sum of every beat's number, tempo and time, as 32 bits), and one
/// 16-bit value per beat, its time's part below the millisecond in thousandths of a ms (the
/// `PQTZ` time is the whole milliseconds). Verified against 21 Rekordbox 7.2 files.
fn pqt2(beats: &[Beat], fractions: &[u16]) -> Vec<u8> {
    let (Some(first), Some(last)) = (beats.first(), beats.last()) else {
        return Vec::new();
    };
    let mut head = Vec::new();
    be32(&mut head, 0);
    be32(&mut head, 0x0100_0002);
    be32(&mut head, 0);
    for b in [first, last] {
        be16(&mut head, b.beat_number);
        be16(&mut head, b.tempo);
        be32(&mut head, b.time_ms);
    }
    be32(&mut head, beats.len() as u32);
    let checksum = beats.iter().fold(0u32, |s, b| {
        s.wrapping_add(u32::from(b.beat_number))
            .wrapping_add(u32::from(b.tempo))
            .wrapping_add(b.time_ms)
    });
    be32(&mut head, checksum);
    be32(&mut head, 0);
    be32(&mut head, 0);
    let mut content = Vec::with_capacity(beats.len() * 2);
    for i in 0..beats.len() {
        be16(&mut content, fractions.get(i).copied().unwrap_or(0));
    }
    section(b"PQT2", &head, &content)
}

/// `PVB2`, the FLAC seek index: 400 points of (sample, byte offset, samples in the frame).
fn pvb2(seek: &crate::rbusb::flac_seek::FlacSeek) -> Vec<u8> {
    let mut head = Vec::new();
    be32(&mut head, 0);
    head.extend_from_slice(&seek.total_samples.to_be_bytes());
    be32(&mut head, seek.points.len() as u32);
    be32(&mut head, 20); // entry size
    let mut content = Vec::with_capacity(seek.points.len() * 20);
    for p in &seek.points {
        content.extend_from_slice(&p.sample.to_be_bytes());
        content.extend_from_slice(&p.offset.to_be_bytes());
        be32(&mut content, p.frame_samples);
    }
    section(b"PVB2", &head, &content)
}

fn pwv6(data: &[u8]) -> Vec<u8> {
    assert_eq!(
        data.len(),
        1200 * 3,
        "PWV6 is fixed at 1200 columns x 3 bytes"
    );
    let mut head = Vec::new();
    be32(&mut head, 3); // entry size
    be32(&mut head, 1200);
    section(b"PWV6", &head, data)
}

fn pwv7(data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len() % 3, 0, "PWV7 entries are 3 bytes");
    let mut head = Vec::new();
    be32(&mut head, 3); // entry size
    be32(&mut head, (data.len() / 3) as u32);
    be32(&mut head, 0x0096_0000);
    section(b"PWV7", &head, data)
}

/// `PWVC`: three 16-bit numbers Rekordbox writes beside the 3-band waveforms (0x50, a value
/// that varies from track to track between 0xa4 and 0x111, and 0x1f4). Their meaning is not
/// published; the writer uses the middle of the range, which only the 3-band display
/// would use.
fn pwvc() -> Vec<u8> {
    let mut content = Vec::new();
    be16(&mut content, 0x0050);
    be16(&mut content, 0x00d6);
    be16(&mut content, 0x01f4);
    section(b"PWVC", &[0, 0], &content)
}

fn pwv5(data: &[u8]) -> Vec<u8> {
    assert_eq!(data.len() % 2, 0, "PWV5 entries are 2 bytes");
    let mut head = Vec::new();
    be32(&mut head, 2); // entry size
    be32(&mut head, (data.len() / 2) as u32);
    be32(&mut head, 0x0096_0305);
    section(b"PWV5", &head, data)
}

/// Assemble a PMAI file from sections.
fn pmai(sections: &[Vec<u8>]) -> Vec<u8> {
    const HEAD: [u8; 16] = [
        0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, //
        0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    let content_len: usize = sections.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(28 + content_len);
    out.extend_from_slice(b"PMAI");
    be32(&mut out, 28);
    be32(&mut out, (28 + content_len) as u32);
    out.extend_from_slice(&HEAD);
    for s in sections {
        out.extend_from_slice(s);
    }
    out
}

/// Everything needed to write a `.2EX` file (the CDJ-3000's 3-band waveforms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ex2Content {
    pub path: String,
    /// `(PWV6, PWV7)`: 1200 preview columns and 150 per second detail columns, 3 bytes each.
    pub waveforms: (Vec<u8>, Vec<u8>),
}

/// Write a complete `.2EX` analysis file: `PPTH`, `PWV7`, `PWV6`, `PWVC` (Rekordbox's order).
pub fn write_2ex(c: &Ex2Content) -> Vec<u8> {
    pmai(&[
        ppth(&c.path),
        pwv7(&c.waveforms.1),
        pwv6(&c.waveforms.0),
        pwvc(),
    ])
}

/// Write a complete `.DAT` analysis file.
pub fn write_dat(c: &DatContent) -> Vec<u8> {
    let mut sections = vec![ppth(&c.path), pvbr(&c.vbr), pqtz(&c.beats)];
    if let Some((w, w2)) = &c.waveforms {
        sections.push(pwav(w));
        sections.push(pwv2(w2));
    }
    sections.push(pcob(CUE_LIST_HOT, &c.hot_cues));
    sections.push(pcob(CUE_LIST_MEMORY, &c.memory_cues));
    pmai(&sections)
}

/// Write a complete `.EXT` analysis file.
/// One phrase-structure section entry: the section starting at `beat`
/// (1-based) with a mood-specific `kind` label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhraseEntry {
    pub beat: u16,
    pub kind: u16,
}

/// Rekordbox 6+ garbles the PSSI section on USB export: every byte after
/// len_entries is XORed with (mask[i % 19] + len_entries). Key documented
/// by the deep-symmetry reverse-engineering project and verified against
/// our own Rekordbox 7.2 golden fixtures (see tests/anlz_writer.rs).
const PSSI_MASK: [u8; 19] = [
    0xCB, 0xE1, 0xEE, 0xFA, 0xE5, 0xEE, 0xAD, 0xEE, 0xE9, 0xD2, 0xE9, 0xEB, 0xE1, 0xE9, 0xF3, 0xE8,
    0xE9, 0xF4, 0xE1,
];

fn pssi_mask(data: &mut [u8], len_entries: u16) {
    let add = (len_entries & 0xff) as u8;
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= PSSI_MASK[i % 19].wrapping_add(add);
    }
}

/// Build a `PSSI` phrase-structure section. `mood` selects the kind
/// vocabulary (1 high / 2 mid / 3 low); `end_beat` is the last grid beat.
/// Unknown fields ship as zeros — byte-identical to what Rekordbox 7.2
/// writes for the golden corpus.
pub fn pssi(entries: &[PhraseEntry], mood: u16, end_beat: u16, bank: u8) -> Vec<u8> {
    let mut plain = Vec::new();
    be16(&mut plain, mood);
    plain.extend_from_slice(&[0u8; 6]);
    be16(&mut plain, end_beat);
    // Unknown u16 = 0x0001 in every golden PSSI (all moods, all tracks).
    be16(&mut plain, 1);
    plain.push(bank);
    plain.push(0);
    for (i, e) in entries.iter().enumerate() {
        be16(&mut plain, i as u16 + 1);
        be16(&mut plain, e.beat);
        be16(&mut plain, e.kind);
        plain.extend_from_slice(&[0u8; 18]);
    }
    pssi_mask(&mut plain, entries.len() as u16);
    let mut head_rest = Vec::new();
    be32(&mut head_rest, 24); // entry size
    be16(&mut head_rest, entries.len() as u16);
    head_rest.extend_from_slice(&plain[..14]);
    section(b"PSSI", &head_rest, &plain[14..])
}

/// Parsed `PSSI` payload: (mood, end_beat, bank, entries as
/// (index, beat, kind)).
pub type ParsedPssi = (u16, u16, u8, Vec<(u16, u16, u16)>);

/// Parse a `PSSI` section (unmasking). Inverse of [`pssi`] plus the
/// unknown fields.
pub fn parse_pssi(sec: &[u8]) -> Result<ParsedPssi, RbError> {
    if sec.len() < 32 || &sec[0..4] != b"PSSI" {
        return Err(RbError::Parse("not a PSSI section".into()));
    }
    let len_entries = rd16(sec, 16);
    let mut plain: Vec<u8> = sec[18..].to_vec();
    pssi_mask(&mut plain, len_entries);
    if plain.len() < 14 {
        return Err(RbError::Parse("PSSI too short".into()));
    }
    let mood = u16::from_be_bytes([plain[0], plain[1]]);
    let end_beat = u16::from_be_bytes([plain[8], plain[9]]);
    let bank = plain[12];
    let mut entries = Vec::new();
    for k in 0..len_entries as usize {
        let o = 14 + k * 24;
        if o + 24 > plain.len() {
            return Err(RbError::Parse("PSSI entries truncated".into()));
        }
        entries.push((
            u16::from_be_bytes([plain[o], plain[o + 1]]),
            u16::from_be_bytes([plain[o + 2], plain[o + 3]]),
            u16::from_be_bytes([plain[o + 4], plain[o + 5]]),
        ));
    }
    Ok((mood, end_beat, bank, entries))
}

pub fn write_ext(c: &ExtContent) -> Vec<u8> {
    let mut sections = vec![ppth(&c.path)];
    if let Some((w3, _, _)) = &c.waveforms {
        sections.push(pwv3(w3));
    }
    sections.push(pcob_empty(CUE_LIST_HOT));
    sections.push(pcob_empty(CUE_LIST_MEMORY));
    sections.push(pco2(CUE_LIST_HOT, &c.hot_cues));
    sections.push(pco2(CUE_LIST_MEMORY, &c.memory_cues));
    if !c.beats.is_empty() {
        sections.push(pqt2(&c.beats, &c.beat_fractions));
    }
    if let Some((_, w4, w5)) = &c.waveforms {
        sections.push(pwv5(w5));
        sections.push(pwv4(w4));
    }
    if let Some(seek) = &c.flac_seek {
        sections.push(pvb2(seek));
    }
    if !c.phrases.is_empty() {
        // Last, matching the golden section order.
        sections.push(pssi(&c.phrases, 2, c.phrases_end_beat, 0));
    }
    pmai(&sections)
}

// The try_into().unwrap()s cannot fail (a 2/4-byte slice always converts);
// the slicing itself is what would panic on short input, so every parser
// bounds-checks offsets before calling these.
fn rd16(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes(d[o..o + 2].try_into().unwrap())
}
fn rd32(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(d[o..o + 4].try_into().unwrap())
}

/// Parse a full `PCOB` section into (list_type, entries). Inverse of the
/// writer; used by the round-trip tests and device health checks.
pub fn parse_pcob(sec: &[u8]) -> Result<(u32, Vec<Cue>), RbError> {
    if sec.len() < 24 || &sec[0..4] != b"PCOB" {
        return Err(RbError::Parse("not a PCOB section".into()));
    }
    let list_type = rd32(sec, 12);
    let len_cues = rd16(sec, 18) as usize;
    let mut cues = Vec::with_capacity(len_cues);
    let mut o = 24;
    for _ in 0..len_cues {
        // A PCPT entry's fixed fields reach o+40; anything shorter is a
        // truncated section (health checks parse foreign sticks, so
        // malformed input must error, not panic).
        if o + 40 > sec.len() {
            return Err(RbError::Parse("PCOB truncated".into()));
        }
        if &sec[o..o + 4] != b"PCPT" {
            return Err(RbError::Parse("PCOB entry is not a PCPT".into()));
        }
        // An entry shorter than its fixed fields would re-read the same
        // bytes len_cues times over.
        let total = rd32(sec, o + 8) as usize;
        if total < 40 {
            return Err(RbError::Parse("PCPT entry size too small".into()));
        }
        cues.push(Cue {
            hot_cue: rd32(sec, o + 12),
            status: rd32(sec, o + 16),
            order_first: rd16(sec, o + 24),
            order_last: rd16(sec, o + 26),
            cue_type: sec[o + 28],
            time_ms: rd32(sec, o + 32),
            loop_time_ms: rd32(sec, o + 36),
        });
        o += total;
    }
    Ok((list_type, cues))
}

/// Parse a full `PCO2` section into (list_type, entries). Inverse of the
/// writer, preserving the unknown tail bytes.
pub fn parse_pco2(sec: &[u8]) -> Result<(u32, Vec<ExtendedCue>), RbError> {
    if sec.len() < 20 || &sec[0..4] != b"PCO2" {
        return Err(RbError::Parse("not a PCO2 section".into()));
    }
    let list_type = rd32(sec, 12);
    let len_cues = rd16(sec, 16) as usize;
    let mut cues = Vec::with_capacity(len_cues);
    let mut o = 20;
    for _ in 0..len_cues {
        // Fixed fields reach o+44, then the comment and a 44-byte color +
        // tail block; bounds-check both before slicing (foreign-stick input
        // must error, not panic). A non-empty comment is at least one NUL
        // code unit (2 bytes).
        if o + 44 > sec.len() {
            return Err(RbError::Parse("PCO2 truncated".into()));
        }
        if &sec[o..o + 4] != b"PCP2" {
            return Err(RbError::Parse("PCO2 entry is not a PCP2".into()));
        }
        let total = rd32(sec, o + 8) as usize;
        if total < 44 {
            return Err(RbError::Parse("PCP2 entry size too small".into()));
        }
        let len_comment = rd32(sec, o + 40) as usize;
        if (len_comment == 1) || o + 44 + len_comment + 44 > sec.len() {
            return Err(RbError::Parse("PCP2 entry truncated".into()));
        }
        let comment = if len_comment == 0 {
            String::new()
        } else {
            let bytes = &sec[o + 44..o + 44 + len_comment - 2]; // drop NUL
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).map_err(|e| RbError::Parse(format!("PCP2 comment: {e}")))?
        };
        let co = o + 44 + len_comment;
        let mut unknown_tail = [0u8; 40];
        unknown_tail.copy_from_slice(&sec[co + 4..co + 44]);
        cues.push(ExtendedCue {
            hot_cue: rd32(sec, o + 12),
            cue_type: sec[o + 16],
            time_ms: rd32(sec, o + 20),
            loop_time_ms: rd32(sec, o + 24),
            color_id: sec[o + 28],
            loop_numerator: rd16(sec, o + 36),
            loop_denominator: rd16(sec, o + 38),
            comment,
            hot_cue_color_index: sec[co],
            hot_cue_color_rgb: (sec[co + 1], sec[co + 2], sec[co + 3]),
            unknown_tail,
        });
        o += total;
    }
    Ok((list_type, cues))
}

/// Parse a `PQTZ` section into its beats. Inverse of the writer.
pub fn parse_pqtz(sec: &[u8]) -> Result<Vec<Beat>, RbError> {
    if sec.len() < 24 || &sec[0..4] != b"PQTZ" {
        return Err(RbError::Parse("not a PQTZ section".into()));
    }
    let head = rd32(sec, 4) as usize;
    let count = rd32(sec, 20) as usize;
    let end = count
        .checked_mul(8)
        .and_then(|n| n.checked_add(head))
        .filter(|end| *end <= sec.len() && head >= 24)
        .ok_or_else(|| RbError::Parse("PQTZ entries truncated".into()))?;
    Ok(sec[head..end]
        .chunks_exact(8)
        .map(|c| Beat {
            beat_number: u16::from_be_bytes([c[0], c[1]]),
            tempo: u16::from_be_bytes([c[2], c[3]]),
            time_ms: u32::from_be_bytes([c[4], c[5], c[6], c[7]]),
        })
        .collect())
}

/// One `(magic, full section bytes)` pair from a PMAI file.
pub type Section = ([u8; 4], Vec<u8>);

/// Split a PMAI file into (magic, full section bytes) pairs. Test helper.
/// The entries of a PWAV/PWV3/PWV4/PWV5-style section: the bytes after its header, or `None`
/// when the header is shorter than its 12 fixed bytes or claims more than the section holds.
pub fn section_data(sec: &[u8]) -> Option<&[u8]> {
    let head = u32::from_be_bytes(sec.get(4..8)?.try_into().ok()?) as usize;
    (head >= 12 && head <= sec.len()).then(|| &sec[head..])
}

pub fn split_sections(data: &[u8]) -> Result<Vec<Section>, RbError> {
    if data.len() < 28 || &data[0..4] != b"PMAI" {
        return Err(RbError::Parse("not a PMAI file".into()));
    }
    let head = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
    let total = u32::from_be_bytes(data[8..12].try_into().unwrap()) as usize;
    let mut out = vec![];
    let mut o = head;
    while o < total.min(data.len()) {
        // Section framing must be intact: a header needs 12 bytes, and its
        // claimed size must stay in-file and be at least the header itself
        // (a zero size would loop forever). Truncated/corrupt device files
        // error instead of panicking.
        if o + 12 > data.len() {
            return Err(RbError::Parse("truncated section header".into()));
        }
        let magic: [u8; 4] = data[o..o + 4].try_into().unwrap();
        let sec_total = u32::from_be_bytes(data[o + 8..o + 12].try_into().unwrap()) as usize;
        if sec_total < 12 || o + sec_total > data.len() {
            return Err(RbError::Parse("section overruns file".into()));
        }
        out.push((magic, data[o..o + sec_total].to_vec()));
        o += sec_total;
    }
    Ok(out)
}

/// Proof harnesses (`cargo kani -p openanalysis-convert`, specs/requirements/parsers.md).
/// PRS-4: every byte of the section is free; only the entry count is held
/// to a few, which keeps the solver tractable while every bounds check in
/// the entry loop is still reached (a 48-byte section cannot hold a whole
/// entry, so each harness also walks the truncation paths).
#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(8)]
    fn pcob_never_panics() {
        let sec: [u8; 48] = kani::any();
        kani::assume(rd16(&sec, 18) <= 2);
        let _ = parse_pcob(&sec);
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn pco2_never_panics() {
        let sec: [u8; 48] = kani::any();
        kani::assume(rd16(&sec, 16) <= 2);
        let _ = parse_pco2(&sec);
    }

    #[kani::proof]
    #[kani::unwind(32)] // the unmask loop runs over every payload byte
    fn pssi_never_panics() {
        let sec: [u8; 48] = kani::any();
        kani::assume(rd16(&sec, 16) <= 2);
        let _ = parse_pssi(&sec);
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn split_sections_never_panics() {
        let data: [u8; 48] = kani::any();
        let _ = split_sections(&data);
    }
}
