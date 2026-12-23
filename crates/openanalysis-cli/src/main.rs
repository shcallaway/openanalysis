//! `openanalysis validate <file...>` and `openanalysis hash <audio...>`

use clap::{Parser, Subcommand, ValueEnum};
use openanalysis::{validate_bytes, Layout};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "openanalysis",
    version,
    about = "An open format for DJ track analysis: beat grids, cues, key and more."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check documents against the JSON Schema and the semantic rules of the spec.
    Validate {
        /// Documents to check (`-` reads standard input). Plain JSON or gzip (detected by magic bytes).
        #[arg(required = true)]
        files: Vec<String>,
        /// Layout to validate against.
        #[arg(long, value_enum, default_value = "auto")]
        layout: LayoutArg,
        /// Print only failures.
        #[arg(short, long)]
        quiet: bool,
    },
    /// Print the tag-proof `audio_sha256` of audio files as `<hash>  <path>`.
    Hash {
        /// MP3, FLAC, WAV, AIFF or MP4/M4A files.
        #[arg(required = true)]
        files: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum LayoutArg {
    Auto,
    Sidecar,
    Library,
}

impl From<LayoutArg> for Layout {
    fn from(l: LayoutArg) -> Self {
        match l {
            LayoutArg::Auto => Layout::Auto,
            LayoutArg::Sidecar => Layout::Sidecar,
            LayoutArg::Library => Layout::Library,
        }
    }
}

fn read(path: &str) -> std::io::Result<Vec<u8>> {
    if path == "-" {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut buf)?;
        Ok(buf)
    } else {
        std::fs::read(path)
    }
}

fn hash(files: &[String]) -> ExitCode {
    let mut failed = 0usize;
    for path in files {
        match openanalysis::hash::audio_sha256(path) {
            Ok(h) => println!("{h}  {path}"),
            Err(e) => {
                eprintln!("error: {path}: {e}");
                failed += 1;
            }
        }
    }
    if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn main() -> ExitCode {
    let Cli { command } = Cli::parse();
    let (files, layout, quiet) = match command {
        Command::Validate {
            files,
            layout,
            quiet,
        } => (files, layout, quiet),
        Command::Hash { files } => return hash(&files),
    };
    let mut failed = 0usize;
    for path in &files {
        let bytes = match read(path) {
            Ok(t) => t,
            Err(e) => {
                println!("FAIL {path}\n  cannot read file: {e}");
                failed += 1;
                continue;
            }
        };
        let report = validate_bytes(&bytes, layout.into());
        if report.is_valid() {
            if !quiet {
                println!("OK   {path}");
            }
        } else {
            failed += 1;
            println!("FAIL {path}");
            for e in &report.errors {
                println!("  error: {e}");
            }
        }
        for w in &report.warnings {
            println!("  warning: {w}");
        }
    }
    if failed > 0 {
        println!("{failed} of {} file(s) failed", files.len());
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
