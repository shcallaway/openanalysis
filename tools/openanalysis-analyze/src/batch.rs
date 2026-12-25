//! File and folder mode: discover audio, analyse in parallel, merge into existing
//! documents, write atomically, report per file.

use crate::analyze::{analyze_file, AnalyzeOptions};
use crate::decode::{AudioStream, TrackSelect};
use crate::doc;
use openanalysis::{validate_str, Document, Layout, Track};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Extensions of the containers the analyzer decodes.
const AUDIO_EXTENSIONS: [&str; 10] = [
    "mp3", "flac", "wav", "wave", "aif", "aiff", "aifc", "m4a", "mp4", "m4b",
];
/// Audio types this program cannot decode: listed as skipped, never an error.
const UNSUPPORTED_AUDIO: [&str; 9] = [
    "ogg", "oga", "opus", "wma", "aac", "ape", "wv", "mpc", "m4p",
];
/// Files longer than this run one at a time (a full-track mono decode is about 10 MB per
/// audio minute).
const HEAVY_SECONDS: f64 = 30.0 * 60.0;
/// Header-less fallback for the same rule, by file size.
const HEAVY_BYTES: u64 = 200 * 1024 * 1024;

/// What one run does.
#[derive(Debug, Clone, Default)]
pub struct Batch {
    /// An audio file or a folder.
    pub input: PathBuf,
    /// Write one library file instead of a sidecar per audio file.
    pub library: Option<PathBuf>,
    /// Write the per-file report here.
    pub report: Option<PathBuf>,
    /// Worker threads (default: one per core).
    pub jobs: Option<usize>,
    /// Re-analyse even files the incremental skip would leave alone.
    pub force: bool,
    /// Also detect the key (experimental, off by default).
    pub key: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Analysed and written (or, in library mode, analysed into the library).
    Written,
    /// Already current: nothing to do.
    Unchanged,
    /// Left alone on purpose, with the reason.
    Skipped,
    /// Could not be decoded or analysed.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileReport {
    pub path: String,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The outcome of a run: one entry per audio file, sorted by path.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub files: Vec<FileReport>,
}

impl Outcome {
    pub fn count(&self, status: Status) -> usize {
        self.files.iter().filter(|f| f.status == status).count()
    }
}

struct Job {
    rel: String,
    abs: PathBuf,
    /// Not decodable here: reported as skipped, never opened.
    unsupported: bool,
}

