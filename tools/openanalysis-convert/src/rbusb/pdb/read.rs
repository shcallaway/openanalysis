//! Minimal PDB reader: parses the tables we model into an [`ExportLibrary`].
//!
//! Used to extract golden fixtures into the model for round-trip testing and
//! as the second half of the write→read→compare gate. Not a general parser —
//! rekordcrate remains the independent validator.

use super::layout::*;
use super::model::*;
use super::{PAGE_HEADER_SIZE, PAGE_SIZE};
use crate::rbusb::error::RbError;

/// Every read is bounds-checked: a truncated or garbage `export.pdb` (what a
/// yanked stick leaves behind) must come back as a parse error, not a panic
/// inside the health check.
fn bytes_at(d: &[u8], o: usize, n: usize) -> Result<&[u8], RbError> {
    o.checked_add(n)
        .and_then(|end| d.get(o..end))
        .ok_or_else(|| RbError::Parse(format!("read of {n} bytes at {o:#x} past end of file")))
}
fn byte(d: &[u8], o: usize) -> Result<u8, RbError> {
    Ok(bytes_at(d, o, 1)?[0])
}
fn u16_at(d: &[u8], o: usize) -> Result<u16, RbError> {
    let b = bytes_at(d, o, 2)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}
fn u32_at(d: &[u8], o: usize) -> Result<u32, RbError> {
    let b = bytes_at(d, o, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Decode a DeviceSQL string at `o`. Returns the string.
fn dsql(d: &[u8], o: usize) -> Result<DString, RbError> {
    let h = byte(d, o)?;
    if h & 1 == 1 {
        let len = ((h >> 1) as usize).saturating_sub(1);
        let bytes = bytes_at(d, o + 1, len)?;
        let text = std::str::from_utf8(bytes)
            .map_err(|e| RbError::Parse(e.to_string()))?
            .to_string();
        return Ok(DString { text, isrc: false });
    }
    let flags = h;
    let length = u16_at(d, o + 1)? as usize;
    let body = bytes_at(d, o + 4, length.saturating_sub(4))?;
    match flags {
        0x40 => Ok(DString {
            text: std::str::from_utf8(body)
                .map_err(|e| RbError::Parse(e.to_string()))?
                .to_string(),
            isrc: false,
        }),
        0x90 => {
            if body.first() == Some(&0x03) && body.len() >= 2 {
                // ISRC oddity: 0x03 magic + NUL-terminated ASCII
                let inner = &body[1..body.len() - 1];
                Ok(DString {
                    text: std::str::from_utf8(inner)
                        .map_err(|e| RbError::Parse(e.to_string()))?
                        .to_string(),
                    isrc: true,
                })
            } else {
                let units: Vec<u16> = body
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                Ok(DString {
                    text: String::from_utf16(&units).map_err(|e| RbError::Parse(e.to_string()))?,
                    isrc: false,
                })
            }
        }
        other => Err(RbError::Parse(format!(
            "unsupported DeviceSQLString flags {other:#x}"
        ))),
    }
}

/// Rows a page's header claims (0 for index/sentinel pages) alongside the
/// row offsets its presence bits actually surface. The two only diverge on
/// pages modified after a fresh write — Rekordbox clears presence bits to
/// mark deleted rows; our writer never does.
fn page_claimed_and_rows(data: &[u8], page_idx: u32) -> Result<(usize, Vec<usize>), RbError> {
    let o = page_idx as usize * PAGE_SIZE;
    bytes_at(data, o, PAGE_SIZE)?;
    let nrs = byte(data, o + OFF_PAGE_NUM_ROWS_SMALL)? as u16;
    let flags = byte(data, o + OFF_PAGE_FLAGS)?;
    let nrl = u16_at(data, o + OFF_PAGE_NUM_ROWS_LARGE)?;
    let n = if nrl > nrs && nrl != 0x1fff { nrl } else { nrs } as usize;
    if n == 0 || flags & PAGE_FLAG_NO_ROWS != 0 {
        return Ok((0, vec![]));
    }
    let heap = o + PAGE_HEADER_SIZE;
    let end = o + PAGE_SIZE;
    let mut out = Vec::with_capacity(n);
    let groups = n.div_ceil(16);
    for g in 0..groups {
        // The row-group footers grow down from the page end.
        let flags_off = end
            .checked_sub(g * 36 + 4)
            .filter(|&f| f >= heap)
            .ok_or_else(|| RbError::Parse(format!("page {page_idx}: {n} rows do not fit")))?;
        let presence = u16_at(data, flags_off)?;
        for i in 0..16.min(n - g * 16) {
            if presence & (1 << i) != 0 {
                out.push(heap + u16_at(data, flags_off - 2 * (i + 1))? as usize);
            }
        }
    }
    Ok((n, out))
}

/// Row offsets (absolute file offsets) of all present rows of a page.
fn page_rows(data: &[u8], page_idx: u32) -> Result<Vec<usize>, RbError> {
    Ok(page_claimed_and_rows(data, page_idx)?.1)
}

/// Row accounting for one data page: header claim vs presence-bit reality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageAudit {
    pub page_type: u32,
    pub page: u32,
    pub claimed: usize,
    pub surfaced: usize,
}

impl PageAudit {
    pub fn shortfall(&self) -> usize {
        self.claimed.saturating_sub(self.surfaced)
    }
}

/// Audit every data page of every table: does each page surface as many rows
/// as its header claims? A shortfall is post-write modification (deleted rows
/// or a mangled footer) — a freshly written export never has one.
pub fn audit_pages(data: &[u8]) -> Result<Vec<PageAudit>, RbError> {
    let num_tables = u32_at(data, OFF_FILE_NUM_TABLES)?;
    let mut audits = Vec::new();
    let mut off = OFF_FILE_TABLE_LIST;
    for _ in 0..num_tables {
        let (pt, first, last) = (
            u32_at(data, off)?,
            u32_at(data, off + 8)?,
            u32_at(data, off + 12)?,
        );
        off += FILE_TABLE_ENTRY_SIZE;
        let mut idx = first;
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert(idx) {
                return Err(RbError::Parse(format!("page loop in table {pt}")));
            }
            let page_end = (idx as usize + 1) * PAGE_SIZE;
            if page_end > data.len() {
                return Err(RbError::Parse(format!(
                    "table {pt}: page {idx} lies past end of file"
                )));
            }
            let (claimed, rows) = page_claimed_and_rows(data, idx)?;
            if claimed > 0 {
                audits.push(PageAudit {
                    page_type: pt,
                    page: idx,
                    claimed,
                    surfaced: rows.len(),
                });
            }
            if idx == last {
                break;
            }
            idx = u32_at(data, idx as usize * PAGE_SIZE + OFF_PAGE_NEXT)?;
        }
    }
    Ok(audits)
}

