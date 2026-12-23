//! Serato's binary payloads: the same bytes sit in every container, in a different wrapper.
//! Sources: Holzhaus/serato-tags docs. Reverse-engineered, so every layout here is checked
//! by the write-then-read-back comparison, not trusted.

use base64::engine::{general_purpose::GeneralPurposeConfig, DecodePaddingMode, GeneralPurpose};
use base64::{alphabet, Engine};

const B64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

pub fn b64_encode(data: &[u8]) -> String {
    B64.encode(data)
}

pub fn b64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut t: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\0' && *c != '=')
        .collect();
    // Serato sometimes writes a string one character past a multiple of four.
    if t.len() % 4 == 1 {
        t.push('A');
    }
    B64.decode(t).map_err(|e| format!("bad base64: {e}"))
}

/// Base64 with a line feed after every 72 characters (`Serato Markers2`, `markers`).
pub fn wrap72(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 72);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && i % 72 == 0 {
            out.push('\n');
        }
        out.push(c);
    }
    out
}

// ---- Markers2 -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub index: u8,
    pub ms: u32,
    pub rgb: [u8; 3],
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loop {
    pub index: u8,
    pub start: u32,
    pub end: u32,
    pub rgb: [u8; 3],
    pub locked: bool,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Markers2 {
    pub cues: Vec<Cue>,
    pub loops: Vec<Loop>,
    pub color: Option<[u8; 3]>,
    pub bpm_lock: Option<bool>,
    /// `FLIP` and unknown entries, kept whole: (type, data).
    pub other: Vec<(String, Vec<u8>)>,
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// `raw` is the tag's data: `01 01`, then base64 of `01 01` + entries + `00`.
pub fn parse_markers2(raw: &[u8]) -> Result<Markers2, String> {
    if raw.len() < 2 || raw[..2] != [1, 1] {
        return Err("Markers2: missing 01 01 header".into());
    }
    let text = String::from_utf8_lossy(&raw[2..]).into_owned();
    let inner = b64_decode(&text)?;
    if inner.len() < 2 || inner[..2] != [1, 1] {
        return Err("Markers2: missing inner 01 01 header".into());
    }
    let mut m = Markers2::default();
    let mut p = 2;
    while p < inner.len() && inner[p] != 0 {
        let nul = inner[p..]
            .iter()
            .position(|&c| c == 0)
            .ok_or("Markers2: unterminated entry type")?;
        let kind = String::from_utf8_lossy(&inner[p..p + nul]).into_owned();
        p += nul + 1;
        if p + 4 > inner.len() {
            return Err("Markers2: truncated entry length".into());
        }
        let len = be32(&inner[p..]) as usize;
        p += 4;
        let d = inner
            .get(p..p + len)
            .ok_or_else(|| format!("Markers2: {kind} entry runs past the end"))?;
        p += len;
        match kind.as_str() {
            "CUE" if d.len() >= 13 => m.cues.push(Cue {
                index: d[1],
                ms: be32(&d[2..]),
                rgb: [d[7], d[8], d[9]],
                name: cstr(&d[12..]),
            }),
            "LOOP" if d.len() >= 21 => m.loops.push(Loop {
                index: d[1],
                start: be32(&d[2..]),
                end: be32(&d[6..]),
                rgb: [d[15], d[16], d[17]],
                locked: d[19] != 0,
                name: cstr(&d[20..]),
            }),
            "COLOR" if d.len() >= 4 => m.color = Some([d[1], d[2], d[3]]),
            "BPMLOCK" if !d.is_empty() => m.bpm_lock = Some(d[0] != 0),
            _ => m.other.push((kind, d.to_vec())),
        }
    }
    Ok(m)
}

fn entry(out: &mut Vec<u8>, kind: &str, data: &[u8]) {
    out.extend_from_slice(kind.as_bytes());
    out.push(0);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

pub fn encode_markers2(m: &Markers2) -> Vec<u8> {
    let mut inner = vec![1u8, 1];
    for c in &m.cues {
        let mut d = vec![0, c.index];
        d.extend_from_slice(&c.ms.to_be_bytes());
        d.push(0);
        d.extend_from_slice(&c.rgb);
        d.extend_from_slice(&[0, 0]);
        d.extend_from_slice(c.name.as_bytes());
        d.push(0);
        entry(&mut inner, "CUE", &d);
    }
    for l in &m.loops {
        let mut d = vec![0, l.index];
        d.extend_from_slice(&l.start.to_be_bytes());
        d.extend_from_slice(&l.end.to_be_bytes());
        d.extend_from_slice(&[0xff; 4]);
        d.push(0);
        d.extend_from_slice(&l.rgb);
        d.push(0);
        d.push(l.locked as u8);
        d.extend_from_slice(l.name.as_bytes());
        d.push(0);
        entry(&mut inner, "LOOP", &d);
    }
    if let Some(c) = m.color {
        entry(&mut inner, "COLOR", &[0, c[0], c[1], c[2]]);
    }
    if let Some(b) = m.bpm_lock {
        entry(&mut inner, "BPMLOCK", &[b as u8]);
    }
    for (k, d) in &m.other {
        entry(&mut inner, k, d);
    }
    inner.push(0);
    let mut out = vec![1u8, 1];
    out.extend_from_slice(wrap72(&b64_encode(&inner)).as_bytes());
    out
}

// ---- Markers_ (the older fixed table: first 5 cues, 9 loops) ----------------------------

/// Three plaintext bytes to Serato's 4-byte 7-bit spread.
fn s32_enc(v: u32) -> [u8; 4] {
    let (a, b, c) = ((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let z = c & 0x7f;
    let y = ((c >> 7) | (b << 1)) & 0x7f;
    let x = ((b >> 6) | (a << 2)) & 0x7f;
    let w = a >> 5;
    [w, x, y, z]
}

fn s32_dec(b: &[u8]) -> u32 {
    let (w, x, y, z) = (b[0], b[1], b[2], b[3]);
    let c = (z & 0x7f) | ((y & 0x01) << 7);
    let bb = ((y & 0x7f) >> 1) | ((x & 0x03) << 6);
    let a = ((x & 0x7f) >> 2) | ((w & 0x07) << 5);
    (a as u32) << 16 | (bb as u32) << 8 | c as u32
}

pub const MARKERS_CUES: usize = 5;
pub const MARKERS_LOOPS: usize = 9;

/// Builds `Serato Markers_` from the first 5 cues (pads 0-4) and 9 loops.
pub fn encode_markers_(m: &Markers2) -> Vec<u8> {
    let mut out = vec![2u8, 5];
    out.extend_from_slice(&((MARKERS_CUES + MARKERS_LOOPS) as u32).to_be_bytes());
    let unset = |out: &mut Vec<u8>| {
        out.extend_from_slice(&[0x7f; 5]);
    };
    let rgb = |c: [u8; 3]| s32_enc((c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32);
    for i in 0..MARKERS_CUES {
        match m.cues.iter().find(|c| c.index as usize == i) {
            Some(c) => {
                out.push(0);
                out.extend_from_slice(&s32_enc(c.ms.min(0xff_ffff)));
                unset(&mut out);
                out.extend_from_slice(&[0, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f]);
                out.extend_from_slice(&rgb(c.rgb));
                out.extend_from_slice(&[1, 0]);
            }
            None => {
                unset(&mut out);
                unset(&mut out);
                out.extend_from_slice(&[0, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f]);
                out.extend_from_slice(&[0, 0, 0, 0, 1, 0]);
            }
        }
    }
    for i in 0..MARKERS_LOOPS {
        match m.loops.iter().find(|l| l.index as usize == i) {
            Some(l) => {
                out.push(0);
                out.extend_from_slice(&s32_enc(l.start.min(0xff_ffff)));
                out.push(0);
                out.extend_from_slice(&s32_enc(l.end.min(0xff_ffff)));
                out.extend_from_slice(&[0, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f]);
                out.extend_from_slice(&rgb(l.rgb));
                out.extend_from_slice(&[3, l.locked as u8]);
            }
            None => {
                unset(&mut out);
                unset(&mut out);
                out.extend_from_slice(&[0, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f]);
                out.extend_from_slice(&[0, 0, 0, 0, 3, 0]);
            }
        }
    }
    let c = m.color.unwrap_or([0xff, 0xff, 0xff]);
    out.extend_from_slice(&rgb(c));
    out
}

/// Reads `Serato Markers_` (used only when `Markers2` is missing). Names are not stored.
pub fn parse_markers_(raw: &[u8]) -> Result<Markers2, String> {
    if raw.len() < 6 || raw[..2] != [2, 5] {
        return Err("Markers_: missing 02 05 header".into());
    }
    let n = be32(&raw[2..]) as usize;
    let mut m = Markers2::default();
    for k in 0..n {
        let e = raw
            .get(6 + 22 * k..6 + 22 * (k + 1))
            .ok_or("Markers_: truncated entry")?;
        let start_set = e[0] == 0;
        let end_set = e[5] == 0;
        let col = s32_dec(&e[16..20]);
        let rgb = [(col >> 16) as u8, (col >> 8) as u8, col as u8];
        match e[20] {
            1 if start_set && k < MARKERS_CUES => {
                m.cues.push(Cue {
                    index: k as u8,
                    ms: s32_dec(&e[1..5]),
                    rgb,
                    name: String::new(),
                });
            }
            3 if start_set && end_set && k >= MARKERS_CUES => {
                m.loops.push(Loop {
                    index: (k - MARKERS_CUES) as u8,
                    start: s32_dec(&e[1..5]),
                    end: s32_dec(&e[6..10]),
                    rgb,
                    locked: e[21] != 0,
                    name: String::new(),
                });
            }
            _ => {}
        }
    }
    Ok(m)
}

// ---- BeatGrid -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct BeatGrid {
    /// (position in seconds, beats to the next marker) for every marker but the last.
    pub inner: Vec<(f32, u32)>,
    /// The last marker: position in seconds and BPM.
    pub last: Option<(f32, f32)>,
}

pub fn parse_beatgrid(raw: &[u8]) -> Result<BeatGrid, String> {
    if raw.len() < 6 {
        return Err("BeatGrid: too short".into());
    }
    let n = be32(&raw[2..]) as usize;
    let mut g = BeatGrid {
        inner: vec![],
        last: None,
    };
    for k in 0..n {
        let e = raw
            .get(6 + 8 * k..6 + 8 * (k + 1))
            .ok_or("BeatGrid: truncated marker")?;
        let pos = f32::from_bits(be32(e));
        if k + 1 == n {
            g.last = Some((pos, f32::from_bits(be32(&e[4..]))));
        } else {
            g.inner.push((pos, be32(&e[4..])));
        }
    }
    Ok(g)
}

pub fn encode_beatgrid(g: &BeatGrid) -> Vec<u8> {
    let mut out = vec![1u8, 0];
    let n = g.inner.len() + g.last.is_some() as usize;
    out.extend_from_slice(&(n as u32).to_be_bytes());
    for (p, b) in &g.inner {
        out.extend_from_slice(&p.to_bits().to_be_bytes());
        out.extend_from_slice(&b.to_be_bytes());
    }
    if let Some((p, bpm)) = g.last {
        out.extend_from_slice(&p.to_bits().to_be_bytes());
        out.extend_from_slice(&bpm.to_bits().to_be_bytes());
    }
    out.push(0);
    out
}

// ---- Autotags and Analysis ------------------------------------------------------------

/// (bpm, auto gain, gain) as the text Serato wrote.
pub fn parse_autotags(raw: &[u8]) -> Option<(String, String, String)> {
    let mut parts = raw.get(2..)?.split(|&b| b == 0);
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    let s = |x: &[u8]| String::from_utf8_lossy(x).into_owned();
    Some((s(a), s(b), s(c)))
}

pub fn parse_analysis(raw: &[u8]) -> Option<String> {
    (raw.len() >= 2).then(|| format!("{}.{}", raw[0], raw[1]))
}

pub fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

pub fn unhex(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}
