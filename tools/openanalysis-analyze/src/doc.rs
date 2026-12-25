//! Turning a [`FileAnalysis`] into a spec track, and merging it into an existing one
//! without clobbering anything the analyzer did not write.

use crate::analyze::FileAnalysis;
use crate::waveform;
use base64::{engine::general_purpose::STANDARD, Engine};
use openanalysis::{
    Analysis, Audio, Chromaprint, Document, Generator, Grid, GridMarker, Identity, Key, Source,
    Tempo, Track, Waveform,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use uuid::Uuid;

/// The program name, as written in `source.app` and `generator.name`.
pub const APP: &str = "openanalysis-analyze";
/// The crate version: the analysis version. Any change that can change output bumps it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The `ext` key under which the analyzer records the version that last looked at a track.
pub const EXT_KEY: &str = "com.sherwoodcallaway.openanalysis-analyze";

/// Who the analyzer is, for `source`: `at` is the timestamp of the change.
fn source(at: &str) -> Source {
    Source {
        method: "analyzer".into(),
        app: Some(APP.into()),
        app_version: Some(VERSION.into()),
        at: Some(at.into()),
    }
}

/// Is this block ours (written by this program, any version)?
fn is_ours(source: Option<&Source>) -> bool {
    source.is_some_and(|s| s.method == "analyzer" && s.app.as_deref() == Some(APP))
}

/// The `generator` of a document this program writes.
pub fn generator() -> Generator {
    Generator {
        name: APP.into(),
        version: Some(VERSION.into()),
    }
}

/// An empty document with this program as its generator.
pub fn new_document(tracks: Vec<Track>) -> Document {
    Document {
        schema: None,
        format: "openanalysis".into(),
        version: "1.0".into(),
        generator: Some(generator()),
        created: None,
        tags: None,
        tracks,
        collections: None,
        ext: None,
    }
}

/// Timestamp for a change: `SOURCE_DATE_EPOCH` when set (reproducible runs), else the clock.
pub fn now() -> String {
    let secs = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        });
    rfc3339(secs)
}

fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// What identifies a file: the tag-proof audio hash where the container has one, else the
/// whole-file hash.
pub fn identity_of(path: &Path) -> std::io::Result<Identity> {
    let size = std::fs::metadata(path)?.len();
    let (audio, file) = match openanalysis::hash::audio_sha256(path) {
        Ok(h) => (Some(h), None),
        Err(_) => (None, Some(file_sha256(path)?)),
    };
    Ok(Identity {
        audio_sha256: audio,
        file_sha256: file,
        size_bytes: Some(size),
        chromaprint: None,
        isrc: None,
        musicbrainz_recording_id: None,
        path_hints: None,
    })
}

fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Do two identities name the same bytes?
pub fn same_audio(a: &Identity, b: &Identity) -> bool {
    match (&a.audio_sha256, &b.audio_sha256) {
        (Some(x), Some(y)) => x == y,
        _ => matches!((&a.file_sha256, &b.file_sha256), (Some(x), Some(y)) if x == y),
    }
}

/// A track id minted once: a UUID v5 of the relative path and the audio hash, so a first run
/// is deterministic and duplicate files get different ids. Stored and kept from then on.
pub fn mint_id(relative_path: &str, identity: &Identity) -> String {
    let hash = identity
        .audio_sha256
        .as_deref()
        .or(identity.file_sha256.as_deref())
        .unwrap_or("");
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("urn:openanalysis-analyze:track:{relative_path}:{hash}").as_bytes(),
    )
    .to_string()
}

/// The version stamp an existing track carries, if any.
pub fn stamped_version(track: &Track) -> Option<&str> {
    track.ext.as_ref()?.get(EXT_KEY)?.get("version")?.as_str()
}

/// A track the analyzer has nothing to do for: same audio, analysed by this version.
pub fn is_current(track: &Track, identity: &Identity) -> bool {
    same_audio(&track.identity, identity) && stamped_version(track) == Some(VERSION)
}

/// Build the blocks the analyzer writes for `measured`.
struct Fresh {
    audio: Audio,
    grid: Option<Grid>,
    tempo: Option<Tempo>,
    key: Option<Key>,
    waveform: Waveform,
    chromaprint: Option<Chromaprint>,
}

fn fresh(measured: &FileAnalysis, at: &str) -> Fresh {
    Fresh {
        audio: Audio {
            container: Some(measured.container.into()),
            sample_rate: Some(measured.sample_rate),
            channels: Some(measured.channels),
            duration: Some(measured.duration),
            timeline: "gapless-v1".into(),
        },
        grid: measured.grid.map(|g| Grid {
            markers: vec![GridMarker {
                time: g.first_downbeat,
                beats_to_next: None,
                bpm: Some(g.bpm),
                bar_beat: None,
                beats_per_bar: None,
            }],
            beats_per_bar: Some(g.beats_per_bar),
            locked: Some(false),
            source: Some(source(at)),
        }),
        tempo: measured.tempo.map(|bpm| Tempo {
            bpm,
            source: Some(source(at)),
        }),
        key: measured.key.as_ref().map(|k| Key {
            value: k.name.clone(),
            source: Some(source(at)),
        }),
        waveform: Waveform {
            bins: waveform::BINS as u32,
            bands: vec!["low".into(), "mid".into(), "high".into()],
            encoding: "base64-u8".into(),
            data: STANDARD.encode(&measured.waveform),
            source: Some(source(at)),
        },
        chromaprint: measured.chromaprint.as_ref().map(|c| Chromaprint {
            version: c.version,
            fingerprint: c.fingerprint.clone(),
            duration: c.duration,
        }),
    }
}

