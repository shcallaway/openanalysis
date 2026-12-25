//! DJ-hardware readiness checks for a USB stick or exported folder.
//!
//! Content checks (PIONEER structure, export.pdb parse, referenced audio and
//! ANLZ files, AppleDouble junk) run against any directory. Device checks
//! (filesystem, partition scheme) only make sense for a real volume, so they
//! run when the target is a mount point and report `skip` for plain folders.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::rbusb::error::RbError;
use crate::rbusb::pdb::read::read_export_pdb;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Warn,
    Fail,
    Skip,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub status: Status,
    pub summary: String,
    /// Supporting detail — offending paths, parse errors, remediation hints.
    pub details: Vec<String>,
    /// True when `clean_appledouble` fixes this finding.
    pub fixable: bool,
}

#[derive(Debug, Serialize)]
pub struct HealthReport {
    pub target: String,
    /// Whether the target is a volume mount point (device checks ran).
    pub is_volume: bool,
    /// No check failed. Warnings don't block readiness but are listed.
    pub ready: bool,
    pub warnings: usize,
    pub checks: Vec<Check>,
}

#[derive(Debug, Serialize)]
pub struct CleanReport {
    pub removed: usize,
    /// First removed paths, capped — enough to see what happened.
    pub sample: Vec<String>,
}

const DETAIL_CAP: usize = 5;

/// Directories we never descend into: macOS-owned, often unreadable, and
/// invisible to DJ hardware concerns beyond their mere existence.
const SYSTEM_DIRS: &[&str] = &[".Spotlight-V100", ".fseventsd", ".Trashes"];

pub fn check_health(root: &Path) -> HealthReport {
    let mut checks = Vec::new();
    if crate::rbusb::manifest::incomplete_marker_exists(root) {
        checks.push(Check {
            id: "incomplete_export",
            status: Status::Fail,
            summary: "Device export did not complete".into(),
            details: vec!["Retry the export before ejecting or using this device.".into()],
            fixable: false,
        });
    }

    let volume = volume_info(root);
    let is_volume = volume.is_some();
    match &volume {
        Some(v) => {
            checks.push(filesystem_check(v));
            checks.push(scheme_check(v));
        }
        None => {
            let skip = |id, what| Check {
                id,
                status: Status::Skip,
                summary: format!("{what} — target is a folder, not a mounted volume"),
                details: vec!["content checks below still apply; re-run against the real \
                     device after copying"
                    .into()],
                fixable: false,
            };
            checks.push(skip("filesystem", "not checked"));
            checks.push(skip("partition_scheme", "not checked"));
        }
    }

    let pdb_path = root.join("PIONEER/rekordbox/export.pdb");
    // The manifest (tamper seal) is read up front: its presence marks the
    // stick as openanalysis-written, which hardens the page audit from Warn
    // to Fail.
    let manifest = crate::rbusb::manifest::read_manifest(root);
    let sealed = matches!(&manifest, Ok(Some(_)));

    let (pdb_bytes, library) = if pdb_path.is_file() {
        checks.push(Check {
            id: "structure",
            status: Status::Pass,
            summary: "PIONEER/rekordbox/export.pdb present".into(),
            details: vec![],
            fixable: false,
        });
        match std::fs::read(&pdb_path) {
            Ok(data) => {
                let library = match read_export_pdb(&data) {
                    Ok(lib) => {
                        checks.push(Check {
                            id: "pdb",
                            status: Status::Pass,
                            summary: format!(
                                "export.pdb parses: {} tracks, {} playlists, {} entries",
                                lib.tracks.len(),
                                lib.playlist_tree.len(),
                                lib.playlist_entries.len()
                            ),
                            details: vec![],
                            fixable: false,
                        });
                        Some(lib)
                    }
                    Err(e) => {
                        checks.push(Check {
                            id: "pdb",
                            status: Status::Fail,
                            summary: "export.pdb does not parse — hardware may ignore the device"
                                .into(),
                            details: vec![e.to_string()],
                            fixable: false,
                        });
                        None
                    }
                };
                (Some(data), library)
            }
            Err(e) => {
                checks.push(Check {
                    id: "pdb",
                    status: Status::Fail,
                    summary: "export.pdb cannot be read".into(),
                    details: vec![e.to_string()],
                    fixable: false,
                });
                (None, None)
            }
        }
    } else {
        checks.push(Check {
            id: "structure",
            status: Status::Fail,
            summary: "no PIONEER/rekordbox/export.pdb — not a device export".into(),
            details: vec!["export a playlist to this target first".into()],
            fixable: false,
        });
        checks.push(Check {
            id: "pdb",
            status: Status::Skip,
            summary: "not checked — no export.pdb to parse".into(),
            details: vec![],
            fixable: false,
        });
        (None, None)
    };

    checks.push(match &library {
        Some(lib) => integrity_check(lib),
        None => Check {
            id: "pdb_integrity",
            status: Status::Skip,
            summary: "not checked — needs a parsable export.pdb".into(),
            details: vec![],
            fixable: false,
        },
    });
    checks.push(match &pdb_bytes {
        Some(data) => page_audit_check(data, sealed),
        None => Check {
            id: "page_audit",
            status: Status::Skip,
            summary: "not checked — needs a readable export.pdb".into(),
            details: vec![],
            fixable: false,
        },
    });
    checks.push(manifest_check(root, &manifest, pdb_bytes.as_deref()));

    match &library {
        Some(lib) => {
            checks.push(audio_check(root, lib));
            checks.push(anlz_check(root, lib));
        }
        None => {
            for id in ["audio_files", "anlz_files"] {
                checks.push(Check {
                    id,
                    status: Status::Skip,
                    summary: "not checked — needs a parsable export.pdb".into(),
                    details: vec![],
                    fixable: false,
                });
            }
        }
    }

    checks.push(appledouble_check(root));

    let ready = !checks.iter().any(|c| c.status == Status::Fail);
    let warnings = checks.iter().filter(|c| c.status == Status::Warn).count();
    HealthReport {
        target: root.display().to_string(),
        is_volume,
        ready,
        warnings,
        checks,
    }
}

