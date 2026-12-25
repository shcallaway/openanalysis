//! export.pdb writer: serializes an [`ExportLibrary`] into a complete PDB
//! file, byte-layout-compatible with Rekordbox 7.2 exports.
//!
//! Layout rules derived from the golden fixtures:
//! - page 0: file header + table list (20 tables, fixed order).
//! - per table: one sentinel/index page (flags 0x64, 1004 free index slots),
//!   zero or more data pages (flags 0x24), and one blank "empty candidate"
//!   page (zero-filled).
//! - heap rows are padded to 4-byte alignment; row-offset groups of 16 grow
//!   backwards from the page end (16 u16 offsets + presence bits + 0xffff).
//! - free_size = 4056 - used - footer_bytes.

use super::layout;
use super::model::*;
use super::{NIL_PAGE, PAGE_DATA_SIZE, PAGE_HEADER_SIZE, PAGE_SIZE, TABLE_TYPES};

/// Menu-configuration rows for table 17, verbatim from the golden fixtures
/// (byte-identical across golden-v1/v2 — library-independent boilerplate).
///
/// Tables 17/18 configure which browse menus the player offers; rekordcrate
/// PR #208 decodes the 8-byte row shape as roughly {category_id: u16,
/// content_id: u16, kind: u8, visibility: u8, sort_order: u16} and verified
/// on a CDJ-350 that flipping visibility changes the browse screen. Our
/// exports used to leave 17/18/History empty — the XDJ-RX3 mounted such
/// sticks, opened the database, and refused to surface the library
/// (GOLDEN, 2026-08-02). Golden bytes, no innovation.
const MENU_ROWS_17: [[u8; 8]; 22] = [
    [0x01, 0x00, 0x01, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x05, 0x00, 0x06, 0x00, 0x05, 0x01, 0x00, 0x00],
    [0x06, 0x00, 0x07, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x07, 0x00, 0x08, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x08, 0x00, 0x09, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x09, 0x00, 0x0a, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x0a, 0x00, 0x0b, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x0d, 0x00, 0x0f, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x0e, 0x00, 0x13, 0x00, 0x04, 0x01, 0x00, 0x00],
    [0x0f, 0x00, 0x14, 0x00, 0x06, 0x01, 0x00, 0x00],
    [0x10, 0x00, 0x15, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x12, 0x00, 0x17, 0x00, 0x63, 0x01, 0x00, 0x00],
    [0x02, 0x00, 0x02, 0x00, 0x02, 0x00, 0x01, 0x00],
    [0x03, 0x00, 0x03, 0x00, 0x03, 0x00, 0x02, 0x00],
    [0x04, 0x00, 0x04, 0x00, 0x01, 0x00, 0x03, 0x00],
    [0x0b, 0x00, 0x0c, 0x00, 0x63, 0x00, 0x04, 0x00],
    [0x11, 0x00, 0x05, 0x00, 0x63, 0x00, 0x05, 0x00],
    [0x13, 0x00, 0x16, 0x00, 0x63, 0x00, 0x06, 0x00],
    [0x14, 0x00, 0x12, 0x00, 0x63, 0x00, 0x07, 0x00],
    [0x1b, 0x00, 0x1a, 0x00, 0x63, 0x02, 0x08, 0x00],
    [0x18, 0x00, 0x11, 0x00, 0x63, 0x00, 0x09, 0x00],
    [0x16, 0x00, 0x1b, 0x00, 0x63, 0x00, 0x0a, 0x00],
];

/// Menu-configuration rows for table 18 (see [`MENU_ROWS_17`]).
const MENU_ROWS_18: [[u8; 8]; 17] = [
    [0x01, 0x00, 0x06, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x15, 0x00, 0x07, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x0e, 0x00, 0x08, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x08, 0x00, 0x09, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x09, 0x00, 0x0a, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x0a, 0x00, 0x0b, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x0f, 0x00, 0x0d, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x0d, 0x00, 0x0f, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x17, 0x00, 0x10, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x16, 0x00, 0x11, 0x00, 0x01, 0x00, 0x00, 0x00],
    [0x19, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00],
    [0x1a, 0x00, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00],
    [0x02, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00, 0x00],
    [0x03, 0x00, 0x03, 0x00, 0x00, 0x04, 0x00, 0x00],
    [0x05, 0x00, 0x04, 0x00, 0x00, 0x05, 0x00, 0x00],
    [0x06, 0x00, 0x05, 0x00, 0x00, 0x06, 0x00, 0x00],
    [0x0b, 0x00, 0x0c, 0x00, 0x00, 0x07, 0x00, 0x00],
];

