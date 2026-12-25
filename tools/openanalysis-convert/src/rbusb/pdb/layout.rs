//! Named byte offsets and flag values of the PDB on-disk layout.
//!
//! Three places speak this layout and must agree byte-for-byte: the writer
//! ([`super::write`]) builds pages positionally, the reader ([`super::read`])
//! indexes into them, and the tamper seal ([`crate::rbusb::manifest::pdb_sha256_sealed`])
//! re-derives page flags and the sequence field to pin them while hashing.
//! These consts are the single vocabulary linking them — a layout change
//! that touches only one side now fails to compile or asserts, instead of
//! silently breaking the seal.
//!
//! All offsets little-endian, relative to the start of the page (or, for the
//! `TRACK_OFF_*` group, the start of the track row).

// ---------------------------------------------------------------------------
// File header (page 0)

/// u32: number of tables in the file header.
pub const OFF_FILE_NUM_TABLES: usize = 0x08;
/// Start of the table-pointer list in the file header.
pub const OFF_FILE_TABLE_LIST: usize = 0x1c;
/// Bytes per table-pointer entry: `{page_type, empty_candidate, first_page,
/// last_page}`, four u32s.
pub const FILE_TABLE_ENTRY_SIZE: usize = 16;

// ---------------------------------------------------------------------------
// Page header (every table page)

/// u32: index of the next page in the table's chain.
pub const OFF_PAGE_NEXT: usize = 0x0c;
/// u32: page transaction sequence. The writer stamps [`PAGE_SEQ_INITIAL`] on
/// every table page; players rewrite this one field in place on mount (the
/// XDJ-RX3 fw 1.19 zeroes it on each table's index page), so the tamper seal
/// normalizes it back before hashing.
pub const OFF_PAGE_SEQ: usize = 0x10;
/// u8: row count, small form.
pub const OFF_PAGE_NUM_ROWS_SMALL: usize = 0x18;
/// u8: page flags — [`PAGE_FLAGS_DATA`] or [`PAGE_FLAGS_INDEX`].
pub const OFF_PAGE_FLAGS: usize = 0x1b;
/// u16: row count, large form (0x1fff sentinel on index pages).
pub const OFF_PAGE_NUM_ROWS_LARGE: usize = 0x22;

/// Page-flags value of a data page.
pub const PAGE_FLAGS_DATA: u8 = 0x24;
/// Page-flags value of a sentinel/index page.
pub const PAGE_FLAGS_INDEX: u8 = 0x64;
/// Flags bit meaning "this page surfaces no rows" (set on index pages).
pub const PAGE_FLAG_NO_ROWS: u8 = 0x40;

/// The sequence value the writer stamps at [`OFF_PAGE_SEQ`] on every table
/// page. The file header's transaction watermark (104) must exceed it — see
/// `write.rs` — and [`crate::rbusb::manifest::pdb_sha256_sealed`] pins deck-visited
/// pages back to this value so a mount doesn't read as tampering.
pub const PAGE_SEQ_INITIAL: u32 = 1;

// ---------------------------------------------------------------------------
// Track rows (page type 0), offsets relative to row start

/// Start of the [`TRACK_NUM_STRINGS`] u16 string-offset slots that terminate
/// the fixed section (the writer's `encode_track` asserts it lands here).
pub const TRACK_OFF_STRINGS: usize = 0x5e;
/// Number of DeviceSQL strings per track row.
pub const TRACK_NUM_STRINGS: usize = 21;

pub const TRACK_OFF_INDEX_SHIFT: usize = 0x02;
pub const TRACK_OFF_BITMASK: usize = 0x04;
pub const TRACK_OFF_SAMPLE_RATE: usize = 0x08;
pub const TRACK_OFF_COMPOSER_ID: usize = 0x0c;
pub const TRACK_OFF_FILE_SIZE: usize = 0x10;
pub const TRACK_OFF_UNKNOWN2: usize = 0x14;
pub const TRACK_OFF_ARTWORK_ID: usize = 0x1c;
pub const TRACK_OFF_KEY_ID: usize = 0x20;
pub const TRACK_OFF_ORIG_ARTIST_ID: usize = 0x24;
pub const TRACK_OFF_LABEL_ID: usize = 0x28;
pub const TRACK_OFF_REMIXER_ID: usize = 0x2c;
pub const TRACK_OFF_BITRATE: usize = 0x30;
pub const TRACK_OFF_TRACK_NUMBER: usize = 0x34;
pub const TRACK_OFF_TEMPO: usize = 0x38;
pub const TRACK_OFF_GENRE_ID: usize = 0x3c;
pub const TRACK_OFF_ALBUM_ID: usize = 0x40;
pub const TRACK_OFF_ARTIST_ID: usize = 0x44;
pub const TRACK_OFF_ID: usize = 0x48;
pub const TRACK_OFF_DISC_NUMBER: usize = 0x4c;
pub const TRACK_OFF_PLAY_COUNT: usize = 0x4e;
pub const TRACK_OFF_YEAR: usize = 0x50;
pub const TRACK_OFF_SAMPLE_DEPTH: usize = 0x52;
pub const TRACK_OFF_DURATION: usize = 0x54;
pub const TRACK_OFF_COLOR: usize = 0x58;
pub const TRACK_OFF_RATING: usize = 0x59;
pub const TRACK_OFF_UNKNOWN6: usize = 0x5a;
pub const TRACK_OFF_UNKNOWN7: usize = 0x5c;
