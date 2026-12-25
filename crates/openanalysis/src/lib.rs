//! Reference types and validator for openanalysis, an open format for DJ track analysis:
//! beat grids, cues, key and more.
//!
//! [`validate_str`] runs, in order: strict JSON parsing (no duplicate keys), the JSON
//! Schema for the chosen layout, the semantic rules of spec section 15, and the
//! read-write round-trip check that proves nothing (extensions included) is lost.

pub mod grid;
pub mod hash;
mod model;
mod schema;
mod semantic;
mod strict;

pub use model::*;

use serde_json::Value;

/// The spec version this crate fully knows: `(major, minor)`.
pub const SUPPORTED_VERSION: (u32, u32) = (1, 1);

/// Which layout to validate against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Sidecar when the document has exactly one track and no collections, else library.
    Auto,
    Sidecar,
    Library,
}

/// One finding: where it is (a JSON Pointer) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub path: String,
    pub message: String,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

/// The outcome of validating one document.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
}

impl Report {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
    fn error(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.errors.push(Diagnostic {
            path: path.into(),
            message: message.into(),
        });
    }
    fn warning(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.warnings.push(Diagnostic {
            path: path.into(),
            message: message.into(),
        });
    }
}

fn parse_version(v: &str) -> Option<(u32, u32)> {
    let (major, minor) = v.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Upper bound on the decompressed size of a gzip document (zip-bomb guard).
pub const MAX_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

/// Gzip magic bytes (RFC 1952).
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Decode the raw bytes of a document file into JSON text.
///
/// Gzip is detected by its magic bytes, never by the file name, so `.oa.json.gz`,
/// a renamed file and standard input all work. Anything else must be UTF-8 text.
pub fn decode_bytes(bytes: &[u8]) -> Result<String, String> {
    use std::io::Read;
    if bytes.starts_with(&GZIP_MAGIC) {
        let mut out = Vec::new();
        let mut reader = flate2::read::MultiGzDecoder::new(bytes).take(MAX_DECOMPRESSED_BYTES + 1);
        reader
            .read_to_end(&mut out)
            .map_err(|e| format!("invalid gzip data: {e}"))?;
        if out.len() as u64 > MAX_DECOMPRESSED_BYTES {
            return Err(format!(
                "gzip data expands beyond {MAX_DECOMPRESSED_BYTES} bytes"
            ));
        }
        String::from_utf8(out).map_err(|e| format!("gzip content is not UTF-8: {e}"))
    } else {
        String::from_utf8(bytes.to_vec()).map_err(|e| format!("file is not UTF-8: {e}"))
    }
}

/// Validate a document given as raw file bytes (plain JSON or gzip).
pub fn validate_bytes(bytes: &[u8], layout: Layout) -> Report {
    match decode_bytes(bytes) {
        Ok(text) => validate_str(&text, layout),
        Err(message) => {
            let mut report = Report::default();
            report.error("", message);
            report
        }
    }
}

/// Validate a document file on disk: everything [`validate_bytes`] checks, plus the files
/// the document points at (detail waveforms, spec section 15 rule 14), resolved against
/// the document's directory.
pub fn validate_file(path: &std::path::Path, layout: Layout) -> std::io::Result<Report> {
    let bytes = std::fs::read(path)?;
    let mut report = validate_bytes(&bytes, layout);
    if report.is_valid() {
        if let Ok(doc) = decode_bytes(&bytes)
            .map_err(|_| ())
            .and_then(|t| serde_json::from_str::<Document>(&t).map_err(|_| ()))
        {
            let dir = path.parent().unwrap_or_else(|| std::path::Path::new(""));
            semantic::check_waveform_files(&doc, dir, &mut report);
        }
    }
    Ok(report)
}

/// Validate a document given as JSON text.
pub fn validate_str(text: &str, layout: Layout) -> Report {
    let mut report = Report::default();
    let value = match strict::parse(text) {
        Ok(v) => v,
        Err(e) => {
            report.error("", format!("invalid JSON: {e}"));
            return report;
        }
    };
    validate_value(&value, layout, &mut report);
    report
}

/// Validate an already parsed document.
pub fn validate_value(value: &Value, layout: Layout, report: &mut Report) {
    let Some(obj) = value.as_object() else {
        report.error("", "document must be a JSON object");
        return;
    };

    let mut newer_minor = false;
    if let Some(version) = obj.get("version").and_then(Value::as_str) {
        if let Some((major, minor)) = parse_version(version) {
            if major != SUPPORTED_VERSION.0 {
                report.error(
                    "/version",
                    format!(
                        "unsupported major version {major} (this validator knows {})",
                        SUPPORTED_VERSION.0
                    ),
                );
                return;
            }
            newer_minor = minor > SUPPORTED_VERSION.1;
        }
    }

    let sidecar = match layout {
        Layout::Sidecar => true,
        Layout::Library => false,
        Layout::Auto => {
            obj.get("tracks")
                .and_then(Value::as_array)
                .is_some_and(|t| t.len() == 1)
                && !obj.contains_key("collections")
        }
    };

    let mut schema_errors = Vec::new();
    for d in schema::validate(value, sidecar) {
        // Newer minor versions may add fields: warn instead of failing.
        if newer_minor
            && d.message
                .starts_with("Additional properties are not allowed")
        {
            report.warning(d.path, d.message);
        } else {
            schema_errors.push(d);
        }
    }
    if !schema_errors.is_empty() {
        report.errors.extend(schema_errors);
        return;
    }

    let doc: Document = match serde_json::from_value(value.clone()) {
        Ok(d) => d,
        Err(e) => {
            report.error("", format!("cannot read document: {e}"));
            return;
        }
    };

    semantic::check(&doc, report);

    if let Some(diff) = semantic::round_trip_diff(value, &doc) {
        if newer_minor {
            report.warning(
                diff.path,
                format!("{} (fields from a newer minor version)", diff.message),
            );
        } else {
            report.error(diff.path, diff.message);
        }
    }
}