/// All data-page row offsets for the table with the given page type.
fn table_rows(data: &[u8], page_type: u32) -> Result<Vec<usize>, RbError> {
    let num_tables = u32_at(data, OFF_FILE_NUM_TABLES)?;
    let mut off = OFF_FILE_TABLE_LIST;
    for _ in 0..num_tables {
        let (pt, _ec, first, last) = (
            u32_at(data, off)?,
            u32_at(data, off + 4)?,
            u32_at(data, off + 8)?,
            u32_at(data, off + 12)?,
        );
        off += FILE_TABLE_ENTRY_SIZE;
        if pt != page_type {
            continue;
        }
        let mut rows = vec![];
        let mut idx = first;
        let mut seen = std::collections::HashSet::new();
        loop {
            if !seen.insert(idx) {
                return Err(RbError::Parse(format!("page loop in table {page_type}")));
            }
            rows.extend(page_rows(data, idx)?);
            if idx == last {
                break;
            }
            idx = u32_at(data, idx as usize * PAGE_SIZE + OFF_PAGE_NEXT)?;
        }
        return Ok(rows);
    }
    Err(RbError::Parse(format!("table {page_type} not found")))
}

fn read_track(d: &[u8], r: usize) -> Result<TrackRow, RbError> {
    let s = |i: usize| -> Result<DString, RbError> {
        debug_assert!(i < TRACK_NUM_STRINGS);
        let ofs = u16_at(d, r + TRACK_OFF_STRINGS + 2 * i)? as usize;
        dsql(d, r + ofs)
    };
    Ok(TrackRow {
        index_shift: u16_at(d, r + TRACK_OFF_INDEX_SHIFT)?,
        bitmask: u32_at(d, r + TRACK_OFF_BITMASK)?,
        sample_rate: u32_at(d, r + TRACK_OFF_SAMPLE_RATE)?,
        composer_id: u32_at(d, r + TRACK_OFF_COMPOSER_ID)?,
        file_size: u32_at(d, r + TRACK_OFF_FILE_SIZE)?,
        unknown2: u32_at(d, r + TRACK_OFF_UNKNOWN2)?,
        // unknown3 (r+0x18, u16) and unknown4 (r+0x1a, u16) are re-derived on write
        artwork_id: u32_at(d, r + TRACK_OFF_ARTWORK_ID)?,
        key_id: u32_at(d, r + TRACK_OFF_KEY_ID)?,
        orig_artist_id: u32_at(d, r + TRACK_OFF_ORIG_ARTIST_ID)?,
        label_id: u32_at(d, r + TRACK_OFF_LABEL_ID)?,
        remixer_id: u32_at(d, r + TRACK_OFF_REMIXER_ID)?,
        bitrate: u32_at(d, r + TRACK_OFF_BITRATE)?,
        track_number: u32_at(d, r + TRACK_OFF_TRACK_NUMBER)?,
        tempo: u32_at(d, r + TRACK_OFF_TEMPO)?,
        genre_id: u32_at(d, r + TRACK_OFF_GENRE_ID)?,
        album_id: u32_at(d, r + TRACK_OFF_ALBUM_ID)?,
        artist_id: u32_at(d, r + TRACK_OFF_ARTIST_ID)?,
        id: u32_at(d, r + TRACK_OFF_ID)?,
        disc_number: u16_at(d, r + TRACK_OFF_DISC_NUMBER)?,
        play_count: u16_at(d, r + TRACK_OFF_PLAY_COUNT)?,
        year: u16_at(d, r + TRACK_OFF_YEAR)?,
        sample_depth: u16_at(d, r + TRACK_OFF_SAMPLE_DEPTH)?,
        duration: u16_at(d, r + TRACK_OFF_DURATION)?,
        // unknown5 (r+0x56) constant 41
        color: byte(d, r + TRACK_OFF_COLOR)?,
        rating: byte(d, r + TRACK_OFF_RATING)?,
        unknown6: u16_at(d, r + TRACK_OFF_UNKNOWN6)?,
        unknown7: u16_at(d, r + TRACK_OFF_UNKNOWN7)?,
        isrc: s(0)?,
        unknown_string1: s(1)?,
        unknown_string2: s(2)?,
        unknown_string3: s(3)?,
        unknown_string4: s(4)?,
        message: s(5)?,
        kuvo_public: s(6)?,
        autoload_hotcues: s(7)?,
        unknown_string5: s(8)?,
        unknown_string6: s(9)?,
        date_added: s(10)?,
        release_date: s(11)?,
        mix_name: s(12)?,
        unknown_string7: s(13)?,
        analyze_path: s(14)?,
        analyze_date: s(15)?,
        comment: s(16)?,
        title: s(17)?,
        unknown_string8: s(18)?,
        filename: s(19)?,
        file_path: s(20)?,
    })
}

