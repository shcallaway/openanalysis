//! `openanalysis-analyze`: listens to audio files and writes OpenAnalysis documents:
//! tempo, beat grid, key, a preview waveform and what the file's own tags say.
//!
//! This is an ecosystem tool (ARCHITECTURE.md, layer 3). The spec, the reference library,
//! the converters and the `openanalysis` program never analyse audio; this crate does.
//! Every value it writes says it came from this analyzer and which version.

pub mod analyze;
pub mod batch;
pub mod boundary;
pub mod decode;
pub mod doc;
mod dsp;
mod error;
pub mod grid;
pub mod key;
pub mod tags;
pub mod waveform;
mod yin;

pub use analyze::{analyze_file, AnalyzeOptions, FileAnalysis, Fingerprint, GridResult};
pub use dsp::AnalysisConfig;
pub use error::{Error, Result};
pub use grid::{detect_grid, estimate_tempo, estimate_tempo_hint, Grid};
pub use key::{detect_key, KeyEstimate};
pub use tags::{read_tags, FileTags};
