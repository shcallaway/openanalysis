//! Rules from spec section 15 that a JSON Schema cannot express, plus the round-trip check.

use crate::{Collection, CueKind, Diagnostic, Document, Report, Track, WaveformDetail};
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;

/// Bytes per point in a detail waveform file: `all`, `low`, `mid`, `high`.
pub const WAVEFORM_DETAIL_BYTES_PER_POINT: u64 = 4;

pub fn check(doc: &Document, report: &mut Report) {
    let registry = check_tags(doc, report);
    let mut ids = HashSet::new();
    for (i, track) in doc.tracks.iter().enumerate() {
        let base = format!("/tracks/{i}");
        if !ids.insert(track.id.as_str()) {
            report.error(
                format!("{base}/id"),
                format!("duplicate track id {}", track.id),
            );
        }
        check_track(track, &base, &doc.version, report);
        check_metadata(track, &base, registry.as_ref(), report);
    }
    check_collections(doc, &ids, report);
}

/// Tag registry names are unique; returns the set when the document has a registry.
fn check_tags<'a>(doc: &'a Document, report: &mut Report) -> Option<HashSet<&'a str>> {
    let tags = doc.tags.as_ref()?;
    let mut names = HashSet::new();
    for (i, t) in tags.iter().enumerate() {
        if !names.insert(t.name.as_str()) {
            report.error(
                format!("/tags/{i}/name"),
                format!("duplicate tag name {:?}", t.name),
            );
        }
    }
    Some(names)
}

fn check_metadata(
    track: &Track,
    base: &str,
    registry: Option<&HashSet<&str>>,
    report: &mut Report,
) {
    let Some(m) = &track.metadata else {
        return;
    };
    let mb = format!("{base}/metadata");
    if let (Some(n), Some(total)) = (m.track_number, m.track_total) {
        if n > total {
            report.error(
                format!("{mb}/track_number"),
                format!("track_number {n} is greater than track_total {total}"),
            );
        }
    }
    if let (Some(n), Some(total)) = (m.disc_number, m.disc_total) {
        if n > total {
            report.error(
                format!("{mb}/disc_number"),
                format!("disc_number {n} is greater than disc_total {total}"),
            );
        }
    }
    if let (Some(year), Some(date)) = (m.year, m.release_date.as_deref()) {
        if date.get(..4).and_then(|y| y.parse::<u32>().ok()) != Some(year) {
            report.error(
                format!("{mb}/year"),
                format!("year {year} differs from the year of release_date {date}"),
            );
        }
    }
    if let (Some(reg), Some(tags)) = (registry, &m.tags) {
        for (i, t) in tags.iter().enumerate() {
            if !reg.contains(t.as_str()) {
                report.warning(
                    format!("{mb}/tags/{i}"),
                    format!("tag {t:?} is not in the document's tag registry"),
                );
            }
        }
    }
}

