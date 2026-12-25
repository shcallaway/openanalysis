//! The export tamper seal: `PIONEER/openanalysis-manifest.json`.
//!
//! Written as the final step of a stick export, the manifest records what the
//! writer produced — row counts and content hashes of `export.pdb` and every
//! ANLZ file. The health check verifies it, turning "did anything touch this
//! stick after we wrote it?" into a byte-exact question. Motivating incident:
//! Rekordbox's background agent (`rekordboxAgent`) silently rewrote page
//! headers of a freshly exported `export.pdb`, leaving a database the
//! XDJ-RX3 refused to load — while every content check still passed.
//!
//! Pioneer players ignore unknown files, so the manifest is invisible to
//! hardware. Rekordbox-written sticks simply have no manifest.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

use crate::rbusb::error::RbError;

/// Stick-relative manifest location (inside PIONEER/, outside the
/// rekordbox/ and USBANLZ/ trees the export rebuilds).
pub const MANIFEST_REL: &str = "PIONEER/openanalysis-manifest.json";
/// Survives an interrupted rebuild, even if every format file happens to parse.
pub const INCOMPLETE_REL: &str = "PIONEER/openanalysis-export-incomplete.json";
/// Earlier names of the same two files (the seal was first written by Hypnosis, and
/// before that DJC). Sticks written by older builds carry these; they are still read
/// (and cleaned up on re-export) but never written.
pub const LEGACY_MANIFEST_RELS: [&str; 2] = [
    "PIONEER/hypnosis-manifest.json",
    "PIONEER/djc-manifest.json",
];
pub const LEGACY_INCOMPLETE_RELS: [&str; 2] = [
    "PIONEER/hypnosis-export-incomplete.json",
    "PIONEER/djc-export-incomplete.json",
];

/// Whether an interrupted-export marker (current or pre-rename) is present.
pub fn incomplete_marker_exists(root: &Path) -> bool {
    std::iter::once(INCOMPLETE_REL)
        .chain(LEGACY_INCOMPLETE_RELS)
        .any(|rel| root.join(rel).symlink_metadata().is_ok())
}

pub const MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceManifest {
    pub version: u32,
    /// Unix seconds when the export finished.
    pub exported_at: u64,
    pub tracks: usize,
    pub playlists: usize,
    pub entries: usize,
    /// Hex SHA-256 of `PIONEER/rekordbox/export.pdb`.
    pub pdb_sha256: String,
    /// Hex SHA-256 of `PIONEER/rekordbox/exportExt.pdb`. `None` on manifests
    /// sealed before exports shipped that file (2026-08-02).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext_pdb_sha256: Option<String>,
    /// Stick-relative ANLZ path (no leading slash) → hex SHA-256.
    pub anlz_sha256: BTreeMap<String, String>,
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    let digest = h.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Seal hash for `export.pdb`: SHA-256 with the page-header sequence u32
/// ([`crate::rbusb::pdb::layout::OFF_PAGE_SEQ`]) pinned back to the writer's
/// [`crate::rbusb::pdb::layout::PAGE_SEQ_INITIAL`] on every data and index page
/// before hashing.
///
/// Pioneer players rewrite that one field in place on mount — the XDJ-RX3
/// (fw 1.19) zeroes it on each table's index page — so hashing raw bytes
/// would flag every stick that visited a deck as tampered. Only this field
/// is normalized; any other mutation (the rekordboxAgent incident touched
/// flags, sentinels, and presence bits) still changes the hash. On pristine
/// writer output this equals `sha256_hex`, so pre-existing seals stay valid.
pub fn pdb_sha256_sealed(data: &[u8]) -> String {
    use crate::rbusb::pdb::layout::{
        OFF_PAGE_FLAGS, OFF_PAGE_SEQ, PAGE_FLAGS_DATA, PAGE_FLAGS_INDEX, PAGE_SEQ_INITIAL,
    };
    const PAGE: usize = crate::rbusb::pdb::PAGE_SIZE;
    let mut normalized = data.to_vec();
    let mut off = PAGE; // page 0 is the file header, not a table page
    while off + PAGE <= normalized.len() {
        if matches!(
            normalized[off + OFF_PAGE_FLAGS],
            PAGE_FLAGS_DATA | PAGE_FLAGS_INDEX
        ) {
            normalized[off + OFF_PAGE_SEQ..off + OFF_PAGE_SEQ + 4]
                .copy_from_slice(&PAGE_SEQ_INITIAL.to_le_bytes());
        }
        off += PAGE;
    }
    sha256_hex(&normalized)
}

/// Quick seal verdict for a device root: one manifest read plus one
/// export.pdb hash. This is the cheap per-mount check behind the device
/// list; deep verification (hashing every sealed ANLZ file) stays in
/// `crate::rbusb::health::check_health`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealStatus {
    /// No manifest and no export.pdb — no device library at all.
    NoLibrary,
    /// export.pdb present but no manifest (a Rekordbox-written or
    /// pre-manifest export).
    Unsealed,
    /// A manifest exists but cannot be read as one — itself tamper
    /// evidence; treat as sealed-but-broken.
    Broken,
    /// Manifest read. `pdb_matches` is false when export.pdb is missing,
    /// unreadable, or hashes differently from what the seal recorded.
    Sealed {
        manifest: DeviceManifest,
        pdb_matches: bool,
    },
}

