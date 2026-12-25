//! Logical model of everything we read from / write to an export.pdb.
//!
//! Unknown-but-observed fields are carried in the model (with the constants
//! Rekordbox 7.2 writes as defaults) so that a golden file can round-trip
//! through the model without loss of row content.

/// A DeviceSQL string, tracking whether it uses the ISRC encoding oddity.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DString {
    pub text: String,
    pub isrc: bool,
}

impl DString {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            isrc: false,
        }
    }
    pub fn empty() -> Self {
        Self::default()
    }
}

impl From<&str> for DString {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRow {
    pub id: u32,
    pub index_shift: u16,
    pub bitmask: u32,
    pub sample_rate: u32,
    pub composer_id: u32,
    pub file_size: u32,
    pub unknown2: u32,
    pub artwork_id: u32,
    pub key_id: u32,
    pub orig_artist_id: u32,
    pub label_id: u32,
    pub remixer_id: u32,
    pub bitrate: u32,
    pub track_number: u32,
    /// Tempo in centi-BPM.
    pub tempo: u32,
    pub genre_id: u32,
    pub album_id: u32,
    pub artist_id: u32,
    pub disc_number: u16,
    pub play_count: u16,
    pub year: u16,
    pub sample_depth: u16,
    /// Duration in whole seconds.
    pub duration: u16,
    pub color: u8,
    pub rating: u8,
    pub unknown6: u16,
    pub unknown7: u16,
    // String fields, in on-disk pointer order.
    pub isrc: DString,
    pub unknown_string1: DString,
    pub unknown_string2: DString,
    pub unknown_string3: DString,
    pub unknown_string4: DString,
    pub message: DString,
    pub kuvo_public: DString,
    pub autoload_hotcues: DString,
    pub unknown_string5: DString,
    pub unknown_string6: DString,
    pub date_added: DString,
    pub release_date: DString,
    pub mix_name: DString,
    pub unknown_string7: DString,
    pub analyze_path: DString,
    pub analyze_date: DString,
    pub comment: DString,
    pub title: DString,
    pub unknown_string8: DString,
    pub filename: DString,
    pub file_path: DString,
}

impl Default for TrackRow {
    fn default() -> Self {
        // Constants as observed in Rekordbox 7.2 golden exports.
        Self {
            id: 0,
            index_shift: 0,
            bitmask: 0xc0700,
            sample_rate: 44100,
            composer_id: 0,
            file_size: 0,
            unknown2: 0,
            artwork_id: 0,
            key_id: 0,
            orig_artist_id: 0,
            label_id: 0,
            remixer_id: 0,
            bitrate: 0,
            track_number: 0,
            tempo: 0,
            genre_id: 0,
            album_id: 0,
            artist_id: 0,
            disc_number: 0,
            play_count: 0,
            year: 0,
            sample_depth: 16,
            duration: 0,
            color: 0,
            rating: 0,
            unknown6: 1,
            unknown7: 3,
            // An empty ISRC encodes identically to a plain empty string, so
            // the flag is only meaningful when non-empty.
            isrc: DString::empty(),
            unknown_string1: DString::empty(),
            unknown_string2: DString::new("4"),
            unknown_string3: DString::new("4"),
            unknown_string4: DString::empty(),
            message: DString::empty(),
            kuvo_public: DString::new("ON"),
            autoload_hotcues: DString::new("ON"),
            unknown_string5: DString::empty(),
            unknown_string6: DString::empty(),
            date_added: DString::empty(),
            release_date: DString::empty(),
            mix_name: DString::empty(),
            unknown_string7: DString::empty(),
            analyze_path: DString::empty(),
            analyze_date: DString::empty(),
            comment: DString::empty(),
            title: DString::empty(),
            unknown_string8: DString::empty(),
            filename: DString::empty(),
            file_path: DString::empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedRow {
    pub id: u32,
    pub name: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistRow {
    pub id: u32,
    pub index_shift: u16,
    pub name: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumRow {
    pub id: u32,
    pub index_shift: u16,
    pub artist_id: u32,
    pub name: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRow {
    pub id: u32,
    pub id2: u32,
    pub name: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorRow {
    pub unknown2: u8,
    pub color: u8,
    pub name: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistTreeRow {
    pub id: u32,
    pub parent_id: u32,
    pub sort_order: u32,
    /// Raw on-disk flag: 1 = folder, 0 = playlist.
    pub is_folder: bool,
    pub name: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistEntryRow {
    pub entry_index: u32,
    pub track_id: u32,
    pub playlist_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkRow {
    pub id: u32,
    pub path: DString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnRow {
    pub id: u16,
    pub unknown0: u16,
    /// Name WITHOUT the U+FFFA/U+FFFB annotation wrappers (added on write).
    pub name: String,
}

/// The 27 browse-column entries Rekordbox 7.2 writes, in order.
pub const STANDARD_COLUMNS: [(u16, u16, &str); 27] = [
    (1, 0x0080, "GENRE"),
    (2, 0x0081, "ARTIST"),
    (3, 0x0082, "ALBUM"),
    (4, 0x0083, "TRACK"),
    (5, 0x0085, "BPM"),
    (6, 0x0086, "RATING"),
    (7, 0x0087, "YEAR"),
    (8, 0x0088, "REMIXER"),
    (9, 0x0089, "LABEL"),
    (10, 0x008a, "ORIGINAL ARTIST"),
    (11, 0x008b, "KEY"),
    (12, 0x008d, "CUE"),
    (13, 0x008e, "COLOR"),
    (14, 0x0092, "TIME"),
    (15, 0x0093, "BITRATE"),
    (16, 0x0094, "FILE NAME"),
    (17, 0x0084, "PLAYLIST"),
    (18, 0x0098, "HOT CUE BANK"),
    (19, 0x0095, "HISTORY"),
    (20, 0x0091, "SEARCH"),
    (21, 0x0096, "COMMENTS"),
    (22, 0x008c, "DATE ADDED"),
    (23, 0x0097, "DJ PLAY COUNT"),
    (24, 0x0090, "FOLDER"),
    (25, 0x00a1, "DEFAULT"),
    (26, 0x00a2, "ALPHABET"),
    (27, 0x00aa, "MATCHING"),
];

/// The 8 standard color rows Rekordbox writes.
pub const STANDARD_COLORS: [(u8, &str); 8] = [
    (1, "Pink"),
    (2, "Red"),
    (3, "Orange"),
    (4, "Yellow"),
    (5, "Green"),
    (6, "Aqua"),
    (7, "Blue"),
    (8, "Purple"),
];

/// Everything needed to produce an export.pdb.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportLibrary {
    pub tracks: Vec<TrackRow>,
    pub genres: Vec<NamedRow>,
    pub artists: Vec<ArtistRow>,
    pub albums: Vec<AlbumRow>,
    pub keys: Vec<KeyRow>,
    pub colors: Vec<ColorRow>,
    pub playlist_tree: Vec<PlaylistTreeRow>,
    pub playlist_entries: Vec<PlaylistEntryRow>,
    pub artworks: Vec<ArtworkRow>,
    pub columns: Vec<ColumnRow>,
}

impl ExportLibrary {
    /// Standard colors + columns filled in; content tables empty.
    pub fn with_standard_tables() -> Self {
        Self {
            colors: STANDARD_COLORS
                .iter()
                .map(|&(c, name)| ColorRow {
                    unknown2: c,
                    color: c,
                    name: DString::new(name),
                })
                .collect(),
            columns: STANDARD_COLUMNS
                .iter()
                .map(|&(id, unknown0, name)| ColumnRow {
                    id,
                    unknown0,
                    name: name.to_string(),
                })
                .collect(),
            ..Self::default()
        }
    }
}