fn check_track(track: &Track, base: &str, version: &str, report: &mut Report) {
    let duration = track.audio.as_ref().and_then(|a| a.duration);
    let in_range = |t: f64| t >= 0.0 && duration.is_none_or(|d| t <= d);
    let range_msg = |what: &str, t: f64| {
        format!(
            "{what} {t} is outside the track [0, {}]",
            duration.map_or_else(|| "?".into(), |d| d.to_string())
        )
    };

    if let Some(analysis) = &track.analysis {
        if let Some(grid) = &analysis.grid {
            let gb = format!("{base}/analysis/grid/markers");
            let n = grid.markers.len();
            for (i, m) in grid.markers.iter().enumerate() {
                let mb = format!("{gb}/{i}");
                if i > 0 && m.time <= grid.markers[i - 1].time {
                    report.error(
                        format!("{mb}/time"),
                        format!(
                            "marker times must strictly increase ({} follows {})",
                            m.time,
                            grid.markers[i - 1].time
                        ),
                    );
                }
                if !in_range(m.time) {
                    report.error(format!("{mb}/time"), range_msg("marker", m.time));
                }
                let last = i + 1 == n;
                if last && (m.bpm.is_none() || m.beats_to_next.is_some()) {
                    report.error(
                        mb.clone(),
                        "the final marker must carry bpm and no beats_to_next",
                    );
                }
                if !last && (m.beats_to_next.is_none() || m.bpm.is_some()) {
                    report.error(
                        mb.clone(),
                        "a non-final marker must carry beats_to_next and no bpm",
                    );
                }
                let tempo = if last {
                    m.bpm
                } else {
                    let next = &grid.markers[i + 1];
                    m.beats_to_next
                        .filter(|_| next.time > m.time)
                        .map(|b| 60.0 * f64::from(b) / (next.time - m.time))
                };
                if let Some(t) = tempo {
                    if !(20.0..=999.0).contains(&t) {
                        report.error(
                            mb,
                            format!("derived tempo {t:.3} BPM is outside 20 to 999 BPM"),
                        );
                    }
                }
            }
        }
        if let Some(phrases) = &analysis.phrases {
            for (i, s) in phrases.segments.iter().enumerate() {
                let pb = format!("{base}/analysis/phrases/segments/{i}/time");
                if i > 0 && s.time <= phrases.segments[i - 1].time {
                    report.error(&pb, "phrase times must strictly increase");
                }
                if !in_range(s.time) {
                    report.error(pb, range_msg("phrase", s.time));
                }
            }
        }
        if let Some(wf) = &analysis.waveform {
            let wb = format!("{base}/analysis/waveform/data");
            match base64::engine::general_purpose::STANDARD.decode(&wf.data) {
                Ok(bytes) => {
                    let want = u64::from(wf.bins) * 3;
                    if bytes.len() as u64 != want {
                        report.error(
                            wb,
                            format!(
                                "decoded length is {} bytes, expected bins x 3 = {want}",
                                bytes.len()
                            ),
                        );
                    }
                }
                Err(e) => report.error(wb, format!("data is not valid base64: {e}")),
            }
        }
        if let Some(wd) = &analysis.waveform_detail {
            check_waveform_detail(track, wd, base, version, duration, report);
        }
    }

    if let Some(cues) = &track.cues {
        let mut slots = HashSet::new();
        let mut loads = 0;
        for (i, c) in cues.iter().enumerate() {
            let cb = format!("{base}/cues/{i}");
            if !in_range(c.time) {
                report.error(format!("{cb}/time"), range_msg("cue", c.time));
            }
            if c.kind == CueKind::Loop {
                match c.end {
                    Some(end) if end <= c.time => report.error(
                        format!("{cb}/end"),
                        format!("loop end {end} must be greater than time {}", c.time),
                    ),
                    Some(end) if !in_range(end) => {
                        report.error(format!("{cb}/end"), range_msg("loop end", end));
                    }
                    _ => {}
                }
            }
            if let Some(slot) = c.slot {
                if !slots.insert(slot) {
                    report.error(format!("{cb}/slot"), format!("duplicate slot {slot}"));
                }
            }
            if c.role.as_deref() == Some("load") {
                loads += 1;
                if loads > 1 {
                    report.error(
                        format!("{cb}/role"),
                        "at most one cue may have role \"load\"",
                    );
                }
            }
        }
    }
}

fn check_collections(doc: &Document, track_ids: &HashSet<&str>, report: &mut Report) {
    fn walk<'a>(
        items: &'a [Collection],
        path: &str,
        track_ids: &HashSet<&str>,
        seen: &mut HashSet<&'a str>,
        report: &mut Report,
    ) {
        for (i, c) in items.iter().enumerate() {
            let p = format!("{path}/{i}");
            match c {
                Collection::Folder { id, children, .. } => {
                    if !seen.insert(id) {
                        report.error(format!("{p}/id"), format!("duplicate collection id {id}"));
                    }
                    walk(children, &format!("{p}/children"), track_ids, seen, report);
                }
                Collection::Playlist { id, tracks, .. } => {
                    if !seen.insert(id) {
                        report.error(format!("{p}/id"), format!("duplicate collection id {id}"));
                    }
                    for (j, t) in tracks.iter().enumerate() {
                        if !track_ids.contains(t.as_str()) {
                            report.error(
                                format!("{p}/tracks/{j}"),
                                format!("track {t} is not in this document"),
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some(cols) = &doc.collections {
        walk(cols, "/collections", track_ids, &mut HashSet::new(), report);
    }
}

/// Compare the original JSON with the typed document written back out. Any difference
/// means a value (an `ext` entry, for instance) would be lost by a read-write cycle.
pub fn round_trip_diff(original: &Value, doc: &Document) -> Option<Diagnostic> {
    let written = serde_json::to_value(doc).expect("document serialises");
    diff(original, &written, "")
}

fn diff(a: &Value, b: &Value, path: &str) -> Option<Diagnostic> {
    let lost = |p: &str, what: &str| {
        Some(Diagnostic {
            path: p.to_string(),
            message: format!("not preserved on read-write round trip: {what}"),
        })
    };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                let p = format!("{path}/{k}");
                match y.get(k) {
                    Some(w) => {
                        if let Some(d) = diff(v, w, &p) {
                            return Some(d);
                        }
                    }
                    None => return lost(&p, "entry dropped"),
                }
            }
            y.keys()
                .find(|k| !x.contains_key(*k))
                .and_then(|k| lost(&format!("{path}/{k}"), "entry invented"))
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return lost(path, "array length changed");
            }
            x.iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (v, w))| diff(v, w, &format!("{path}/{i}")))
        }
        (Value::Number(x), Value::Number(y)) => {
            if x.as_f64() == y.as_f64() {
                None
            } else {
                lost(path, "number changed")
            }
        }
        _ if a == b => None,
        _ => lost(path, "value changed"),
    }
}

