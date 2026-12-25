//! The `openanalysis` binary. One binary, two layers (see ARCHITECTURE.md):
//! `validate` and `hash` come from the reference library (`crates/openanalysis`),
//! `convert` from the ecosystem tools (`tools/openanalysis-convert`).

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use openanalysis::{validate_bytes, validate_file, Layout};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "openanalysis",
    version,
    about = "An open format for DJ track analysis: beat grids, cues, key and more.",
    help_template = "{about-with-newline}\n{usage-heading} {usage}\n\n\
Reference library (the format itself):\n\
\x20 validate  Check documents against the JSON Schema and the spec's semantic rules\n\
\x20 hash      Print the tag-proof audio_sha256 of audio files\n\n\
Tools (built on the format, not part of it):\n\
\x20 convert   Convert a DJ library between an app's format and an openanalysis document\n\n\
\x20 help      Print this message or the help of the given subcommand(s)\n\n\
{all-args}"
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
    /// Convert a DJ library between an app's format and an openanalysis document.
    Convert {
        /// The app file, or a `.oa.json` document.
        input: PathBuf,
        /// Adapter for the input (needed unless it ends in `.oa.json`).
        #[arg(long)]
        from: Option<String>,
        /// Adapter for the output (needed unless -o ends in `.oa.json`).
        #[arg(long)]
        to: Option<String>,
        /// The only file written.
        #[arg(short, long)]
        output: PathBuf,
        /// Reuse track and collection ids from an earlier document.
        #[arg(long)]
        ids_from: Option<PathBuf>,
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

fn convert(o: openanalysis_convert::Options) -> ExitCode {
    let mut report = String::new();
    let result = openanalysis_convert::run(&o, &mut report);
    eprint!("{report}");
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let matches = <Cli as CommandFactory>::command()
        .mut_subcommand("convert", |c| {
            c.after_help(openanalysis_convert::adapters_help())
        })
        .get_matches();
    let Cli { command } = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let (files, layout, quiet) = match command {
        Command::Convert {
            input,
            from,
            to,
            output,
            ids_from,
        } => {
            return convert(openanalysis_convert::Options {
                input,
                from,
                to,
                output,
                ids_from,
                audio_dir: None,
            })
        }
        Command::Validate {
            files,
            layout,
            quiet,
        } => (files, layout, quiet),
        Command::Hash { files } => return hash(&files),
    };
    let mut failed = 0usize;
    for path in &files {
        // A file on disk is validated together with the files it points at (detail
        // waveforms); standard input has no directory to resolve them against.
        let report = if path == "-" {
            read(path).map(|bytes| validate_bytes(&bytes, layout.into()))
        } else {
            validate_file(std::path::Path::new(path), layout.into())
        };
        let report = match report {
            Ok(r) => r,
            Err(e) => {
                println!("FAIL {path}\n  cannot read file: {e}");
                failed += 1;
                continue;
            }
        };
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
