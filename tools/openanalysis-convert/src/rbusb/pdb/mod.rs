//! Our own PDB (DeviceSQL export) model, reader and writer.
//!
//! rekordcrate can parse these files but cannot serialize pages, and its row
//! fields are private — so the Rekordbox USB writer owns the full round trip and uses
//! rekordcrate purely as an independent validating parser.
//!
//! Format knowledge sources: Deep Symmetry's export structure analysis,
//! rekordcrate's readers, and byte-level study of the golden fixtures
//! (see scripts/dump_pdb_pages.py / dump_pdb_rows.py).

pub mod layout;
pub mod model;
pub mod read;
pub mod write;

pub use model::*;

/// Canonical `exportExt.pdb`, shipped verbatim on every export.
///
/// Rekordbox 7.2 writes this file next to `export.pdb` on every stick, and
/// its bytes are library-independent — golden-v1 and golden-v2 (separate
/// exports, different libraries) carry the identical file: 9 mostly-empty
/// tables holding the default My Tag taxonomy and one settings row. Our
/// exports omitted it on the assumption players don't need it
/// (docs/usb-export.md), but the XDJ-RX3 refused to load app-written sticks
/// whose only structural difference from Rekordbox's was this file and the
/// `.2EX` ANLZ variant (GOLDEN stick, 2026-08-02). Golden bytes, no
/// innovation.
pub const EXPORT_EXT_PDB: &[u8] = include_bytes!("exportExt.pdb");

/// Page size used by every known export.pdb.
pub const PAGE_SIZE: usize = 4096;
/// Size of the page header.
pub const PAGE_HEADER_SIZE: usize = 0x28;
/// Usable heap+footer bytes per page.
pub const PAGE_DATA_SIZE: usize = PAGE_SIZE - PAGE_HEADER_SIZE;
/// "nil" page reference used in index pages.
pub const NIL_PAGE: u32 = 0x03ff_ffff;

/// Table order and page types exactly as Rekordbox writes them.
pub const TABLE_TYPES: [u32; 20] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19,
];

pub const PT_TRACKS: u32 = 0;
pub const PT_GENRES: u32 = 1;
pub const PT_ARTISTS: u32 = 2;
pub const PT_ALBUMS: u32 = 3;
pub const PT_KEYS: u32 = 5;
pub const PT_COLORS: u32 = 6;
pub const PT_PLAYLIST_TREE: u32 = 7;
pub const PT_PLAYLIST_ENTRIES: u32 = 8;
pub const PT_ARTWORK: u32 = 13;
pub const PT_COLUMNS: u32 = 16;
/// Browse-menu configuration (rekordcrate PR #208 calls this "Menu").
pub const PT_MENU_A: u32 = 17;
/// Second menu-configuration table, sibling of [`PT_MENU_A`].
pub const PT_MENU_B: u32 = 18;
/// Play-history bookkeeping; players require at least one seed row.
pub const PT_HISTORY: u32 = 19;
