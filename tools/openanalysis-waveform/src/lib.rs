//! Audio decoding and Pioneer waveform data, for the tools that write Rekordbox USB layouts.
//!
//! This is an ecosystem tool, not part of the protocol or the reference library: waveforms
//! are computed from audio, and the format has no say in how.
//!
//! - [`decode`]: reads an audio file into mono `f32` samples (or streams it in chunks).
//! - [`compute_waveforms`]: turns mono samples into the five Pioneer waveform variants
//!   (`PWAV`, `PWV2`, `PWV3`, `PWV4`, `PWV5`). Deterministic: the same samples give the
//!   same bytes.

mod waveform;
pub mod decode;

pub use waveform::{compute_waveforms, Waveforms};

/// What went wrong reading or decoding audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The file could not be opened or read.
    Io(String),
    /// The audio could not be decoded (probe, codec or packet failures).
    Decode(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(m) | Error::Decode(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}