/// Run the batch.
pub fn run(batch: &Batch) -> Result<Outcome, String> {
    let (root, jobs) = discover(&batch.input)?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(batch.jobs.unwrap_or(0))
        .build()
        .map_err(|e| e.to_string())?;

    let mut existing: HashMap<String, Track> = HashMap::new();
    let mut leftovers: Vec<Track> = Vec::new();
    let partial_path = batch.library.as_ref().map(|l| partial_of(l));
    if let Some(library) = &batch.library {
        if library.exists() {
            let text = fs::read_to_string(library)
                .map_err(|e| format!("cannot read {}: {e}", library.display()))?;
            let report = validate_str(&text, Layout::Library);
            if !report.is_valid() {
                let first = report
                    .errors
                    .first()
                    .map(|e| e.to_string())
                    .unwrap_or_default();
                return Err(format!(
                    "{} is not a valid library, so it is left alone: {first}",
                    library.display()
                ));
            }
            let document: Document = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            for track in document.tracks {
                match track.identity.path_hints.as_ref().and_then(|h| h.first()) {
                    Some(hint) => {
                        existing.insert(hint.clone(), track);
                    }
                    None => leftovers.push(track),
                }
            }
        }
        if let Some(partial) = partial_path.as_ref().filter(|p| p.exists()) {
            for line in fs::read_to_string(partial).unwrap_or_default().lines() {
                if let Ok(track) = serde_json::from_str::<Track>(line) {
                    if let Some(hint) = track.identity.path_hints.as_ref().and_then(|h| h.first()) {
                        existing.insert(hint.clone(), track);
                    }
                }
            }
        }
    }

    let partial_writer = match &partial_path {
        Some(p) => Some(Mutex::new(
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .map_err(|e| format!("cannot write {}: {e}", p.display()))?,
        )),
        None => None,
    };

    let total = jobs.len();
    let done = AtomicUsize::new(0);
    let (heavy, normal): (Vec<&Job>, Vec<&Job>) = jobs
        .iter()
        .partition(|j| !j.unsupported && is_heavy(&j.abs));
    let ctx = Context {
        batch,
        existing: &existing,
        partial: partial_writer.as_ref(),
    };
    let progress = |report: &FileReport| {
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if n % 100 == 0 || n == total {
            eprintln!("{n}/{total} files ({})", report.path);
        }
    };
    let mut results: Vec<(String, FileReport, Option<Track>)> = pool.install(|| {
        normal
            .par_iter()
            .map(|job| {
                let r = guarded(job, &ctx);
                progress(&r.1);
                r
            })
            .collect()
    });
    for job in heavy {
        let r = pool.install(|| guarded(job, &ctx));
        progress(&r.1);
        results.push(r);
    }
    results.sort_by(|a, b| a.0.cmp(&b.0));

    if let Some(library) = &batch.library {
        let mut tracks: Vec<Track> = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for (rel, _, track) in &results {
            if let Some(t) = track {
                tracks.push(t.clone());
                seen.push(rel);
            }
        }
        // Entries for files not in this folder stay, after the folder's own.
        let mut rest: Vec<Track> = existing
            .iter()
            .filter(|(hint, _)| !results.iter().any(|(rel, _, _)| rel == *hint))
            .map(|(_, t)| t.clone())
            .chain(leftovers)
            .collect();
        rest.sort_by(|a, b| a.id.cmp(&b.id));
        tracks.extend(rest);
        let document = doc::new_document(tracks);
        let text = to_text(&document)?;
        let report = validate_str(&text, Layout::Library);
        if !report.is_valid() {
            let first = report
                .errors
                .first()
                .map(|e| e.to_string())
                .unwrap_or_default();
            return Err(format!("internal error: the library is not valid: {first}"));
        }
        write_atomic(library, text.as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", library.display()))?;
        if let Some(p) = &partial_path {
            let _ = fs::remove_file(p);
        }
    }
    let _ = root;
    let outcome = Outcome {
        files: results.into_iter().map(|(_, r, _)| r).collect(),
    };
    if let Some(report) = &batch.report {
        let text = serde_json::to_string_pretty(&outcome).map_err(|e| e.to_string())? + "\n";
        write_atomic(report, text.as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", report.display()))?;
    }
    Ok(outcome)
}

struct Context<'a> {
    batch: &'a Batch,
    existing: &'a HashMap<String, Track>,
    partial: Option<&'a Mutex<fs::File>>,
}

fn partial_of(library: &Path) -> PathBuf {
    let mut name = library.as_os_str().to_owned();
    name.push(".partial");
    PathBuf::from(name)
}

fn sidecar_of(audio: &Path) -> PathBuf {
    let mut name = audio.as_os_str().to_owned();
    name.push(".oa.json");
    PathBuf::from(name)
}

fn to_text(document: &Document) -> Result<String, String> {
    serde_json::to_string_pretty(document)
        .map(|t| t + "\n")
        .map_err(|e| e.to_string())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Audio files under `input`, sorted by relative path (hidden files skipped: macOS
/// AppleDouble `._name` files carry the audio's extension and are not audio).
fn discover(input: &Path) -> Result<(PathBuf, Vec<Job>), String> {
    let meta = fs::metadata(input).map_err(|e| format!("cannot read {}: {e}", input.display()))?;
    if meta.is_file() {
        let root = input.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = input
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Ok((
            root,
            vec![Job {
                rel: name,
                abs: input.to_path_buf(),
                unsupported: false,
            }],
        ));
    }
    let mut jobs = Vec::new();
    let mut stack = vec![input.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                let unsupported = UNSUPPORTED_AUDIO.contains(&ext.as_str());
                if !unsupported && !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
                    continue;
                }
                let rel = path
                    .strip_prefix(input)
                    .unwrap_or(&path)
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                jobs.push(Job {
                    rel,
                    abs: path,
                    unsupported,
                });
            }
        }
    }
    jobs.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((input.to_path_buf(), jobs))
}

fn is_heavy(path: &Path) -> bool {
    if let Ok(stream) = AudioStream::open(path, TrackSelect::Default) {
        let info = stream.info();
        if let (Some(frames), Some(rate)) = (info.n_frames, info.sample_rate) {
            return frames as f64 / f64::from(rate) > HEAVY_SECONDS;
        }
    }
    fs::metadata(path).is_ok_and(|m| m.len() > HEAVY_BYTES)
}

/// One file, with a panic turned into a failed entry (no crash takes a batch down).
fn guarded(job: &Job, ctx: &Context<'_>) -> (String, FileReport, Option<Track>) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process(job, ctx)));
    match result {
        Ok(r) => r,
        Err(_) => (
            job.rel.clone(),
            FileReport {
                path: job.rel.clone(),
                status: Status::Failed,
                reason: Some("analysis panicked".into()),
            },
            None,
        ),
    }
}

fn report(job: &Job, status: Status, reason: Option<String>) -> FileReport {
    FileReport {
        path: job.rel.clone(),
        status,
        reason,
    }
}