/// Parse an export.pdb into the model. Tables we don't model are skipped.
pub fn read_export_pdb(data: &[u8]) -> Result<ExportLibrary, RbError> {
    let mut lib = ExportLibrary::default();

    for r in table_rows(data, super::PT_TRACKS)? {
        lib.tracks.push(read_track(data, r)?);
    }
    for r in table_rows(data, super::PT_GENRES)? {
        lib.genres.push(NamedRow {
            id: u32_at(data, r)?,
            name: dsql(data, r + 4)?,
        });
    }
    for r in table_rows(data, super::PT_ARTISTS)? {
        let subtype = u16_at(data, r)?;
        let ofs = if subtype == 0x64 {
            u16_at(data, r + 10)? as usize
        } else {
            byte(data, r + 9)? as usize
        };
        lib.artists.push(ArtistRow {
            index_shift: u16_at(data, r + 2)?,
            id: u32_at(data, r + 4)?,
            name: dsql(data, r + ofs)?,
        });
    }
    for r in table_rows(data, super::PT_ALBUMS)? {
        let ofs = byte(data, r + 21)? as usize;
        lib.albums.push(AlbumRow {
            index_shift: u16_at(data, r + 2)?,
            artist_id: u32_at(data, r + 8)?,
            id: u32_at(data, r + 12)?,
            name: dsql(data, r + ofs)?,
        });
    }
    for r in table_rows(data, super::PT_KEYS)? {
        lib.keys.push(KeyRow {
            id: u32_at(data, r)?,
            id2: u32_at(data, r + 4)?,
            name: dsql(data, r + 8)?,
        });
    }
    for r in table_rows(data, super::PT_COLORS)? {
        lib.colors.push(ColorRow {
            unknown2: byte(data, r + 4)?,
            color: byte(data, r + 5)?,
            name: dsql(data, r + 8)?,
        });
    }
    for r in table_rows(data, super::PT_PLAYLIST_TREE)? {
        lib.playlist_tree.push(PlaylistTreeRow {
            parent_id: u32_at(data, r)?,
            sort_order: u32_at(data, r + 8)?,
            id: u32_at(data, r + 12)?,
            is_folder: u32_at(data, r + 16)? != 0,
            name: dsql(data, r + 20)?,
        });
    }
    for r in table_rows(data, super::PT_PLAYLIST_ENTRIES)? {
        lib.playlist_entries.push(PlaylistEntryRow {
            entry_index: u32_at(data, r)?,
            track_id: u32_at(data, r + 4)?,
            playlist_id: u32_at(data, r + 8)?,
        });
    }
    for r in table_rows(data, super::PT_ARTWORK)? {
        lib.artworks.push(ArtworkRow {
            id: u32_at(data, r)?,
            path: dsql(data, r + 4)?,
        });
    }
    for r in table_rows(data, super::PT_COLUMNS)? {
        let raw = dsql(data, r + 4)?.text;
        let name = raw
            .trim_start_matches('\u{fffa}')
            .trim_end_matches('\u{fffb}')
            .to_string();
        lib.columns.push(ColumnRow {
            id: u16_at(data, r)?,
            unknown0: u16_at(data, r + 2)?,
            name,
        });
    }
    Ok(lib)
}
