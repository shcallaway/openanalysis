//! The `openanalysis-analyze` program.

use clap::Parser;
use openanalysis_analyze::batch::{run, Batch, Status};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "openanalysis-analyze",
    version,
    about = "Listens to audio files and writes OpenAnalysis documents: tempo, beat grid, a preview waveform and a detail waveform file (a key too, with --key).",
    long_about = "Listens to audio files and writes OpenAnalysis documents: tempo, beat grid, a preview waveform and a detail waveform file (a key too, with --key).\n\nGive it one audio file or a folder. By default each audio file gets a sidecar next to it, `<file name>.oa.json`; with --library one library file is written instead. Existing documents are merged, never clobbered: ids, metadata, cues, extensions and every block written by a user or another app stay. Audio is only ever read. Sidecar mode also writes the detail waveform as `<audio file name>.oa.waveform` next to the audio.\n\nThe output depends on the audio and the version of this program alone, so the same folder gives the same bytes. Set SOURCE_DATE_EPOCH to make even the timestamps of a first run reproducible.\n\nExit code 0: nothing failed. 2: some files failed (see the report). 1: bad arguments."
)]
struct Cli {
    /// An audio file (MP3, FLAC, WAV, AIFF, MP4/M4A) or a folder of them.
    input: PathBuf,
    /// Write one library file here instead of a sidecar per audio file (for read-only
    /// folders or a quick look).
    #[arg(long, value_name = "FILE")]
    library: Option<PathBuf>,
    /// Write the per-file report (path, status, reason) here as JSON.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Worker threads (default: one per core).
    #[arg(long, value_name = "N")]
    jobs: Option<usize>,
    /// Analyse every file again, even ones already analysed by this version.
    #[arg(long)]
    force: bool,
    /// EXPERIMENTAL: also detect the musical key. Off by default: on a 2,270-track
    /// comparison it agrees with Rekordbox on only a quarter of tracks.
    #[arg(long)]
    key: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let batch = Batch {
        input: cli.input,
        library: cli.library,
        report: cli.report,
        jobs: cli.jobs,
        force: cli.force,
        key: cli.key,
    };
    match run(&batch) {
        Ok(outcome) => {
            for f in &outcome.files {
                if matches!(f.status, Status::Failed | Status::Skipped) {
                    eprintln!(
                        "{}: {} ({})",
                        match f.status {
                            Status::Failed => "failed",
                            _ => "skipped",
                        },
                        f.path,
                        f.reason.as_deref().unwrap_or("")
                    );
                }
            }
            eprintln!(
                "{} files: {} written, {} unchanged, {} skipped, {} failed",
                outcome.files.len(),
                outcome.count(Status::Written),
                outcome.count(Status::Unchanged),
                outcome.count(Status::Skipped),
                outcome.count(Status::Failed)
            );
            if outcome.count(Status::Failed) > 0 {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
    }
}