fn values_equal<T: serde::Serialize>(a: &T, b: &T) -> bool {
    let strip = |v: &mut Value| {
        if let Some(o) = v.as_object_mut() {
            o.remove("source");
        }
    };
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(mut x), Ok(mut y)) => {
            strip(&mut x);
            strip(&mut y);
            x == y
        }
        _ => false,
    }
}

/// Merge `measured` into `old` (or start a new track). Returns the finished track.
///
/// Kept untouched: `id`, `metadata`, `cues`, `ext` and every analysis block whose source is
/// not this program (a user's, a locked grid, another app's). Filled when missing, and
/// refreshed when this program wrote them: grid or tempo, key, waveform. A block whose
/// values did not change keeps its source and timestamp, and a track that did not change
/// keeps its `updated`.
pub fn build_track(
    id: String,
    identity: Identity,
    measured: &FileAnalysis,
    old: Option<&Track>,
    path_hint: Option<&str>,
) -> Track {
    let at = now();
    let new = fresh(measured, &at);
    let mut track = match old {
        Some(o) => o.clone(),
        None => Track {
            id,
            updated: None,
            identity: Identity {
                audio_sha256: None,
                file_sha256: None,
                size_bytes: None,
                chromaprint: None,
                isrc: None,
                musicbrainz_recording_id: None,
                path_hints: None,
            },
            audio: None,
            metadata: None,
            analysis: None,
            cues: None,
            ext: None,
        },
    };

    // Identity: refresh the hashes and size; keep what other tools put there.
    track.identity.audio_sha256 = identity.audio_sha256.clone();
    track.identity.file_sha256 = identity.file_sha256.clone();
    track.identity.size_bytes = identity.size_bytes;
    if let Some(c) = new.chromaprint {
        let keep_old = old
            .and_then(|o| o.identity.chromaprint.as_ref())
            .is_some_and(|oc| oc.fingerprint == c.fingerprint && oc.version == c.version);
        if !keep_old {
            track.identity.chromaprint = Some(c);
        }
    }
    if let Some(hint) = path_hint {
        track.identity.path_hints = Some(vec![hint.to_string()]);
    }

    // Audio: fill what is missing; another tool's values stay.
    let audio = track.audio.get_or_insert(Audio {
        container: None,
        sample_rate: None,
        channels: None,
        duration: None,
        timeline: "gapless-v1".into(),
    });
    audio.container = audio.container.take().or(new.audio.container);
    audio.sample_rate = audio.sample_rate.take().or(new.audio.sample_rate);
    audio.channels = audio.channels.take().or(new.audio.channels);
    audio.duration = audio.duration.take().or(new.audio.duration);

    let old_analysis = old.and_then(|o| o.analysis.clone()).unwrap_or_default();
    let mut analysis = track.analysis.take().unwrap_or_default();

    // Grid and tempo.
    let grid_ours = old_analysis
        .grid
        .as_ref()
        .is_none_or(|g| is_ours(g.source.as_ref()));
    if grid_ours {
        analysis.grid = match (old_analysis.grid.as_ref(), new.grid) {
            (Some(o), Some(n)) if values_equal(o, &n) => Some(o.clone()),
            (_, n) => n,
        };
    }
    let tempo_ours = old_analysis
        .tempo
        .as_ref()
        .is_none_or(|t| is_ours(t.source.as_ref()));
    if tempo_ours && analysis.grid.is_none() {
        analysis.tempo = match (old_analysis.tempo.as_ref(), new.tempo) {
            (Some(o), Some(n)) if values_equal(o, &n) => Some(o.clone()),
            (_, n) => n,
        };
    } else if tempo_ours && analysis.grid.is_some() {
        // A grid wins over a tempo (spec 5a): our own earlier tempo has nothing left to say.
        analysis.tempo = None;
    }
    // Key.
    if old_analysis
        .key
        .as_ref()
        .is_none_or(|k| is_ours(k.source.as_ref()))
    {
        analysis.key = match (old_analysis.key.as_ref(), new.key) {
            (Some(o), Some(n)) if values_equal(o, &n) => Some(o.clone()),
            (_, n) => n,
        };
    }
    // Waveform.
    if old_analysis
        .waveform
        .as_ref()
        .is_none_or(|w| is_ours(w.source.as_ref()))
    {
        analysis.waveform = match old_analysis.waveform.as_ref() {
            Some(o) if values_equal(o, &new.waveform) => Some(o.clone()),
            _ => Some(new.waveform),
        };
    }
    track.analysis = Some(analysis);

    // The version stamp.
    let ext = track.ext.get_or_insert_with(Map::new);
    ext.insert(EXT_KEY.into(), json!({ "version": VERSION }));

    // `updated` moves only when something in the track changed.
    let changed = match old {
        Some(o) => {
            let strip = |t: &Track| {
                let mut v = serde_json::to_value(t).unwrap_or(Value::Null);
                if let Some(obj) = v.as_object_mut() {
                    obj.remove("updated");
                }
                v
            };
            strip(o) != strip(&track)
        }
        None => true,
    };
    track.updated = if changed {
        Some(at)
    } else {
        old.and_then(|o| o.updated.clone())
    };
    track
}

/// The analysis blocks the analyzer would have rewritten, for the report's reason text.
pub fn describe(analysis: &Analysis) -> String {
    let mut parts = Vec::new();
    if analysis.grid.is_some() {
        parts.push("grid");
    } else if analysis.tempo.is_some() {
        parts.push("tempo");
    }
    if analysis.key.is_some() {
        parts.push("key");
    }
    if analysis.waveform.is_some() {
        parts.push("waveform");
    }
    parts.join(", ")
}