/// Classify the seal state of a (possible) device library under `root`.
pub fn quick_seal_status(root: &Path) -> SealStatus {
    if incomplete_marker_exists(root) {
        return SealStatus::Broken;
    }
    let pdb_path = root.join("PIONEER/rekordbox/export.pdb");
    match read_manifest(root) {
        Ok(Some(m)) => {
            // Sealed but pdb unreadable/missing = broken (pdb_matches false).
            let pdb_matches = std::fs::read(&pdb_path)
                .map(|data| pdb_sha256_sealed(&data) == m.pdb_sha256)
                .unwrap_or(false);
            SealStatus::Sealed {
                manifest: m,
                pdb_matches,
            }
        }
        // Unreadable manifest is tamper evidence.
        Err(_) => SealStatus::Broken,
        Ok(None) if pdb_path.is_file() => SealStatus::Unsealed,
        Ok(None) => SealStatus::NoLibrary,
    }
}

pub fn write_manifest(root: &Path, m: &DeviceManifest) -> Result<(), RbError> {
    let path = root.join(MANIFEST_REL);
    let json = serde_json::to_vec_pretty(m).map_err(|e| RbError::Parse(e.to_string()))?;
    std::fs::write(&path, json).map_err(|e| RbError::Io(format!("write {}: {e}", path.display())))
}

/// `Ok(None)` when no manifest exists (a Rekordbox-written or pre-manifest
/// stick); `Err` when one exists but can't be read as a manifest — itself
/// tamper evidence.
pub fn read_manifest(root: &Path) -> Result<Option<DeviceManifest>, RbError> {
    let Some(path) = std::iter::once(MANIFEST_REL)
        .chain(LEGACY_MANIFEST_RELS)
        .map(|rel| root.join(rel))
        .find(|p| p.is_file())
    else {
        return Ok(None);
    };
    let data =
        std::fs::read(&path).map_err(|e| RbError::Io(format!("read {}: {e}", path.display())))?;
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|e| RbError::Parse(format!("{}: not a valid manifest: {e}", path.display())))
}

/// Remove any manifest left by a previous export. Called before an export
/// starts so a crash mid-export never leaves a seal describing the old
/// library next to a half-written new one.
pub fn remove_manifest(root: &Path) -> Result<(), RbError> {
    for rel in std::iter::once(MANIFEST_REL).chain(LEGACY_MANIFEST_RELS) {
        let path = root.join(rel);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(RbError::Io(format!("remove {}: {e}", path.display()))),
        }
    }
    Ok(())
}
