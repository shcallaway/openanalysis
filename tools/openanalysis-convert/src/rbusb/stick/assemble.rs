//! Sequential PDB assembly: worker outputs into an [`ExportLibrary`] —
//! track rows, interned lookup tables, and flat playlists. Walks tracks in
//! spec order so IDs and interned rows are deterministic.

use std::collections::BTreeMap;

use super::worker::WorkerOut;
use super::{StickError, StickSpec, StickTrack};
use crate::rbusb::error::RbError;
use crate::rbusb::pdb::{
    AlbumRow, ArtistRow, ArtworkRow, DString, ExportLibrary, KeyRow, NamedRow, PlaylistEntryRow,
    PlaylistTreeRow, TrackRow,
};

/// Interner assigning stable 1-based IDs to non-empty names.
struct Interner {
    map: BTreeMap<String, u32>,
}

impl Interner {
    fn new() -> Self {
        Self {
            map: BTreeMap::new(),
        }
    }
    fn intern(&mut self, name: &str) -> u32 {
        let name = name.trim();
        if name.is_empty() {
            return 0;
        }
        let next = self.map.len() as u32 + 1;
        *self.map.entry(name.to_string()).or_insert(next)
    }
    fn rows(&self) -> Vec<(u32, String)> {
        let mut v: Vec<(u32, String)> = self.map.iter().map(|(n, id)| (*id, n.clone())).collect();
        v.sort_by_key(|(id, _)| *id);
        v
    }
}

/// Everything the assembly pass produces: the library to serialize, the
/// per-file ANLZ hashes for the tamper seal, and the export counters.
pub(super) struct Assembled {
    pub(super) lib: ExportLibrary,
    /// Stick-relative ANLZ path (no leading slash) → hex SHA-256.
    pub(super) anlz_sha256: BTreeMap<String, String>,
    /// Stick-relative path (no leading slash) and bytes of every artwork image to write.
    pub(super) artwork: Vec<(String, Vec<u8>)>,
    pub(super) with_grid: usize,
    pub(super) errors: Vec<StickError>,
}

