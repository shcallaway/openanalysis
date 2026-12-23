//! The `convert` command: read, validate, write, read back, report.

use crate::{adapter, ids, report, Adapter, Ctx, Note, ADAPTERS};
use openanalysis::{Document, Layout};
use std::path::{Path, PathBuf};

pub struct Options {
    pub input: PathBuf,
    pub from: Option<String>,
    pub to: Option<String>,
    pub output: PathBuf,
    pub ids_from: Option<PathBuf>,
    /// Look for audio by file name in this folder when it is not at its recorded path.
    pub audio_dir: Option<PathBuf>,
}

const OA: &str = "openanalysis";

fn is_oa(p: &Path) -> bool {
    p.to_string_lossy().ends_with(".oa.json")
}

/// A side of the conversion: the OpenAnalysis document or an app adapter.
fn side(
    flag: &str,
    name: &Option<String>,
    path: &Path,
) -> Result<Option<Box<dyn Adapter>>, String> {
    if is_oa(path) && name.is_none() {
        return Ok(None);
    }
    let Some(n) = name else {
        return Err(format!(
            "cannot tell the format of {}: pass {flag} <adapter> (adapters: {})",
            path.display(),
            ADAPTERS.join(", ")
        ));
    };
    match adapter(n) {
        Some(a) => Ok(Some(a)),
        None => Err(format!(
            "unknown adapter {n:?} for {flag} (adapters: {})",
            ADAPTERS.join(", ")
        )),
    }
}

fn load_oa(path: &Path) -> Result<Document, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let report = openanalysis::validate_bytes(&bytes, Layout::Auto);
    if !report.is_valid() {
        let lines: Vec<String> = report
            .errors
            .iter()
            .take(5)
            .map(|e| format!("  {e}"))
            .collect();
        return Err(format!(
            "{} is not a valid openanalysis document:\n{}",
            path.display(),
            lines.join("\n")
        ));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// `limit` caps the lines shown; a statement about data the output lost is never cut off.
fn list(title: &str, notes: &[Note], limit: usize, err: &mut String) {
    if notes.is_empty() {
        return;
    }
    err.push_str(&format!("{title}: {}\n", notes.len()));
    for n in notes.iter().take(limit) {
        err.push_str(&format!("  {}: {}\n", n.what, n.why));
    }
    if notes.len() > limit {
        err.push_str(&format!("  ... and {} more\n", notes.len() - limit));
    }
}

fn check(doc: &Document, what: &str) -> Result<(), String> {
    let text = serde_json::to_string(doc).map_err(|e| e.to_string())?;
    let r = openanalysis::validate_str(&text, Layout::Auto);
    if r.is_valid() {
        return Ok(());
    }
    let lines: Vec<String> = r.errors.iter().take(10).map(|e| format!("  {e}")).collect();
    Err(format!(
        "{what} is not a valid openanalysis document ({} errors):\n{}",
        r.errors.len(),
        lines.join("\n")
    ))
}

/// Runs one conversion. The report goes to `err`; `Err` means exit 1.
pub fn run(o: &Options, err: &mut String) -> Result<(), String> {
    let from = side("--from", &o.from, &o.input)?;
    let to = side("--to", &o.to, &o.output)?;
    let mut ctx = Ctx::new(o.audio_dir.clone());
    let in_name = from.as_ref().map_or(OA, |a| a.name());
    let out_name = to.as_ref().map_or(OA, |a| a.name());
    err.push_str(&format!(
        "convert {} ({in_name}) -> {} ({out_name})\n",
        o.input.display(),
        o.output.display()
    ));

    let mut doc = match &from {
        Some(a) => {
            let out = a.read(&o.input, &mut ctx)?;
            err.push_str(&format!(
                "read: {} of {} tracks, {} skipped\n",
                out.doc.tracks.len(),
                out.total,
                out.skipped.len()
            ));
            list("skipped tracks", &out.skipped, 25, err);
            list("values dropped on read", &out.issues, 25, err);
            out.doc
        }
        None => load_oa(&o.input)?,
    };
    if let Some(old) = &o.ids_from {
        let old = load_oa(old)?;
        let ext_key = from.as_ref().map(|a| a.ext_key());
        let ambiguous = ids::apply(&mut doc, &old, ext_key.as_deref());
        list("ids not reused (ambiguous)", &ambiguous, 25, err);
    }
    check(&doc, "the converted library")?;

    match &to {
        None => {
            let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n";
            std::fs::write(&o.output, text).map_err(|e| format!("{}: {e}", o.output.display()))?;
            err.push_str(&format!(
                "wrote {} tracks\nloss: none (openanalysis is the native form)\n",
                doc.tracks.len()
            ));
        }
        Some(a) => {
            let out = a.write(&doc, &o.output, &mut ctx)?;
            err.push_str(&format!(
                "wrote {} of {} tracks\n",
                out.written.len(),
                doc.tracks.len()
            ));
            list("tracks not written", &out.skipped, 25, err);
            list(
                "tracks written approximately",
                &out.approximated,
                usize::MAX,
                err,
            );
            let mut back = a
                .read(&o.output, &mut ctx)
                .map_err(|e| format!("the written file cannot be read back: {e}"))?
                .doc;
            let reordered = report::align_ids(&doc, &out.written, &mut back);
            check(&back, "the written file, read back,")?;
            let loss = report::diff(&doc, &out.written, &back, &a.ext_key());
            if back.tracks.len() != out.written.len() {
                err.push_str(&format!(
                    "loss: {} tracks written, {} read back\n",
                    out.written.len(),
                    back.tracks.len()
                ));
            }
            if reordered {
                err.push_str(&format!(
                    "loss: collections: order not kept, {out_name} lists them its own way\n"
                ));
            }
            if loss.is_empty() && !reordered {
                err.push_str(
                    "loss: none (reading the written file back gives the same document)\n",
                );
            } else if !loss.is_empty() {
                err.push_str("loss (document vs the written file read back):\n");
                for l in &loss {
                    err.push_str(&format!(
                        "  {}: {} on {} {}\n",
                        l.path, l.kind, l.count, l.unit
                    ));
                }
            }
        }
    }
    Ok(())
}