/// Delete every AppleDouble `._*` file under `root`. The fix for the
/// `appledouble` finding; touches nothing else.
pub fn clean_appledouble(root: &Path) -> Result<CleanReport, RbError> {
    if !root.is_dir() {
        return Err(RbError::Invalid(format!(
            "{} is not a directory",
            root.display()
        )));
    }
    let junk = find_appledouble(root);
    let mut removed = 0;
    let mut sample = Vec::new();
    for path in junk {
        std::fs::remove_file(&path)
            .map_err(|e| RbError::Io(format!("remove {}: {e}", path.display())))?;
        if sample.len() < DETAIL_CAP {
            sample.push(path.display().to_string());
        }
        removed += 1;
    }
    Ok(CleanReport { removed, sample })
}

// --- individual checks ---

struct VolumeInfo {
    personality: String,
    scheme: Option<String>,
}

/// `diskutil info` succeeds only for a mount point / device — that's the
/// discriminator between "USB stick" and "some folder". Returns None (folder
/// mode) on any failure so a broken diskutil can't fail a health check.
fn volume_info(root: &Path) -> Option<VolumeInfo> {
    let out = Command::new("diskutil")
        .arg("info")
        .arg(root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let personality = diskutil_field(&text, "File System Personality")?;
    let scheme = diskutil_field(&text, "Part of Whole").and_then(|disk| {
        let out = Command::new("diskutil")
            .arg("info")
            .arg(&disk)
            .output()
            .ok()?;
        diskutil_field(&String::from_utf8_lossy(&out.stdout), "Content (IOContent)")
    });
    Some(VolumeInfo {
        personality,
        scheme,
    })
}

fn diskutil_field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_string())
    })
}

fn filesystem_check(v: &VolumeInfo) -> Check {
    let p = v.personality.as_str();
    let (status, summary, details) = if p.contains("FAT32") || p.contains("FAT16") {
        (
            Status::Pass,
            format!("{p} — readable by all Pioneer players"),
            vec![],
        )
    } else if p.contains("ExFAT") {
        (
            Status::Warn,
            format!("{p} — fine on XDJ-RX3 / CDJ-3000, unreadable on older players"),
            vec!["reformat as FAT32 (MBR) for universal club compatibility".into()],
        )
    } else if p.contains("HFS") {
        (
            Status::Warn,
            format!("{p} — legacy CDJs read HFS+, current players may not"),
            vec!["reformat as FAT32 (MBR) for universal club compatibility".into()],
        )
    } else {
        (
            Status::Fail,
            format!("{p} — Pioneer hardware cannot read this filesystem"),
            vec!["reformat as FAT32 with an MBR partition map".into()],
        )
    };
    Check {
        id: "filesystem",
        status,
        summary,
        details,
        fixable: false,
    }
}

