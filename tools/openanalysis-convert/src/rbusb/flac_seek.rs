//! The FLAC seek index Rekordbox writes as `PVB2` into a FLAC track's `.EXT` file.
//!
//! 400 points, each the start of an encoded frame: the sample it starts on, its byte offset
//! counted from the first audio frame, and the number of samples it holds. Point `i` is the
//! last frame starting at or before sample `i * floor(total / 400)` (checked on 5 Rekordbox 7.2 files). The writer reads frame headers
//! only (the sync code, the frame or sample number, the block size and the header's CRC-8);
//! no audio is decoded.

/// How many points the index has (Rekordbox always writes this many).
pub const POINTS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeekPoint {
    pub sample: u64,
    pub offset: u64,
    pub frame_samples: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlacSeek {
    pub total_samples: u64,
    pub points: Vec<SeekPoint>,
}

fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// One frame header at `at`: `(position in the stream, samples in the frame)`. The position
/// is the frame number times the stream's block size for fixed-size streams, else the sample
/// number the header carries. `None` unless the sync code, the fields and the CRC-8 all fit.
fn frame_header(data: &[u8], at: usize, fixed_block: u64) -> Option<(u64, u32)> {
    let h = data.get(at..at + 4)?;
    if h[0] != 0xFF || h[1] & 0xFE != 0xF8 || h[3] & 1 != 0 {
        return None;
    }
    let variable = h[1] & 1 == 1;
    let (bs_code, sr_code) = (h[2] >> 4, h[2] & 0xF);
    // The frame or sample number, coded like UTF-8.
    let first = *data.get(at + 4)?;
    let (extra, mut num) = match first {
        0x00..=0x7F => (0, u64::from(first)),
        0xC0..=0xDF => (1, u64::from(first & 0x1F)),
        0xE0..=0xEF => (2, u64::from(first & 0x0F)),
        0xF0..=0xF7 => (3, u64::from(first & 0x07)),
        0xF8..=0xFB => (4, u64::from(first & 0x03)),
        0xFC..=0xFD => (5, u64::from(first & 0x01)),
        0xFE => (6, 0),
        _ => return None,
    };
    for i in 0..extra {
        let c = *data.get(at + 5 + i)?;
        if c & 0xC0 != 0x80 {
            return None;
        }
        num = (num << 6) | u64::from(c & 0x3F);
    }
    let mut p = at + 5 + extra;
    let samples = match bs_code {
        1 => 192,
        2..=5 => 576 << (bs_code - 2),
        6 => {
            p += 1;
            u32::from(*data.get(p - 1)?) + 1
        }
        7 => {
            p += 2;
            u32::from(u16::from_be_bytes([*data.get(p - 2)?, *data.get(p - 1)?])) + 1
        }
        8..=15 => 256 << (bs_code - 8),
        _ => return None,
    };
    p += match sr_code {
        12 => 1,
        13 | 14 => 2,
        15 => return None,
        _ => 0,
    };
    if *data.get(p)? != crc8(data.get(at..p)?) {
        return None;
    }
    Some((if variable { num } else { num * fixed_block }, samples))
}

/// The seek index of a FLAC file's bytes, or `None` when they are not FLAC or no frame
/// sequence can be followed from the first audio frame to the end.
pub fn seek_table(data: &[u8]) -> Option<FlacSeek> {
    if data.get(..4)? != b"fLaC" {
        return None;
    }
    let mut pos = 4usize;
    let (mut total, mut block) = (0u64, 0u64);
    loop {
        let h = data.get(pos..pos + 4)?;
        let len = (usize::from(h[1]) << 16) | (usize::from(h[2]) << 8) | usize::from(h[3]);
        let body = data.get(pos + 4..pos + 4 + len)?;
        if h[0] & 0x7F == 0 && body.len() >= 18 {
            block = u64::from(u16::from_be_bytes([body[0], body[1]]));
            total = (u64::from(body[13] & 0x0F) << 32)
                | u64::from(u32::from_be_bytes([body[14], body[15], body[16], body[17]]));
        }
        pos += 4 + len;
        if h[0] & 0x80 != 0 {
            break;
        }
    }
    if total == 0 || block == 0 {
        return None;
    }
    let first = pos;
    // Follow the frames: the next one starts at the next sync code whose header is valid
    // and whose position is the end of the previous one.
    let mut frames: Vec<(u64, u64, u32)> = Vec::new(); // (sample, offset, samples)
    let (s0, n0) = frame_header(data, first, block)?;
    frames.push((s0, 0, n0));
    let mut at = first + 1;
    while at + 6 < data.len() {
        let (s, _, n) = *frames.last()?;
        if data[at] == 0xFF && data[at + 1] & 0xFE == 0xF8 {
            if let Some((ns, nn)) = frame_header(data, at, block) {
                if ns == s + u64::from(n) {
                    frames.push((ns, (at - first) as u64, nn));
                }
            }
        }
        at += 1;
    }
    let (last_s, _, last_n) = *frames.last()?;
    if last_s + u64::from(last_n) != total {
        return None;
    }
    let points = (0..POINTS as u64)
        .map(|i| {
            let target = i * (total / POINTS as u64);
            let k = frames.partition_point(|f| f.0 <= target).saturating_sub(1);
            let (sample, offset, frame_samples) = frames[k];
            SeekPoint {
                sample,
                offset,
                frame_samples,
            }
        })
        .collect();
    Some(FlacSeek {
        total_samples: total,
        points,
    })
}
