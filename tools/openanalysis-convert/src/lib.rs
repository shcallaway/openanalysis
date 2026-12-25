//! Converts DJ libraries between apps and openanalysis documents.
//!
//! One adapter per app format. An adapter has two functions: `read` turns the app's file
//! into a [`Document`], `write` turns a document back into the app's file. Everything else
//! (hashing, the timeline, the loss report, ids) lives here and is shared.

pub mod ids;
pub mod mixxx;
pub mod probe;
pub mod rbusb;
pub mod rekordbox;
pub mod report;
mod run;
pub mod serato;
pub mod traktor;
pub mod virtualdj;
pub mod waveform;

pub use probe::{Ctx, FileInfo, HeaderCase};
pub use run::{run, Options};

use openanalysis::Document;
use std::path::Path;

/// Adapter names accepted by `--from` and `--to`.
pub const ADAPTERS: &[&str] = &[
    "rekordbox-xml",
    "rekordbox-usb",
    "serato",
    "traktor-nml",
    "virtualdj",
    "mixxx",
];

/// Something the converter skipped or changed, and why.
#[derive(Debug, Clone)]
pub struct Note {
    pub what: String,
    pub why: String,
}

/// A document plus what reading it skipped.
pub struct ReadOutcome {
    pub doc: Document,
    /// Tracks in the input file.
    pub total: usize,
    /// Tracks left out (missing audio, unreadable audio).
    pub skipped: Vec<Note>,
    /// Values the spec rejects, dropped on read.
    pub issues: Vec<Note>,
}

pub struct WriteOutcome {
    /// Indexes into `doc.tracks` of the tracks written, in file order.
    pub written: Vec<usize>,
    pub skipped: Vec<Note>,
    /// Tracks written, but only approximately, because the app's format cannot hold the
    /// data exactly (for example a variable-tempo grid in a single-tempo format).
    pub approximated: Vec<Note>,
}

pub trait Adapter {
    fn name(&self) -> &'static str;
    /// The `ext` key this adapter keeps the app's own data under: `dev.openanalysis.` plus
    /// the app name (the part of the adapter name before the first `-`).
    fn ext_key(&self) -> String {
        let app = self.name().split('-').next().unwrap_or("");
        format!("dev.openanalysis.{app}")
    }
    /// `input` is the app's file or folder.
    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String>;
    fn write(&self, doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String>;
}

/// `--help` text listing the adapters.
pub fn adapters_help() -> String {
    format!("Adapters: {}", ADAPTERS.join(", "))
}

pub fn adapter(name: &str) -> Option<Box<dyn Adapter>> {
    match name {
        "rekordbox-xml" => Some(Box::new(rekordbox::RekordboxXml)),
        "rekordbox-usb" => Some(Box::new(rbusb::RekordboxUsb)),
        "serato" => Some(Box::new(serato::Serato)),
        "traktor-nml" => Some(Box::new(traktor::TraktorNml)),
        "virtualdj" => Some(Box::new(virtualdj::VirtualDj)),
        "mixxx" => Some(Box::new(mixxx::Mixxx)),
        _ => None,
    }
}
