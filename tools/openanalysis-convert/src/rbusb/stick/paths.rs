//! On-stick path construction: FAT-safe names, the device audio path, and
//! ANLZ-directory collision proofing.

use super::StickTrack;

/// THE FAT/exFAT character policy for exported names: characters illegal in
/// FAT filenames and control characters become `_`. Nothing else changes.
///
/// This is the single authority on what's FAT-legal — an app's library
/// filename builder applies it when composing
/// names, and [`sanitize_component`] applies it (plus component trimming)
/// when those names land on the stick, so the two stages can never disagree
/// on the character table.
pub fn sanitize_fat_chars(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect()
}

/// FAT-safe path component: [`sanitize_fat_chars`] plus trimming surrounding
/// whitespace and trailing dots, with `_` as the empty fallback.
///
/// This owns the on-stick naming contract — its output feeds the player's
/// ANLZ-directory hash, the PPTH section, and the PDB file_path (see
/// [`device_paths`]). Changing its behavior changes every ANLZ directory on
/// re-export, so any new rule must be a no-op on names it already accepts.
pub fn sanitize_component(s: &str) -> String {
    let cleaned = sanitize_fat_chars(s);
    // FAT drops trailing dots and spaces from a name, so a component that
    // keeps either would not match the path written into the PDB. Trim
    // them together: "a ." must become "a", not "a ".
    let trimmed = cleaned
        .trim()
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if trimmed.is_empty() {
        "_".into()
    } else {
        trimmed
    }
}

/// On-stick audio path for a track: (sanitized filename, rel path). The
/// rel path feeds the player's ANLZ-directory hash, the PPTH section, and
/// the PDB file_path — all three must agree, so this is the one place it
/// is built.
pub(super) fn device_paths(t: &StickTrack) -> (String, String) {
    let artist_dir = sanitize_component(if t.artist.trim().is_empty() {
        "UnknownArtist"
    } else {
        t.artist.trim()
    });
    let album_dir = sanitize_component(if t.album.trim().is_empty() {
        "UnknownAlbum"
    } else {
        t.album.trim()
    });
    let filename = sanitize_component(&t.filename);
    let rel_audio = format!("/Contents/{artist_dir}/{album_dir}/{filename}");
    (filename, rel_audio)
}

/// The device-absolute audio path of a track, e.g. `/Contents/Artist/Album/x.mp3`.
pub fn device_audio_path(t: &StickTrack) -> String {
    device_paths(t).1
}

/// The player derives each track's ANLZ directory by hashing its audio
/// path into a 200003-slot space, so birthday collisions are ROUTINE at
/// library scale (~13 expected at 2,257 tracks; a real full-library
/// export hit 3). Colliding tracks silently share one ANLZ directory —
/// last writer wins, the loser shows the winner's waveform/grid on deck,
/// and the manifest seal breaks. The audio path is the only hash input we
/// control, so disambiguate by suffixing the on-stick filename (a short
/// uuid tag) until every directory is unique. Returns how many tracks
/// were renamed.
///
/// Interplay with an app's own filename pass: one that runs
/// first, library-side, can guarantee unique *filenames* (same-named
/// tracks get an 8-char `[uuid-prefix]` tag) so no two tracks overwrite
/// each other's audio. This pass runs later, on-stick, and guarantees
/// unique *ANLZ hash directories* using a 6-char uuid tag. The differing
/// tag lengths are deliberate: a name already tagged upstream (`[8 chars]`)
/// can gain a second, visually distinct `[6 chars]` tag here without the
/// two dedupe schemes ever producing the same suffix for different reasons.
pub fn dedupe_anlz_dirs(tracks: &mut [StickTrack]) -> usize {
    let mut seen = std::collections::HashSet::new();
    let mut renamed = 0usize;
    for t in tracks.iter_mut() {
        let mut dir = crate::rbusb::anlz::anlz_rel_dir_for(&device_paths(t).1);
        if seen.contains(&dir) {
            let (stem, ext) = match t.filename.rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (t.filename.clone(), String::new()),
            };
            let tag: String = t.uuid.chars().take(6).collect();
            let mut n = 0u32;
            loop {
                t.filename = if n == 0 {
                    format!("{stem} [{tag}]{ext}")
                } else {
                    format!("{stem} [{tag}-{n}]{ext}")
                };
                dir = crate::rbusb::anlz::anlz_rel_dir_for(&device_paths(t).1);
                if !seen.contains(&dir) {
                    break;
                }
                n += 1;
            }
            renamed += 1;
        }
        seen.insert(dir);
    }
    renamed
}
