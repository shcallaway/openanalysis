//! Converts DJ libraries between apps and openanalysis documents.
//!
//! One adapter per app format. An adapter has two functions: `read` turns the app's file
//! into a [`Document`], `write` turns a document back into the app's file. Everything else
//! (hashing, the timeline, the loss report, ids) lives here and is shared.

pub mod ids;
pub mod probe;
pub mod rekordbox;
pub mod report;
mod run;
pub mod serato;

pub use probe::{Ctx, FileInfo, HeaderCase};
pub use run::{run, Options};

use openanalysis::Document;
use std::path::Path;

/// Adapter names accepted by `--from` and `--to`.
pub const ADAPTERS: &[&str] = &["rekordbox-xml", "serato"];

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
}

pub trait Adapter {
    fn name(&self) -> &'static str;
    /// `input` is the app's file or folder.
    fn read(&self, input: &Path, ctx: &mut Ctx) -> Result<ReadOutcome, String>;
    fn write(&self, doc: &Document, output: &Path, ctx: &mut Ctx) -> Result<WriteOutcome, String>;
}

pub fn adapter(name: &str) -> Option<Box<dyn Adapter>> {
    match name {
        "rekordbox-xml" => Some(Box::new(rekordbox::RekordboxXml)),
        "serato" => Some(Box::new(serato::Serato)),
        _ => None,
    }
}
