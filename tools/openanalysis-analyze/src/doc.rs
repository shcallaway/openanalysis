//! Turning a [`FileAnalysis`] into a spec track, and merging it into an existing one
//! without clobbering anything the analyzer did not write.

use crate::analyze::FileAnalysis;
use crate::tags::FileTags;
use crate::waveform;
use base64::{engine::general_purpose::STANDARD, Engine};
use openanalysis::{
    Analysis, Audio, Chromaprint, Document, Generator, Grid, GridMarker, Identity, Key, Metadata,
    Source, Tempo, Track, Waveform, WaveformDetail,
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
    let mut s = Source::new("analyzer".into());
    s.app = Some(APP.into());
    s.app_version = Some(VERSION.into());
    s.at = Some(at.into());
    s
}

/// Is this block ours (written by this program, any version)?
fn is_ours(source: Option<&Source>) -> bool {
    source.is_some_and(|s| s.method == "analyzer" && s.app.as_deref() == Some(APP))
}

/// The `generator` of a document this program writes.
pub fn generator() -> Generator {
    let mut g = Generator::new(APP.into());
    g.version = Some(VERSION.into());
    g
}

/// An empty document with this program as its generator.
pub fn new_document(tracks: Vec<Track>) -> Document {
    // A document that holds a stored detail waveform must declare 1.1 (spec 10a).
    let version = if tracks.iter().any(|t| {
        t.analysis
            .as_ref()
            .is_some_and(|a| a.waveform_detail.is_some())
    }) {
        "1.1"
    } else {
        "1.0"
    };
    let mut document = Document::new("openanalysis".into(), version.into(), tracks);
    document.generator = Some(generator());
    document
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
    let mut identity = Identity::default();
    identity.audio_sha256 = audio;
    identity.file_sha256 = file;
    identity.size_bytes = Some(size);
    Ok(identity)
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
///
/// With `key` wanted, a track whose key was never looked for (no `key` stamp) is not current.
pub fn is_current(track: &Track, identity: &Identity, key: bool) -> bool {
    same_audio(&track.identity, identity)
        && stamped_version(track) == Some(VERSION)
        && (!key || key_stamped(track))
}

fn key_stamped(track: &Track) -> bool {
    track
        .ext
        .as_ref()
        .and_then(|e| e.get(EXT_KEY))
        .and_then(|v| v.get("key"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The fields the tags can fill, in the order the stamp lists them.
const TAG_FIELDS: [&str; 18] = [
    "title",
    "artists",
    "remixers",
    "album",
    "album_artist",
    "genres",
    "label",
    "year",
    "release_date",
    "track_number",
    "track_total",
    "disc_number",
    "disc_total",
    "comment",
    "rating",
    "bpm",
    "isrc",
    "musicbrainz_recording_id",
];

/// The tag-filled field names an earlier run recorded in the stamp.
fn stamped_tag_fields(track: &Track) -> Vec<String> {
    track
        .ext
        .as_ref()
        .and_then(|e| e.get(EXT_KEY))
        .and_then(|v| v.get("tags"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Fill the track's empty `metadata` fields and identity ids from the file's tags. A field that
/// already has a value (a user's, an app's, an earlier import) is left as it is. Returns the
/// names of the fields filled.
fn fill_from_tags(track: &mut Track, tags: &FileTags) -> Vec<String> {
    let mut filled = Vec::new();
    let created = track.metadata.is_none();
    let md = track.metadata.get_or_insert_with(Metadata::default);
    macro_rules! fill {
        ($place:expr, $name:literal, $value:expr) => {
            if $place.is_none() {
                if let Some(v) = $value.clone() {
                    $place = Some(v);
                    filled.push($name.to_string());
                }
            }
        };
    }
    fill!(md.title, "title", tags.title);
    fill!(md.artists, "artists", tags.artists);
    fill!(md.remixers, "remixers", tags.remixers);
    fill!(md.album, "album", tags.album);
    fill!(md.album_artist, "album_artist", tags.album_artist);
    fill!(md.genres, "genres", tags.genres);
    fill!(md.label, "label", tags.label);
    // A date and its year go together (spec rule 10): a stored year or date that disagrees
    // with the tag's blocks the other from being filled.
    let date_fits = match (&md.release_date, md.year, &tags.release_date) {
        (Some(_), _, _) => false,
        (None, Some(y), Some(d)) => d.starts_with(&format!("{y:04}")),
        _ => true,
    };
    if date_fits {
        fill!(md.release_date, "release_date", tags.release_date);
    }
    let year_fits = match (&md.release_date, tags.year) {
        (Some(d), Some(y)) => d.starts_with(&format!("{y:04}")),
        _ => true,
    };
    if year_fits {
        fill!(md.year, "year", tags.year);
    }
    // A number and its total from the tag come together too: a total below the stored number
    // (or a number above the stored total) would break rule 10.
    let track_total = tags
        .track_total
        .filter(|t| md.track_number.is_none_or(|n| n <= *t));
    let track_number = tags
        .track_number
        .filter(|n| md.track_total.is_none_or(|t| *n <= t));
    fill!(md.track_number, "track_number", track_number);
    fill!(md.track_total, "track_total", track_total);
    let disc_total = tags
        .disc_total
        .filter(|t| md.disc_number.is_none_or(|n| n <= *t));
    let disc_number = tags
        .disc_number
        .filter(|n| md.disc_total.is_none_or(|t| *n <= t));
    fill!(md.disc_number, "disc_number", disc_number);
    fill!(md.disc_total, "disc_total", disc_total);
    fill!(md.comment, "comment", tags.comment);
    fill!(md.rating, "rating", tags.rating);
    fill!(md.bpm, "bpm", tags.bpm);
    // Do not leave an empty `metadata` object behind on a track that had none.
    if created && filled.is_empty() {
        track.metadata = None;
    }
    fill!(track.identity.isrc, "isrc", tags.isrc);
    fill!(
        track.identity.musicbrainz_recording_id,
        "musicbrainz_recording_id",
        tags.musicbrainz_recording_id
    );
    filled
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
    let mut audio = Audio::new("gapless-v1".into());
    audio.container = Some(measured.container.into());
    audio.sample_rate = Some(measured.sample_rate);
    audio.channels = Some(measured.channels);
    audio.duration = Some(measured.duration);
    let grid = measured.grid.map(|g| {
        let mut marker = GridMarker::new(g.first_downbeat);
        marker.bpm = Some(g.bpm);
        let mut grid = Grid::new(vec![marker]);
        grid.beats_per_bar = Some(g.beats_per_bar);
        grid.locked = Some(false);
        grid.source = Some(source(at));
        grid
    });
    let tempo = measured.tempo.map(|bpm| {
        let mut t = Tempo::new(bpm);
        t.source = Some(source(at));
        t
    });
    let key = measured.key.as_ref().map(|k| {
        let mut key = Key::new(k.name.clone());
        key.source = Some(source(at));
        key
    });
    let mut waveform = Waveform::new(
        waveform::BINS as u32,
        vec!["low".into(), "mid".into(), "high".into()],
        "base64-u8".into(),
        STANDARD.encode(&measured.waveform),
    );
    waveform.source = Some(source(at));
    Fresh {
        audio,
        grid,
        tempo,
        key,
        waveform,
        chromaprint: measured
            .chromaprint
            .as_ref()
            .map(|c| Chromaprint::new(c.version, c.fingerprint.clone(), c.duration)),
    }
}

/// The `waveform_detail` block for a stored file `name` (next to the document) holding `bytes`.
pub fn detail_block(name: &str, bytes: &[u8], audio_sha256: String, at: &str) -> WaveformDetail {
    let mut block = WaveformDetail::new(
        waveform::DETAIL_RATE,
        (bytes.len() / waveform::DETAIL_BANDS) as u64,
        ["all", "low", "mid", "high"].map(String::from).to_vec(),
        "u8".into(),
        name.to_string(),
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        audio_sha256,
    );
    block.source = Some(source(at));
    block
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
    detail_file: Option<&str>,
) -> Track {
    let at = now();
    let new = fresh(measured, &at);
    let mut track = match old {
        Some(o) => o.clone(),
        None => Track::new(id, Identity::default()),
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

    // Tags: fill what is missing, never replace (metadata belongs to the user and the apps).
    let filled = measured
        .tags
        .as_ref()
        .map(|t| fill_from_tags(&mut track, t))
        .unwrap_or_default();

    // Audio: fill what is missing; another tool's values stay.
    let audio = track
        .audio
        .get_or_insert_with(|| Audio::new("gapless-v1".into()));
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
    if measured.key_measured
        && old_analysis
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
    // Detail waveform: only when the caller stores the file (sidecar mode) and the audio has an
    // `audio_sha256` to tie it to.
    if let Some(name) = detail_file {
        if old_analysis
            .waveform_detail
            .as_ref()
            .is_none_or(|w| is_ours(w.source.as_ref()))
        {
            let fresh_detail = track
                .identity
                .audio_sha256
                .clone()
                .filter(|_| !measured.detail.is_empty())
                .map(|audio_sha256| detail_block(name, &measured.detail, audio_sha256, &at));
            analysis.waveform_detail = match (old_analysis.waveform_detail.as_ref(), fresh_detail) {
                (Some(o), Some(n)) if values_equal(o, &n) => Some(o.clone()),
                (_, n) => n,
            };
        }
    }
    track.analysis = Some(analysis);

    // The version stamp.
    let ext = track.ext.get_or_insert_with(Map::new);
    let key_looked = measured.key_measured || old.is_some_and(key_stamped);
    let mut stamp = json!({ "version": VERSION });
    if key_looked {
        stamp["key"] = json!(true);
    }
    // Provenance of tag-derived metadata (the spec has no per-field source on `metadata`): the
    // names of the fields this program filled from the file's tags, now and in earlier runs.
    let mut from_tags = old.map(stamped_tag_fields).unwrap_or_default();
    from_tags.extend(filled);
    let from_tags: Vec<&str> = TAG_FIELDS
        .iter()
        .copied()
        .filter(|f| from_tags.iter().any(|x| x == f))
        .collect();
    if !from_tags.is_empty() {
        stamp["tags"] = json!(from_tags);
    }
    ext.insert(EXT_KEY.into(), stamp);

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
