//! The tamper seal step: write `PIONEER/openanalysis-manifest.json` describing
//! exactly what the export produced.

use std::collections::BTreeMap;
use std::path::Path;

use crate::rbusb::error::RbError;
use crate::rbusb::pdb::ExportLibrary;

/// Write the tamper seal — called after the library, so its presence
/// certifies a complete export and its hashes certify nothing touched the
/// library since.
pub(super) fn write_seal(
    root: &Path,
    lib: &ExportLibrary,
    pdb: &[u8],
    anlz_sha256: BTreeMap<String, String>,
    exported_at: Option<u64>,
) -> Result<(), RbError> {
    let exported_at = exported_at.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    });
    crate::rbusb::manifest::write_manifest(
        root,
        &crate::rbusb::manifest::DeviceManifest {
            version: crate::rbusb::manifest::MANIFEST_VERSION,
            exported_at,
            tracks: lib.tracks.len(),
            playlists: lib.playlist_tree.len(),
            entries: lib.playlist_entries.len(),
            pdb_sha256: crate::rbusb::manifest::pdb_sha256_sealed(pdb),
            ext_pdb_sha256: Some(crate::rbusb::manifest::pdb_sha256_sealed(
                crate::rbusb::pdb::EXPORT_EXT_PDB,
            )),
            anlz_sha256,
        },
    )
}