/// Section 15 rules 12-14: the detail waveform block on its own (no file access).
fn check_waveform_detail(
    track: &Track,
    wd: &WaveformDetail,
    base: &str,
    version: &str,
    duration: Option<f64>,
    report: &mut Report,
) {
    let wb = format!("{base}/analysis/waveform_detail");
    let minor = version
        .split_once('.')
        .and_then(|(_, m)| m.parse::<u32>().ok())
        .unwrap_or(0);
    if minor < 1 {
        report.error(
            &wb,
            format!("waveform_detail needs version 1.1 or later (document says {version})"),
        );
    }
    if let Some(d) = duration {
        let expected = (d * f64::from(wd.rate)).ceil();
        if (wd.points as f64 - expected).abs() > 1.0 {
            report.error(
                format!("{wb}/points"),
                format!(
                    "points is {}, expected ceil(duration x rate) = {expected}",
                    wd.points
                ),
            );
        }
    }
    match track.identity.audio_sha256.as_deref() {
        None => report.error(
            format!("{wb}/audio_sha256"),
            "a detail waveform needs identity.audio_sha256 on its track",
        ),
        Some(h) if h != wd.audio_sha256 => report.warning(
            format!("{wb}/audio_sha256"),
            "stale waveform: made from other audio than identity.audio_sha256; readers ignore it",
        ),
        Some(_) => {}
    }
    if let Some(why) = bad_relative_path(&wd.path) {
        report.error(format!("{wb}/path"), why);
    }
}

/// `path` is relative, '/'-separated, with no empty or "." segments.
fn bad_relative_path(p: &str) -> Option<&'static str> {
    let b = p.as_bytes();
    if p.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return Some("path must be relative");
    }
    if p.contains('\\') || p.contains('\0') {
        return Some("path must use '/' separators and no NUL");
    }
    if p.split('/').any(|seg| seg.is_empty() || seg == ".") {
        return Some("path must not have empty or \".\" segments");
    }
    None
}

/// Section 15 rule 14, for a document read from disk: each detail waveform file that the
/// document points at exists, is `points` x 4 bytes long and matches `sha256`. Problems
/// are warnings: a reader treats such a waveform as absent, and the document stays valid.
pub fn check_waveform_files(doc: &Document, dir: &Path, report: &mut Report) {
    for (i, track) in doc.tracks.iter().enumerate() {
        let Some(wd) = track
            .analysis
            .as_ref()
            .and_then(|a| a.waveform_detail.as_ref())
        else {
            continue;
        };
        if bad_relative_path(&wd.path).is_some() {
            continue;
        }
        let wb = format!("/tracks/{i}/analysis/waveform_detail/path");
        let bytes = match std::fs::read(dir.join(&wd.path)) {
            Ok(b) => b,
            Err(e) => {
                report.warning(
                    wb,
                    format!(
                        "cannot read waveform file {}: {e}; readers treat it as absent",
                        wd.path
                    ),
                );
                continue;
            }
        };
        let want = wd.points * WAVEFORM_DETAIL_BYTES_PER_POINT;
        if bytes.len() as u64 != want {
            report.warning(
                wb,
                format!(
                    "waveform file is {} bytes, expected points x 4 = {want}; readers ignore it",
                    bytes.len()
                ),
            );
            continue;
        }
        let got: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if got != wd.sha256 {
            report.warning(wb, "waveform file does not match sha256; readers ignore it");
        }
    }
}