/// Build the [`ExportLibrary`] from the worker results, in spec track order
/// (interner IDs depend on first-encounter order, so this must stay
/// sequential to keep the PDB deterministic).
pub(super) fn assemble_library(
    spec: &StickSpec,
    tracks: &[StickTrack],
    results: Vec<Result<WorkerOut, RbError>>,
) -> Assembled {
    let mut artists = Interner::new();
    let mut albums = Interner::new();
    let mut genres = Interner::new();
    let mut keys = Interner::new();

    let mut lib = ExportLibrary::with_standard_tables();
    let mut uuid_to_id: BTreeMap<String, u32> = BTreeMap::new();
    let mut errors: Vec<StickError> = Vec::new();
    let mut with_grid = 0usize;
    let mut anlz_sha256: BTreeMap<String, String> = BTreeMap::new();
    // One artwork row per (album, picture): equal pictures on one album share a row.
    let mut artwork: Vec<(String, Vec<u8>)> = Vec::new();
    let mut artwork_ids: BTreeMap<(String, [u8; 32]), u32> = BTreeMap::new();

    for (i, (t, result)) in tracks.iter().zip(results).enumerate() {
        match result {
            Ok(o) => {
                let id = i as u32 + 1;
                let anlz_rel = &o.anlz_rel_dir[1..];
                anlz_sha256.insert(format!("{anlz_rel}/ANLZ0000.DAT"), o.dat_sha256.clone());
                anlz_sha256.insert(format!("{anlz_rel}/ANLZ0000.EXT"), o.ext_sha256.clone());
                if let Some(sha) = &o.ex2_sha256 {
                    anlz_sha256.insert(format!("{anlz_rel}/ANLZ0000.2EX"), sha.clone());
                }
                let artwork_id = o.cover.as_ref().map_or(0, |c| {
                    let key = (t.album.trim().to_string(), c.picture_sha256);
                    *artwork_ids.entry(key).or_insert_with(|| {
                        let n = lib.artworks.len() as u32 + 1;
                        let dir = format!("PIONEER/Artwork/{:05}", 1);
                        artwork.push((format!("{dir}/a{n}.jpg"), c.small.clone()));
                        artwork.push((format!("{dir}/a{n}_m.jpg"), c.medium.clone()));
                        lib.artworks.push(ArtworkRow {
                            id: n,
                            path: DString::new(format!("/{dir}/a{n}.jpg")),
                        });
                        n
                    })
                });
                let row = TrackRow {
                    artwork_id,
                    id,
                    index_shift: (i as u16).wrapping_mul(32),
                    sample_rate: o.sample_rate,
                    file_size: o.file_size,
                    bitrate: t.bitrate_kbps.or(o.bitrate_kbps).unwrap_or(0),
                    track_number: t.track_number,
                    tempo: o
                        .grid_tempo
                        .map(u32::from)
                        .or_else(|| t.bpm.map(|b| (b * 100.0).round() as u32))
                        .unwrap_or(0),
                    genre_id: genres.intern(&t.genre),
                    album_id: albums.intern(&t.album),
                    artist_id: artists.intern(&t.artist),
                    key_id: keys.intern(&t.key),
                    year: t.year,
                    duration: o.duration.round() as u16,
                    disc_number: t.disc_number,
                    comment: DString::new(t.comment.clone()),
                    date_added: DString::new(
                        t.date_added
                            .clone()
                            .unwrap_or_else(|| spec.date_added.clone()),
                    ),
                    analyze_path: DString::new(format!("{}/ANLZ0000.DAT", o.anlz_rel_dir)),
                    analyze_date: DString::new(spec.date_added.clone()),
                    title: DString::new(t.title.clone()),
                    filename: DString::new(o.filename),
                    file_path: DString::new(o.rel_audio),
                    ..TrackRow::default()
                };
                uuid_to_id.insert(t.uuid.clone(), row.id);
                lib.tracks.push(row);
                if o.has_grid {
                    with_grid += 1;
                }
            }
            Err(e) => errors.push(StickError {
                uuid: t.uuid.clone(),
                message: e.to_string(),
            }),
        }
    }

    // Lookup tables
    lib.genres = genres
        .rows()
        .into_iter()
        .map(|(id, name)| NamedRow {
            id,
            name: DString::new(name),
        })
        .collect();
    lib.artists = artists
        .rows()
        .into_iter()
        .map(|(id, name)| ArtistRow {
            id,
            index_shift: ((id - 1) * 32) as u16,
            name: DString::new(name),
        })
        .collect();
    lib.albums = albums
        .rows()
        .into_iter()
        .map(|(id, name)| AlbumRow {
            id,
            index_shift: ((id - 1) * 32) as u16,
            artist_id: 0,
            name: DString::new(name),
        })
        .collect();
    lib.keys = keys
        .rows()
        .into_iter()
        .map(|(id, name)| KeyRow {
            id,
            id2: id,
            name: DString::new(name),
        })
        .collect();

    // Playlists and folders. A folder comes before its children, so a parent's id is
    // known when a child is reached; sort order counts siblings.
    let mut next_order: BTreeMap<u32, u32> = BTreeMap::new();
    for (pi, pl) in spec.playlists.iter().enumerate() {
        let playlist_id = pi as u32 + 1;
        let parent_id = pl.parent.map_or(0, |p| p as u32 + 1);
        let order = next_order.entry(parent_id).or_insert(0);
        lib.playlist_tree.push(PlaylistTreeRow {
            id: playlist_id,
            parent_id,
            sort_order: *order,
            is_folder: pl.is_folder,
            name: DString::new(pl.name.clone()),
        });
        *order += 1;
        let mut entry_index = 1u32;
        for uuid in pl.track_uuids.iter().filter(|_| !pl.is_folder) {
            if let Some(&track_id) = uuid_to_id.get(uuid) {
                lib.playlist_entries.push(PlaylistEntryRow {
                    entry_index,
                    track_id,
                    playlist_id,
                });
                entry_index += 1;
            }
        }
    }

    Assembled {
        lib,
        anlz_sha256,
        artwork,
        with_grid,
        errors,
    }
}