/// The single History (table 19) seed row, verbatim from golden-v1.
///
/// XDJ hardware testing (rhythmbox-to-pioneer-xdj-exporter, PIONEER.md)
/// found history tables with no rows make the whole stick NOT RECOGNIZED,
/// while "content doesn't need to match the exported tracks" — so the
/// embedded date string ("2026-07-26", golden's export day) and count are
/// cosmetic. Golden claims 23 rows with 22 deleted; we write the one present
/// row honestly (1 claimed, 1 present) so our own page audit stays clean.
const HISTORY_ROW: [u8; 40] = [
    0x80, 0x02, 0xc0, 0x02, 0x16, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x17, 0x32, 0x30, 0x32,
    0x36, 0x2d, 0x30, 0x37, 0x2d, 0x32, 0x36, 0x19, 0x1e, 0x0b, 0x31, 0x30, 0x30, 0x30, 0x03, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Encode a DeviceSQL string.
pub fn encode_dsql(s: &DString) -> Vec<u8> {
    let mut out = Vec::new();
    if s.isrc && !s.text.is_empty() {
        // ISRC oddity: long form, flags 0x90, 0x03 magic + NUL-terminated ASCII
        let body_len = s.text.len() + 2; // magic + NUL
        out.push(0x90);
        put_u16(&mut out, (body_len + 4) as u16);
        out.push(0);
        out.push(0x03);
        out.extend_from_slice(s.text.as_bytes());
        out.push(0);
        return out;
    }
    let len = s.text.len();
    if s.text.is_ascii() && len <= 126 {
        out.push((((len + 1) << 1) | 1) as u8);
        out.extend_from_slice(s.text.as_bytes());
    } else if s.text.is_ascii() {
        out.push(0x40);
        put_u16(&mut out, (len + 4) as u16);
        out.push(0);
        out.extend_from_slice(s.text.as_bytes());
    } else {
        let units: Vec<u16> = s.text.encode_utf16().collect();
        out.push(0x90);
        put_u16(&mut out, (units.len() * 2 + 4) as u16);
        out.push(0);
        for u in units {
            put_u16(&mut out, u);
        }
    }
    out
}

/// Whether the string will use the long (non-ShortASCII) encoding.
fn is_long(s: &DString) -> bool {
    (s.isrc && !s.text.is_empty()) || !s.text.is_ascii() || s.text.len() > 126
}

/// Pad `out` with zeros so that a long-form string starts 4-aligned
/// (relative to row start), mirroring Rekordbox's layout.
fn pad_for_string(out: &mut Vec<u8>, s: &DString) {
    if is_long(s) {
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
}

fn encode_genre(r: &NamedRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u32(&mut out, r.id);
    out.extend_from_slice(&encode_dsql(&r.name));
    out
}

fn encode_artist(r: &ArtistRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u16(&mut out, 0x60); // subtype: near offset
    put_u16(&mut out, r.index_shift);
    put_u32(&mut out, r.id);
    out.push(3); // unknown1
    let ofs_pos = out.len();
    out.push(0); // ofs_name placeholder
    pad_for_string(&mut out, &r.name);
    let ofs = out.len();
    out[ofs_pos] = ofs as u8;
    out.extend_from_slice(&encode_dsql(&r.name));
    out
}

fn encode_album(r: &AlbumRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u16(&mut out, 0x80); // unknown1
    put_u16(&mut out, r.index_shift);
    put_u32(&mut out, 0); // unknown2
    put_u32(&mut out, r.artist_id);
    put_u32(&mut out, r.id);
    put_u32(&mut out, 0); // unknown3
    out.push(3); // unknown4
    let ofs_pos = out.len();
    out.push(0); // name offset placeholder
    pad_for_string(&mut out, &r.name);
    let ofs = out.len();
    out[ofs_pos] = ofs as u8;
    out.extend_from_slice(&encode_dsql(&r.name));
    out
}

fn encode_key(r: &KeyRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u32(&mut out, r.id);
    put_u32(&mut out, r.id2);
    out.extend_from_slice(&encode_dsql(&r.name));
    out
}

fn encode_color(r: &ColorRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u32(&mut out, 0); // unknown1
    out.push(r.unknown2);
    out.push(r.color);
    put_u16(&mut out, 0); // unknown3
    out.extend_from_slice(&encode_dsql(&r.name));
    out
}

fn encode_playlist_tree(r: &PlaylistTreeRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u32(&mut out, r.parent_id);
    put_u32(&mut out, 0); // unknown
    put_u32(&mut out, r.sort_order);
    put_u32(&mut out, r.id);
    put_u32(&mut out, u32::from(r.is_folder));
    out.extend_from_slice(&encode_dsql(&r.name));
    out
}

fn encode_playlist_entry(r: &PlaylistEntryRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u32(&mut out, r.entry_index);
    put_u32(&mut out, r.track_id);
    put_u32(&mut out, r.playlist_id);
    out
}

fn encode_artwork(r: &ArtworkRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u32(&mut out, r.id);
    out.extend_from_slice(&encode_dsql(&r.path));
    out
}

fn encode_column(r: &ColumnRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u16(&mut out, r.id);
    put_u16(&mut out, r.unknown0);
    let name = DString::new(format!("\u{fffa}{}\u{fffb}", r.name));
    out.extend_from_slice(&encode_dsql(&name));
    out
}

fn encode_track(t: &TrackRow) -> Vec<u8> {
    let mut out = Vec::new();
    put_u16(&mut out, 0x24); // unknown1
    put_u16(&mut out, t.index_shift);
    put_u32(&mut out, t.bitmask);
    put_u32(&mut out, t.sample_rate);
    put_u32(&mut out, t.composer_id);
    put_u32(&mut out, t.file_size);
    put_u32(&mut out, t.unknown2);
    put_u16(&mut out, 60257); // unknown3 (constant in rb7.2 exports)
    put_u16(&mut out, 26632); // unknown4 (constant in rb7.2 exports)
    put_u32(&mut out, t.artwork_id);
    put_u32(&mut out, t.key_id);
    put_u32(&mut out, t.orig_artist_id);
    put_u32(&mut out, t.label_id);
    put_u32(&mut out, t.remixer_id);
    put_u32(&mut out, t.bitrate);
    put_u32(&mut out, t.track_number);
    put_u32(&mut out, t.tempo);
    put_u32(&mut out, t.genre_id);
    put_u32(&mut out, t.album_id);
    put_u32(&mut out, t.artist_id);
    put_u32(&mut out, t.id);
    put_u16(&mut out, t.disc_number);
    put_u16(&mut out, t.play_count);
    put_u16(&mut out, t.year);
    put_u16(&mut out, t.sample_depth);
    put_u16(&mut out, t.duration);
    put_u16(&mut out, 41); // unknown5
    out.push(t.color);
    out.push(t.rating);
    put_u16(&mut out, t.unknown6);
    put_u16(&mut out, t.unknown7);
    debug_assert_eq!(out.len(), layout::TRACK_OFF_STRINGS);

    let strings = [
        &t.isrc,
        &t.unknown_string1,
        &t.unknown_string2,
        &t.unknown_string3,
        &t.unknown_string4,
        &t.message,
        &t.kuvo_public,
        &t.autoload_hotcues,
        &t.unknown_string5,
        &t.unknown_string6,
        &t.date_added,
        &t.release_date,
        &t.mix_name,
        &t.unknown_string7,
        &t.analyze_path,
        &t.analyze_date,
        &t.comment,
        &t.title,
        &t.unknown_string8,
        &t.filename,
        &t.file_path,
    ];
    debug_assert_eq!(strings.len(), layout::TRACK_NUM_STRINGS);
    // Reserve the 21 offset slots, then write strings and backfill offsets.
    let offsets_pos = out.len();
    out.resize(out.len() + 2 * layout::TRACK_NUM_STRINGS, 0);
    for (i, s) in strings.iter().enumerate() {
        pad_for_string(&mut out, s);
        let ofs = out.len() as u16;
        out[offsets_pos + 2 * i..offsets_pos + 2 * i + 2].copy_from_slice(&ofs.to_le_bytes());
        out.extend_from_slice(&encode_dsql(s));
    }
    out
}

/// Footer bytes needed for `n` rows.
fn footer_size(n: usize) -> usize {
    let full = n / 16;
    let rem = n % 16;
    full * 36 + if rem > 0 { 4 + 2 * rem } else { 0 }
}

/// Partition encoded rows into pages, respecting heap+footer capacity.
fn paginate(rows: &[Vec<u8>]) -> Vec<Vec<usize>> {
    let mut pages: Vec<Vec<usize>> = vec![];
    let mut current: Vec<usize> = vec![];
    let mut heap_used = 0usize;
    for (i, row) in rows.iter().enumerate() {
        let padded = row.len().div_ceil(4) * 4;
        let n = current.len() + 1;
        if !current.is_empty() && (n > 255 || heap_used + padded + footer_size(n) > PAGE_DATA_SIZE)
        {
            pages.push(std::mem::take(&mut current));
            heap_used = 0;
        }
        heap_used += padded;
        current.push(i);
    }
    if !current.is_empty() {
        pages.push(current);
    }
    pages
}

/// Render one data page.
fn render_data_page(page_index: u32, page_type: u32, next_page: u32, rows: &[&Vec<u8>]) -> Vec<u8> {
    let mut page = vec![0u8; PAGE_SIZE];
    let mut heap: Vec<u8> = Vec::new();
    let mut offsets: Vec<u16> = Vec::new();
    for row in rows {
        offsets.push(heap.len() as u16);
        heap.extend_from_slice(row);
        while !heap.len().is_multiple_of(4) {
            heap.push(0);
        }
    }
    let n = rows.len();
    let used = heap.len();
    let footer = footer_size(n);
    assert!(
        PAGE_HEADER_SIZE + used <= PAGE_SIZE - footer,
        "page overflow"
    );
    let free = (PAGE_DATA_SIZE - used - footer) as u16;

    // header
    let mut h = Vec::with_capacity(PAGE_HEADER_SIZE);
    put_u32(&mut h, 0); // magic
    put_u32(&mut h, page_index);
    put_u32(&mut h, page_type);
    debug_assert_eq!(h.len(), layout::OFF_PAGE_NEXT);
    put_u32(&mut h, next_page);
    debug_assert_eq!(h.len(), layout::OFF_PAGE_SEQ);
    put_u32(&mut h, layout::PAGE_SEQ_INITIAL); // sequence (players mutate in place; seal pins it)
    put_u32(&mut h, 0); // unknown2
    debug_assert_eq!(h.len(), layout::OFF_PAGE_NUM_ROWS_SMALL);
    h.push(n as u8); // num_rows_small
    h.push(0); // unknown3
    h.push(0); // unknown4
    debug_assert_eq!(h.len(), layout::OFF_PAGE_FLAGS);
    h.push(layout::PAGE_FLAGS_DATA); // page_flags
    put_u16(&mut h, free);
    put_u16(&mut h, used as u16);
    put_u16(&mut h, n as u16); // unknown5 (mirrors row count in fresh exports)
    debug_assert_eq!(h.len(), layout::OFF_PAGE_NUM_ROWS_LARGE);
    put_u16(&mut h, 0); // num_rows_large
    put_u16(&mut h, 0); // unknown6
    put_u16(&mut h, 0); // unknown7
    debug_assert_eq!(h.len(), PAGE_HEADER_SIZE);
    page[..PAGE_HEADER_SIZE].copy_from_slice(&h);
    page[PAGE_HEADER_SIZE..PAGE_HEADER_SIZE + used].copy_from_slice(&heap);

    // footer: groups of 16 growing backwards from page end
    for g in 0..n.div_ceil(16) {
        let rows_in_group = 16.min(n - g * 16);
        let gend = PAGE_SIZE - g * 36;
        let flags_off = gend - 4;
        let mut presence: u16 = 0;
        for i in 0..rows_in_group {
            presence |= 1 << i;
            let pos = flags_off - 2 * (i + 1);
            page[pos..pos + 2].copy_from_slice(&offsets[g * 16 + i].to_le_bytes());
        }
        page[flags_off..flags_off + 2].copy_from_slice(&presence.to_le_bytes());
        page[flags_off + 2..flags_off + 4].copy_from_slice(&0xffffu16.to_le_bytes());
    }
    page
}

/// Render a sentinel (index) page. `num_data_pages` shapes the multi-page
/// markers: Rekordbox stamps a table that overflowed one data page with
/// `unknown7 = data pages - 1` and zeroes the index head's trailing u16
/// (0x1fff on single-page tables). Golden shows exactly this on its Tracks
/// table, and the 2026-08-05 XDJ-RX3 bisection shipped these markers on the
/// accepted hybrid — every prior export (empty markers on a multi-page
/// Tracks table) was refused.
fn render_sentinel(
    page_index: u32,
    page_type: u32,
    next_page: u32,
    first_data: Option<u32>,
    num_data_pages: usize,
) -> Vec<u8> {
    let multi = num_data_pages > 1;
    let mut page = vec![0u8; PAGE_SIZE];
    let mut h = Vec::with_capacity(PAGE_HEADER_SIZE);
    put_u32(&mut h, 0);
    put_u32(&mut h, page_index);
    put_u32(&mut h, page_type);
    debug_assert_eq!(h.len(), layout::OFF_PAGE_NEXT);
    put_u32(&mut h, next_page);
    debug_assert_eq!(h.len(), layout::OFF_PAGE_SEQ);
    put_u32(&mut h, layout::PAGE_SEQ_INITIAL); // sequence (players mutate in place; seal pins it)
    put_u32(&mut h, 0); // unknown2
    h.push(0); // num_rows_small
    h.push(0);
    h.push(0);
    debug_assert_eq!(h.len(), layout::OFF_PAGE_FLAGS);
    h.push(layout::PAGE_FLAGS_INDEX); // page_flags: index page, no data
    put_u16(&mut h, 0); // free
    put_u16(&mut h, 0); // used
    put_u16(&mut h, 0x1fff); // unknown5
    debug_assert_eq!(h.len(), layout::OFF_PAGE_NUM_ROWS_LARGE);
    put_u16(&mut h, 0x1fff); // num_rows_large sentinel value
    put_u16(&mut h, 1004); // unknown6: free index slots
    put_u16(
        &mut h,
        if multi {
            (num_data_pages - 1) as u16
        } else {
            0
        },
    ); // unknown7
    page[..PAGE_HEADER_SIZE].copy_from_slice(&h);

    // index body: 20-byte head + 1004 free-slot filler entries
    let mut b = Vec::with_capacity(20 + 1004 * 4);
    put_u32(&mut b, page_index);
    put_u32(&mut b, first_data.unwrap_or(NIL_PAGE));
    put_u32(&mut b, NIL_PAGE);
    put_u32(&mut b, 0);
    put_u16(&mut b, 0);
    put_u16(&mut b, if multi { 0 } else { 0x1fff });
    for _ in 0..1004 {
        put_u32(&mut b, 0x1fff_fff8);
    }
    page[PAGE_HEADER_SIZE..PAGE_HEADER_SIZE + b.len()].copy_from_slice(&b);
    page
}

/// Serialize the library into a complete export.pdb byte buffer.
pub fn write_export_pdb(lib: &ExportLibrary) -> Vec<u8> {
    // Encode all rows per table, keyed by page type.
    let rows_for = |pt: u32| -> Vec<Vec<u8>> {
        match pt {
            super::PT_TRACKS => lib.tracks.iter().map(encode_track).collect(),
            super::PT_GENRES => lib.genres.iter().map(encode_genre).collect(),
            super::PT_ARTISTS => lib.artists.iter().map(encode_artist).collect(),
            super::PT_ALBUMS => lib.albums.iter().map(encode_album).collect(),
            super::PT_KEYS => lib.keys.iter().map(encode_key).collect(),
            super::PT_COLORS => lib.colors.iter().map(encode_color).collect(),
            super::PT_PLAYLIST_TREE => lib.playlist_tree.iter().map(encode_playlist_tree).collect(),
            super::PT_PLAYLIST_ENTRIES => lib
                .playlist_entries
                .iter()
                .map(encode_playlist_entry)
                .collect(),
            super::PT_ARTWORK => lib.artworks.iter().map(encode_artwork).collect(),
            super::PT_COLUMNS => lib.columns.iter().map(encode_column).collect(),
            // Player-required boilerplate (menus + history seed) — see the
            // constants above.
            super::PT_MENU_A => MENU_ROWS_17.iter().map(|r| r.to_vec()).collect(),
            super::PT_MENU_B => MENU_ROWS_18.iter().map(|r| r.to_vec()).collect(),
            super::PT_HISTORY => vec![HISTORY_ROW.to_vec()],
            _ => vec![], // remaining bookkeeping tables stay empty
        }
    };

    // First pass: allocate page indices. Page 0 is the file header.
    struct TablePlan {
        page_type: u32,
        sentinel: u32,
        data_pages: Vec<u32>, // parallel to row partitions
        empty_candidate: u32,
        row_partitions: Vec<Vec<usize>>,
        rows: Vec<Vec<u8>>,
    }
    let mut next_page = 1u32;
    let mut plans = Vec::with_capacity(TABLE_TYPES.len());
    for &pt in &TABLE_TYPES {
        let rows = rows_for(pt);
        let partitions = paginate(&rows);
        let sentinel = next_page;
        next_page += 1;
        let data_pages: Vec<u32> = partitions
            .iter()
            .map(|_| {
                let p = next_page;
                next_page += 1;
                p
            })
            .collect();
        let empty_candidate = next_page;
        next_page += 1;
        plans.push(TablePlan {
            page_type: pt,
            sentinel,
            data_pages,
            empty_candidate,
            row_partitions: partitions,
            rows,
        });
    }
    let total_pages = next_page;

    // File header (page 0)
    let mut file = Vec::with_capacity(total_pages as usize * PAGE_SIZE);
    let mut header = Vec::new();
    put_u32(&mut header, 0); // unknown1/signature
    put_u32(&mut header, PAGE_SIZE as u32);
    debug_assert_eq!(header.len(), layout::OFF_FILE_NUM_TABLES);
    put_u32(&mut header, TABLE_TYPES.len() as u32);
    put_u32(&mut header, total_pages); // next_unused_page
    put_u32(&mut header, 1); // unknown
                             // Transaction watermark. Rekordbox writes its real counter here (104 and
                             // 147 in the golden fixtures) and every page's sequence field stays well
                             // below it. Writing 1 — equal to our pages' sequence — made the XDJ-RX3
                             // refuse every export outright and attempt an aborted "repair" write on
                             // the first Tracks data page on remount (2026-08-05 bisection, hybrid
                             // D3 on real hardware confirmed 104 is accepted). The deck evidently
                             // requires header sequence to exceed page sequences.
    put_u32(&mut header, 104); // sequence (must exceed layout::PAGE_SEQ_INITIAL)
    put_u32(&mut header, 0); // gap
    debug_assert_eq!(header.len(), layout::OFF_FILE_TABLE_LIST);
    for plan in &plans {
        put_u32(&mut header, plan.page_type);
        put_u32(&mut header, plan.empty_candidate);
        put_u32(&mut header, plan.sentinel); // first_page
        let last = *plan.data_pages.last().unwrap_or(&plan.sentinel);
        put_u32(&mut header, last);
    }
    header.resize(PAGE_SIZE, 0);
    file.extend_from_slice(&header);

    // Pages
    for plan in &plans {
        let first_data = plan.data_pages.first().copied();
        let sentinel_next = first_data.unwrap_or(plan.empty_candidate);
        file.extend_from_slice(&render_sentinel(
            plan.sentinel,
            plan.page_type,
            sentinel_next,
            first_data,
            plan.data_pages.len(),
        ));
        for (i, partition) in plan.row_partitions.iter().enumerate() {
            let page_index = plan.data_pages[i];
            let next = plan
                .data_pages
                .get(i + 1)
                .copied()
                .unwrap_or(plan.empty_candidate);
            let rows: Vec<&Vec<u8>> = partition.iter().map(|&ri| &plan.rows[ri]).collect();
            file.extend_from_slice(&render_data_page(page_index, plan.page_type, next, &rows));
        }
        file.extend_from_slice(&vec![0u8; PAGE_SIZE]); // empty candidate
    }
    debug_assert_eq!(file.len(), total_pages as usize * PAGE_SIZE);
    file
}
