//! The bitrate Rekordbox writes into a track row, from the audio file.
//!
//! What Rekordbox 7.2 writes, measured on its own export of the golden corpus: for MP3 the
//! bitrate of the first audio frame (the encoder's Xing/Info frame before it is skipped; a
//! constant-rate file gives its rate, 320, and a variable-rate one gives that first frame's,
//! not the average), for WAV and AIFF the PCM rate (1411 for 16-bit stereo at 44.1 kHz), and 0
//! for FLAC and AAC/ALAC in MP4.

use std::path::Path;

use lofty::file::{AudioFile, FileType};
use lofty::probe::Probe;

/// Layer III bitrates of MPEG-1, in kbit/s, by the header's 4-bit index.
const MPEG1_LAYER3: [u32; 15] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const SAMPLE_RATES: [u32; 3] = [44_100, 48_000, 32_000];

struct Frame {
    bitrate: u32,
    len: usize,
    /// The frame carries a Xing, Info or VBRI header instead of audio.
    is_info: bool,
}

/// The MPEG-1 Layer III frame whose header starts at `at`, if one does.
fn mp3_frame(data: &[u8], at: usize) -> Option<Frame> {
    let h = data.get(at..at + 4)?;
    // Sync, MPEG-1 (version bits 11), Layer III (layer bits 01); no CRC-ness matters here.
    if h[0] != 0xFF || h[1] & 0xFE != 0xFA {
        return None;
    }
    let bitrate = *MPEG1_LAYER3.get(usize::from(h[2] >> 4))?;
    let rate = *SAMPLE_RATES.get(usize::from((h[2] >> 2) & 3))?;
    if bitrate == 0 {
        return None;
    }
    let len = (144_000 * bitrate / rate) as usize + usize::from((h[2] >> 1) & 1);
    let body = data.get(at + 4..(at + 4 + 40).min(data.len()))?;
    let is_info = [&b"Xing"[..], b"Info", b"VBRI"]
        .iter()
        .any(|tag| body.windows(4).any(|w| w == *tag));
    Some(Frame {
        bitrate,
        len,
        is_info,
    })
}

/// Bitrate of the first audio frame of an MP3 file's bytes.
fn mp3_first_frame_bitrate(data: &[u8]) -> Option<u32> {
    let mut at = 0;
    if data.get(..3)? == b"ID3" {
        let s = data.get(6..10)?;
        at = 10
            + (usize::from(s[0] & 0x7F) << 21
                | usize::from(s[1] & 0x7F) << 14
                | usize::from(s[2] & 0x7F) << 7
                | usize::from(s[3] & 0x7F));
    }
    // Junk between the tag and the first frame is allowed; look a little way for the sync.
    let start = (at..at + 4096).find(|&i| mp3_frame(data, i).is_some())?;
    let first = mp3_frame(data, start)?;
    if !first.is_info {
        return Some(first.bitrate);
    }
    mp3_frame(data, start + first.len).map(|f| f.bitrate)
}

/// The bitrate for the track row, 0 (as `None`) where Rekordbox writes 0.
pub(super) fn read_bitrate(path: &Path) -> Option<u32> {
    let file_type = Probe::open(path)
        .ok()?
        .guess_file_type()
        .ok()?
        .file_type()?;
    match file_type {
        FileType::Mpeg => mp3_first_frame_bitrate(&std::fs::read(path).ok()?),
        FileType::Wav | FileType::Aiff => Probe::open(path)
            .ok()?
            .read()
            .ok()?
            .properties()
            .audio_bitrate(),
        _ => None,
    }
}