fn scheme_check(v: &VolumeInfo) -> Check {
    let (status, summary, details) = match v.scheme.as_deref() {
        Some("FDisk_partition_scheme") => (
            Status::Pass,
            "MBR partition map — what Pioneer players expect".into(),
            vec![],
        ),
        Some("GUID_partition_scheme") => (
            Status::Fail,
            "GPT partition map — most Pioneer players only read MBR".into(),
            vec!["repartition the drive as MBR (Erase in Disk Utility, \
                  scheme: Master Boot Record)"
                .into()],
        ),
        Some(other) => (
            Status::Warn,
            format!("unrecognized partition map: {other}"),
            vec![],
        ),
        None => (
            Status::Warn,
            "partition map could not be determined".into(),
            vec![],
        ),
    };
    Check {
        id: "partition_scheme",
        status,
        summary,
        details,
        fixable: false,
    }
}

fn audio_check(root: &Path, lib: &crate::rbusb::pdb::ExportLibrary) -> Check {
    let mut missing = Vec::new();
    for t in &lib.tracks {
        let rel = t.file_path.text.trim_start_matches('/');
        if rel.is_empty() || !root.join(rel).is_file() {
            missing.push(format!("track {}: {}", t.id, t.file_path.text));
        }
    }
    if missing.is_empty() {
        Check {
            id: "audio_files",
            status: Status::Pass,
            summary: format!("all {} referenced audio files exist", lib.tracks.len()),
            details: vec![],
            fixable: false,
        }
    } else {
        let summary = format!(
            "{} of {} referenced audio files missing — those tracks won't load",
            missing.len(),
            lib.tracks.len()
        );
        missing.truncate(DETAIL_CAP);
        Check {
            id: "audio_files",
            status: Status::Fail,
            summary,
            details: missing,
            fixable: false,
        }
    }
}