fn process(job: &Job, ctx: &Context<'_>) -> (String, FileReport, Option<Track>) {
    let rel = job.rel.clone();
    if job.unsupported {
        return (
            rel,
            report(job, Status::Skipped, Some("unsupported type".into())),
            None,
        );
    }
    let library_mode = ctx.batch.library.is_some();
    let done = |status, reason, track| (rel.clone(), report(job, status, reason), track);

    let mut identity = match doc::identity_of(&job.abs) {
        Ok(i) => i,
        Err(e) => return done(Status::Failed, Some(format!("cannot read file: {e}")), None),
    };

    // The existing track and, in sidecar mode, its exact bytes.
    let sidecar = sidecar_of(&job.abs);
    let mut old_bytes: Option<String> = None;
    let old: Option<Track> = if library_mode {
        ctx.existing.get(&job.rel).cloned()
    } else if sidecar.exists() {
        let text = match fs::read_to_string(&sidecar) {
            Ok(t) => t,
            Err(e) => {
                return done(
                    Status::Skipped,
                    Some(format!("existing sidecar cannot be read: {e}")),
                    None,
                )
            }
        };
        let validation = validate_str(&text, Layout::Sidecar);
        if !validation.is_valid() {
            let first = validation
                .errors
                .first()
                .map(|e| e.to_string())
                .unwrap_or_default();
            return done(
                Status::Skipped,
                Some(format!(
                    "existing sidecar is not valid, left alone: {first}"
                )),
                None,
            );
        }
        match serde_json::from_str::<Document>(&text) {
            Ok(mut d) if d.tracks.len() == 1 => {
                old_bytes = Some(text);
                d.tracks.pop()
            }
            _ => {
                return done(
                    Status::Skipped,
                    Some("existing sidecar could not be read, left alone".into()),
                    None,
                )
            }
        }
    } else {
        None
    };

    if library_mode {
        identity.path_hints = Some(vec![job.rel.clone()]);
    }
    if !ctx.batch.force {
        if let Some(track) = old
            .as_ref()
            .filter(|t| doc::is_current(t, &identity, ctx.batch.key))
        {
            return done(Status::Unchanged, None, Some(track.clone()));
        }
    }

    let measured = match analyze_file(
        &job.abs,
        &AnalyzeOptions {
            skip_key: !ctx.batch.key,
            ..AnalyzeOptions::default()
        },
    ) {
        Ok(m) => m,
        Err(e) => return done(Status::Failed, Some(e.to_string()), None),
    };
    let id = old
        .as_ref()
        .map(|t| t.id.clone())
        .unwrap_or_else(|| doc::mint_id(&job.rel, &identity));
    let hint = library_mode.then_some(job.rel.as_str());
    // Sidecar mode keeps the detail waveform in `<audio file name>.oa.waveform` beside the audio.
    let detail_name = (!library_mode)
        .then(|| {
            job.abs
                .file_name()
                .map(|n| format!("{}.oa.waveform", n.to_string_lossy()))
        })
        .flatten();
    let track = doc::build_track(
        id,
        identity,
        &measured,
        old.as_ref(),
        hint,
        detail_name.as_deref(),
    );

    if library_mode {
        if let Some(partial) = ctx.partial {
            if let (Ok(line), Ok(mut f)) = (serde_json::to_string(&track), partial.lock()) {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
        let status = if old.as_ref().is_some_and(|o| same_json(o, &track)) {
            Status::Unchanged
        } else {
            Status::Written
        };
        return done(status, None, Some(track));
    }

    if let (Some(name), Some(block)) = (
        detail_name.as_deref(),
        track
            .analysis
            .as_ref()
            .and_then(|a| a.waveform_detail.as_ref()),
    ) {
        if block.path == name
            && block
                .source
                .as_ref()
                .is_some_and(|s| s.app.as_deref() == Some(doc::APP))
        {
            let path = job.abs.with_file_name(name);
            if fs::read(&path).ok().as_deref() != Some(measured.detail.as_slice()) {
                if let Err(e) = write_atomic(&path, &measured.detail) {
                    return done(
                        Status::Failed,
                        Some(format!("cannot write waveform file: {e}")),
                        None,
                    );
                }
            }
        }
    }
    let document = doc::new_document(vec![track]);
    let text = match to_text(&document) {
        Ok(t) => t,
        Err(e) => return done(Status::Failed, Some(e), None),
    };
    let validation = validate_str(&text, Layout::Sidecar);
    if !validation.is_valid() {
        let first = validation
            .errors
            .first()
            .map(|e| e.to_string())
            .unwrap_or_default();
        return done(
            Status::Failed,
            Some(format!(
                "internal error: the document is not valid: {first}"
            )),
            None,
        );
    }
    if old_bytes.as_deref() == Some(text.as_str()) {
        return done(Status::Unchanged, None, None);
    }
    match write_atomic(&sidecar, text.as_bytes()) {
        Ok(()) => done(Status::Written, None, None),
        Err(e) => done(
            Status::Failed,
            Some(format!("cannot write sidecar: {e}")),
            None,
        ),
    }
}

fn same_json(a: &Track, b: &Track) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}
