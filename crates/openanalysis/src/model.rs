//! Serde types matching `schema/document.schema.json`.
//!
//! Every object that the schema marks `additionalProperties: false` is a plain struct
//! here. `ext` maps are kept as ordered JSON maps so unknown extension entries survive
//! a read-write cycle value for value.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Extension blocks keyed by reverse-DNS name.
pub type Ext = Map<String, Value>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Document {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub format: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator: Option<Generator>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<Tag>>,
    pub tracks: Vec<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collections: Option<Vec<Collection>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
}

impl Document {
    /// A `Document` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(format: String, version: String, tracks: Vec<Track>) -> Self {
        Self {
            format,
            version,
            tracks,
            schema: None,
            generator: None,
            created: None,
            tags: None,
            collections: None,
            ext: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Generator {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl Generator {
    /// A `Generator` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            version: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Tag {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
}

impl Tag {
    /// A `Tag` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            color: None,
            ext: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Track {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    pub identity: Identity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Analysis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cues: Option<Vec<Cue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
}

impl Track {
    /// A `Track` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(id: String, identity: Identity) -> Self {
        Self {
            id,
            identity,
            updated: None,
            audio: None,
            metadata: None,
            analysis: None,
            cues: None,
            ext: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Identity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chromaprint: Option<Chromaprint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub musicbrainz_recording_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_hints: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Chromaprint {
    pub version: u32,
    pub fingerprint: String,
    pub duration: u32,
}

impl Chromaprint {
    /// A `Chromaprint` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(version: u32, fingerprint: String, duration: u32) -> Self {
        Self {
            version,
            fingerprint,
            duration,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Audio {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    pub timeline: String,
}

impl Audio {
    /// A `Audio` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(timeline: String) -> Self {
        Self {
            timeline,
            container: None,
            sample_rate: None,
            channels: None,
            duration: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Metadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artists: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remixers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genres: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_added: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
}

/// Who produced a block of values (`user`, `analyzer`, `tag` or `import`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Source {
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

impl Source {
    /// A `Source` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(method: String) -> Self {
        Self {
            method,
            app: None,
            app_version: None,
            at: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Analysis {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<Grid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<Tempo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy: Option<Energy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phrases: Option<Phrases>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<Waveform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform_detail: Option<WaveformDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Grid {
    pub markers: Vec<GridMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats_per_bar: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Grid {
    /// A `Grid` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(markers: Vec<GridMarker>) -> Self {
        Self {
            markers,
            beats_per_bar: None,
            locked: None,
            source: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GridMarker {
    pub time: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats_to_next: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar_beat: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats_per_bar: Option<u32>,
}

impl GridMarker {
    /// A `GridMarker` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(time: f64) -> Self {
        Self {
            time,
            beats_to_next: None,
            bpm: None,
            bar_beat: None,
            beats_per_bar: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Key {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Key {
    /// A `Key` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(value: String) -> Self {
        Self {
            value,
            source: None,
        }
    }
}

/// A track tempo known without beat positions (typed by the user, or detected or tagged
/// with no grid anchor). A grid, when present, wins over it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Tempo {
    pub bpm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Tempo {
    /// A `Tempo` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(bpm: f64) -> Self {
        Self { bpm, source: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Energy {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Energy {
    /// A `Energy` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(value: f64) -> Self {
        Self {
            value,
            source: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Phrases {
    pub segments: Vec<PhraseSegment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Phrases {
    /// A `Phrases` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(segments: Vec<PhraseSegment>) -> Self {
        Self {
            segments,
            source: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PhraseSegment {
    pub time: f64,
    pub label: String,
}

impl PhraseSegment {
    /// A `PhraseSegment` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(time: f64, label: String) -> Self {
        Self { time, label }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Waveform {
    pub bins: u32,
    pub bands: Vec<String>,
    pub encoding: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Waveform {
    /// A `Waveform` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(bins: u32, bands: Vec<String>, encoding: String, data: String) -> Self {
        Self {
            bins,
            bands,
            encoding,
            data,
            source: None,
        }
    }
}

/// A detail waveform (spec section 10a, added in 1.1): `points` x 4 bytes
/// (`all`, `low`, `mid`, `high` per point) in the file at `path`, which is relative to the
/// document's directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WaveformDetail {
    pub rate: u32,
    pub points: u64,
    pub bands: Vec<String>,
    pub encoding: String,
    pub path: String,
    pub sha256: String,
    pub audio_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl WaveformDetail {
    /// A `WaveformDetail` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(
        rate: u32,
        points: u64,
        bands: Vec<String>,
        encoding: String,
        path: String,
        sha256: String,
        audio_sha256: String,
    ) -> Self {
        Self {
            rate,
            points,
            bands,
            encoding,
            path,
            sha256,
            audio_sha256,
            source: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum CueKind {
    Cue,
    Loop,
}

/// A cue or a loop. `end` is present only on loops, `role` only on cues.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Cue {
    pub kind: CueKind,
    pub time: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
}

impl Cue {
    /// A `Cue` with its required fields set and every optional field absent.
    #[must_use]
    pub fn new(kind: CueKind, time: f64) -> Self {
        Self {
            kind,
            time,
            end: None,
            slot: None,
            role: None,
            name: None,
            color: None,
            source: None,
            ext: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[non_exhaustive]
pub enum Collection {
    #[non_exhaustive]
    Folder {
        id: String,
        name: String,
        children: Vec<Collection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ext: Option<Ext>,
    },
    #[non_exhaustive]
    Playlist {
        id: String,
        name: String,
        tracks: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ext: Option<Ext>,
    },
}

impl Collection {
    /// The folder's or playlist's name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Folder { name, .. } | Self::Playlist { name, .. } => name,
        }
    }

    /// Whether this is a folder (it has `children`) rather than a playlist.
    #[must_use]
    pub fn is_folder(&self) -> bool {
        matches!(self, Self::Folder { .. })
    }

    /// Sets the `ext` block of a folder or playlist.
    #[must_use]
    pub fn with_ext(mut self, new_ext: Option<Ext>) -> Self {
        match &mut self {
            Self::Folder { ext, .. } | Self::Playlist { ext, .. } => *ext = new_ext,
        }
        self
    }

    /// A folder with no `ext`.
    #[must_use]
    pub fn folder(id: String, name: String, children: Vec<Collection>) -> Self {
        Self::Folder {
            id,
            name,
            children,
            ext: None,
        }
    }

    /// A playlist with no `ext`.
    #[must_use]
    pub fn playlist(id: String, name: String, tracks: Vec<String>) -> Self {
        Self::Playlist {
            id,
            name,
            tracks,
            ext: None,
        }
    }
}