/// Structural ANLZ validation with the crate's own parsers: section
/// framing must be intact, and every cue/phrase payload must parse.
/// (rekordcrate is NOT used here — 0.3.0 cannot read Rekordbox 7.2 cue
/// lists, which every exported track now carries via auto memory cues.)
fn validate_anlz(path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sections = crate::rbusb::anlz::split_sections(&data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !sections.iter().any(|(m, _)| m == b"PPTH") {
        return Err(format!("{}: no PPTH section", path.display()));
    }
    for (magic, sec) in &sections {
        let res = match magic {
            b"PCOB" => crate::rbusb::anlz::parse_pcob(sec).map(|_| ()),
            b"PCO2" => crate::rbusb::anlz::parse_pco2(sec).map(|_| ()),
            b"PSSI" => crate::rbusb::anlz::parse_pssi(sec).map(|_| ()),
            _ => Ok(()),
        };
        if let Err(e) = res {
            let m = String::from_utf8_lossy(magic).into_owned();
            return Err(format!("{}: {m}: {e}", path.display()));
        }
    }
    Ok(())
}

fn anlz_check(root: &Path, lib: &crate::rbusb::pdb::ExportLibrary) -> Check {
    let mut missing = Vec::new();
    let mut unparsable = Vec::new();
    let mut ungridded = 0;
    for t in &lib.tracks {
        let rel = t.analyze_path.text.trim_start_matches('/');
        if rel.is_empty() {
            ungridded += 1;
            continue;
        }
        let dat = root.join(rel);
        if !dat.is_file() {
            missing.push(format!("track {}: missing {}", t.id, t.analyze_path.text));
            continue;
        }
        // Validate the DAT and, when present, its EXT sibling with OUR OWN
        // parsers. rekordcrate 0.3.0 cannot parse Rekordbox 7.2-style cue
        // lists, and since auto memory cues put cues on every exported
        // track, a rekordcrate-based check flagged every ANLZ file on a
        // healthy stick (full-library export, 2026-08-08). Section framing
        // plus the cue/phrase payloads is the readiness bar.
        let mut candidates = vec![dat.clone()];
        let ext = dat.with_extension("EXT");
        if ext.is_file() {
            candidates.push(ext);
        }
        for path in candidates {
            if let Err(e) = validate_anlz(&path) {
                unparsable.push(e);
            }
        }
    }

    if !missing.is_empty() {
        let summary = format!(
            "{} tracks reference missing ANLZ files — they lose grids/waveforms",
            missing.len()
        );
        missing.truncate(DETAIL_CAP);
        return Check {
            id: "anlz_files",
            status: Status::Fail,
            summary,
            details: missing,
            fixable: false,
        };
    }
    if !unparsable.is_empty() {
        let summary = format!("{} ANLZ files did not parse", unparsable.len());
        unparsable.truncate(DETAIL_CAP);
        return Check {
            id: "anlz_files",
            status: Status::Warn,
            summary,
            details: unparsable,
            fixable: false,
        };
    }
    let mut details = vec![];
    if ungridded > 0 {
        details.push(format!(
            "{ungridded} tracks have no ANLZ reference (no beatgrid/waveform on the player)"
        ));
    }
    Check {
        id: "anlz_files",
        status: if ungridded > 0 {
            Status::Warn
        } else {
            Status::Pass
        },
        summary: "all referenced ANLZ files exist and parse".into(),
        details,
        fixable: false,
    }
}

/// Referential integrity of the parsed database. Every playlist entry must
/// point at a track and playlist that exist — the mutated-header incident
/// left 30 entries referencing 1 surviving track, and the parse still
/// "succeeded". Dangling lookup references (artist/album/genre/key) only
/// warn: foreign sticks get those wrong without breaking players.
fn integrity_check(lib: &crate::rbusb::pdb::ExportLibrary) -> Check {
    use std::collections::HashSet;
    let track_ids: HashSet<u32> = lib.tracks.iter().map(|t| t.id).collect();
    let playlist_ids: HashSet<u32> = lib.playlist_tree.iter().map(|p| p.id).collect();

    let mut dangling = Vec::new();
    for e in &lib.playlist_entries {
        if !track_ids.contains(&e.track_id) {
            dangling.push(format!(
                "playlist {} entry {}: track {} does not exist",
                e.playlist_id, e.entry_index, e.track_id
            ));
        } else if !playlist_ids.contains(&e.playlist_id) {
            dangling.push(format!(
                "entry {}: playlist {} does not exist",
                e.entry_index, e.playlist_id
            ));
        }
    }
    if !dangling.is_empty() {
        let summary = format!(
            "{} of {} playlist entries reference rows that don't exist — the \
             database is inconsistent (modified after export?)",
            dangling.len(),
            lib.playlist_entries.len()
        );
        dangling.truncate(DETAIL_CAP);
        dangling.push("players may hang or refuse the device; re-export".into());
        return Check {
            id: "pdb_integrity",
            status: Status::Fail,
            summary,
            details: dangling,
            fixable: false,
        };
    }

    let artist_ids: HashSet<u32> = lib.artists.iter().map(|a| a.id).collect();
    let album_ids: HashSet<u32> = lib.albums.iter().map(|a| a.id).collect();
    let genre_ids: HashSet<u32> = lib.genres.iter().map(|g| g.id).collect();
    let key_ids: HashSet<u32> = lib.keys.iter().map(|k| k.id).collect();
    let mut lookup_misses = Vec::new();
    for t in &lib.tracks {
        for (kind, id, ids) in [
            ("artist", t.artist_id, &artist_ids),
            ("album", t.album_id, &album_ids),
            ("genre", t.genre_id, &genre_ids),
            ("key", t.key_id, &key_ids),
        ] {
            if id != 0 && !ids.contains(&id) {
                lookup_misses.push(format!("track {}: {kind} {id} does not exist", t.id));
            }
        }
    }
    if !lookup_misses.is_empty() {
        let summary = format!(
            "{} track lookup references don't resolve (browse menus may show gaps)",
            lookup_misses.len()
        );
        lookup_misses.truncate(DETAIL_CAP);
        return Check {
            id: "pdb_integrity",
            status: Status::Warn,
            summary,
            details: lookup_misses,
            fixable: false,
        };
    }
    Check {
        id: "pdb_integrity",
        status: Status::Pass,
        summary: "playlist entries and lookup references are consistent".into(),
        details: vec![],
        fixable: false,
    }
}

/// Compare each page's claimed row count against what its presence bits
/// surface. Our writer never leaves a shortfall, so on a sealed
/// (openanalysis-written) stick one is proof of post-export modification and
/// fails. Rekordbox leaves shortfalls routinely — even fresh 7.2 exports
/// carry deleted rows (golden fixtures: PlaylistTree 4/6, History 1/23) —
/// so on an unsealed stick they're informational, not a warning.
fn page_audit_check(data: &[u8], sealed: bool) -> Check {
    let audits = match crate::rbusb::pdb::read::audit_pages(data) {
        Ok(a) => a,
        Err(e) => {
            return Check {
                id: "page_audit",
                status: Status::Fail,
                summary: "export.pdb page structure is corrupt".into(),
                details: vec![e.to_string()],
                fixable: false,
            }
        }
    };
    let short: Vec<_> = audits.iter().filter(|a| a.shortfall() > 0).collect();
    if short.is_empty() {
        return Check {
            id: "page_audit",
            status: Status::Pass,
            summary: format!(
                "all {} data pages surface the rows their headers claim",
                audits.len()
            ),
            details: vec![],
            fixable: false,
        };
    }
    let missing: usize = short.iter().map(|a| a.shortfall()).sum();
    let mut details: Vec<String> = short
        .iter()
        .take(DETAIL_CAP)
        .map(|a| {
            format!(
                "table {} page {}: {} of {} rows present",
                table_name(a.page_type),
                a.page,
                a.surfaced,
                a.claimed
            )
        })
        .collect();
    if sealed {
        details.push(
            "this stick carries a openanalysis manifest and our writer never \
             leaves hidden rows — the database was modified after export \
             (Rekordbox rewrites device DBs in place); re-export"
                .into(),
        );
        Check {
            id: "page_audit",
            status: Status::Fail,
            summary: format!(
                "{} pages surface fewer rows than their headers claim ({missing} rows hidden)",
                short.len()
            ),
            details,
            fixable: false,
        }
    } else {
        details.push("normal for Rekordbox-written databases (deleted rows)".into());
        Check {
            id: "page_audit",
            status: Status::Pass,
            summary: format!(
                "{} pages carry deleted/hidden rows — informational without a manifest",
                short.len()
            ),
            details,
            fixable: false,
        }
    }
}

/// Verify the openanalysis export manifest when present: export.pdb and every
/// ANLZ file must hash to what the writer recorded. Absent manifest (a
/// Rekordbox-written or pre-manifest stick) skips; a present-but-unreadable
/// one is tamper evidence and fails.
fn manifest_check(
    root: &Path,
    manifest: &Result<Option<crate::rbusb::manifest::DeviceManifest>, RbError>,
    pdb_bytes: Option<&[u8]>,
) -> Check {
    let m = match manifest {
        Err(e) => {
            return Check {
                id: "manifest",
                status: Status::Fail,
                summary: "openanalysis manifest present but unreadable — treat as tampered".into(),
                details: vec![e.to_string(), "re-export the stick".into()],
                fixable: false,
            }
        }
        Ok(None) => {
            return Check {
                id: "manifest",
                status: Status::Skip,
                summary: "no openanalysis manifest — tamper detection unavailable \
                          (Rekordbox-written or pre-manifest export)"
                    .into(),
                details: vec![],
                fixable: false,
            }
        }
        Ok(Some(m)) => m,
    };

    let Some(pdb) = pdb_bytes else {
        return Check {
            id: "manifest",
            status: Status::Fail,
            summary: "manifest present but export.pdb is missing or unreadable".into(),
            details: vec!["the export this manifest seals is gone; re-export".into()],
            fixable: false,
        };
    };
    let actual = crate::rbusb::manifest::pdb_sha256_sealed(pdb);
    if actual != m.pdb_sha256 {
        return Check {
            id: "manifest",
            status: Status::Fail,
            summary: "export.pdb does not match the export manifest — modified after export".into(),
            details: vec![
                format!(
                    "sealed sha256 {}…, found {}…",
                    m.pdb_sha256.chars().take(12).collect::<String>(),
                    &actual[..12]
                ),
                "Rekordbox (and its background rekordboxAgent) silently rewrites \
                 device databases; keep it closed around exported sticks and re-export"
                    .into(),
            ],
            fixable: false,
        };
    }
    // Raw bytes may still differ where a player scrubbed the page-header
    // sequence field on mount — worth surfacing, but it isn't tampering.
    let deck_scrubbed = crate::rbusb::manifest::sha256_hex(pdb) != m.pdb_sha256;

    if let Some(want) = &m.ext_pdb_sha256 {
        let ext_path = root.join("PIONEER/rekordbox/exportExt.pdb");
        let ok = std::fs::read(&ext_path)
            .is_ok_and(|data| &crate::rbusb::manifest::pdb_sha256_sealed(&data) == want);
        if !ok {
            return Check {
                id: "manifest",
                status: Status::Fail,
                summary: "exportExt.pdb is missing or does not match the export manifest".into(),
                details: vec!["re-export the stick".into()],
                fixable: false,
            };
        }
    }

    let mut bad = Vec::new();
    for (rel, want) in &m.anlz_sha256 {
        let path = root.join(rel);
        match std::fs::read(&path) {
            Ok(data) if &crate::rbusb::manifest::sha256_hex(&data) == want => {}
            Ok(_) => bad.push(format!("{rel}: content changed since export")),
            Err(_) => bad.push(format!("{rel}: missing")),
        }
    }
    if !bad.is_empty() {
        let summary = format!(
            "{} of {} sealed ANLZ files are missing or modified since export",
            bad.len(),
            m.anlz_sha256.len()
        );
        bad.truncate(DETAIL_CAP);
        bad.push("re-export the stick".into());
        return Check {
            id: "manifest",
            status: Status::Fail,
            summary,
            details: bad,
            fixable: false,
        };
    }
    Check {
        id: "manifest",
        status: Status::Pass,
        summary: format!(
            "manifest verified: export.pdb and {} ANLZ files untouched since export \
             ({} tracks, {} playlists)",
            m.anlz_sha256.len(),
            m.tracks,
            m.playlists
        ),
        details: if deck_scrubbed {
            vec![
                "a Pioneer player rewrote page-header sequence fields on mount — \
                 normal after deck use, content intact"
                    .into(),
            ]
        } else {
            vec![]
        },
        fixable: false,
    }
}

fn table_name(pt: u32) -> String {
    match pt {
        crate::rbusb::pdb::PT_TRACKS => "Tracks".into(),
        crate::rbusb::pdb::PT_GENRES => "Genres".into(),
        crate::rbusb::pdb::PT_ARTISTS => "Artists".into(),
        crate::rbusb::pdb::PT_ALBUMS => "Albums".into(),
        crate::rbusb::pdb::PT_KEYS => "Keys".into(),
        crate::rbusb::pdb::PT_COLORS => "Colors".into(),
        crate::rbusb::pdb::PT_PLAYLIST_TREE => "PlaylistTree".into(),
        crate::rbusb::pdb::PT_PLAYLIST_ENTRIES => "PlaylistEntries".into(),
        crate::rbusb::pdb::PT_ARTWORK => "Artwork".into(),
        crate::rbusb::pdb::PT_COLUMNS => "Columns".into(),
        other => format!("table {other}"),
    }
}

fn appledouble_check(root: &Path) -> Check {
    let junk = find_appledouble(root);
    if junk.is_empty() {
        return Check {
            id: "appledouble",
            status: Status::Pass,
            summary: "no macOS AppleDouble (._*) junk files".into(),
            details: vec![],
            fixable: false,
        };
    }
    let mut details: Vec<String> = junk
        .iter()
        .take(DETAIL_CAP)
        .map(|p| p.display().to_string())
        .collect();
    details.push(
        "macOS writes these sidecars for extended attributes on FAT volumes; \
         Pioneer players can mis-handle them. Remove with clean_appledouble."
            .into(),
    );
    Check {
        id: "appledouble",
        status: Status::Warn,
        summary: format!("{} AppleDouble (._*) files found", junk.len()),
        details,
        fixable: true,
    }
}

fn find_appledouble(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // Unreadable dirs (system-owned on sticks) are skipped, not errors.
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !SYSTEM_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
            } else if name.starts_with("._") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}
