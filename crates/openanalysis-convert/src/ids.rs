//! `--ids-from`: keep the `id`s (and `updated`) of an earlier document.

use crate::Note;
use openanalysis::{Collection, Document, Track};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn hash_of(t: &Track) -> Option<&str> {
    t.identity
        .audio_sha256
        .as_deref()
        .or(t.identity.file_sha256.as_deref())
}

/// The app's own id for the track: under `ext_key` when given, else under the first
/// `dev.openanalysis.*` block that has one.
fn track_id_of<'a>(t: &'a Track, ext_key: Option<&str>) -> Option<&'a str> {
    let ext = t.ext.as_ref()?;
    match ext_key {
        Some(k) => ext.get(k)?.get("track_id")?.as_str(),
        None => ext
            .iter()
            .filter(|(k, _)| k.starts_with("dev.openanalysis."))
            .find_map(|(_, v)| v.get("track_id")?.as_str()),
    }
}

/// The track's data without `id` and `updated`, for "did it change".
fn body(t: &Track) -> Value {
    let mut v = serde_json::to_value(t).unwrap();
    if let Some(o) = v.as_object_mut() {
        o.remove("id");
        o.remove("updated");
    }
    v
}

/// RFC 3339 UTC, seconds precision.
pub fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    rfc3339(secs)
}

/// Unix seconds to RFC 3339 UTC.
pub fn rfc3339(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}


/// RFC 3339 UTC (`2026-12-23T01:02:03Z`) back to Unix seconds.
pub fn unix_of(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, sec) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec)
}

/// Give each track of `new` the id of its match in `old`: by the app's track id (`ext_key`) first, then by
/// hash. A hash that matches more than one track on either side is reported, never guessed.
/// A matched track whose data did not change keeps `updated`; a changed one gets the time.
pub fn apply(new: &mut Document, old: &Document, ext_key: Option<&str>) -> Vec<Note> {
    let mut notes = Vec::new();
    let mut by_tid: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_hash: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, t) in old.tracks.iter().enumerate() {
        if let Some(k) = track_id_of(t, ext_key) {
            by_tid.entry(k).or_default().push(i);
        }
        if let Some(h) = hash_of(t) {
            by_hash.entry(h).or_default().push(i);
        }
    }
    let mut new_hash_count: HashMap<String, usize> = HashMap::new();
    for t in &new.tracks {
        if let Some(h) = hash_of(t) {
            *new_hash_count.entry(h.to_string()).or_default() += 1;
        }
    }
    let mut used: HashSet<usize> = HashSet::new();
    let mut matched: Vec<Option<usize>> = vec![None; new.tracks.len()];
    for (j, t) in new.tracks.iter().enumerate() {
        if let Some(c) = track_id_of(t, ext_key).and_then(|k| by_tid.get(k)) {
            if let [i] = c.as_slice() {
                if used.insert(*i) {
                    matched[j] = Some(*i);
                }
            }
        }
    }
    for (j, t) in new.tracks.iter().enumerate() {
        if matched[j].is_some() {
            continue;
        }
        let Some(h) = hash_of(t) else { continue };
        let Some(c) = by_hash.get(h) else { continue };
        let free: Vec<usize> = c.iter().copied().filter(|i| !used.contains(i)).collect();
        if free.len() == 1 && new_hash_count[h] == 1 {
            used.insert(free[0]);
            matched[j] = Some(free[0]);
        } else if free.len() > 1 || new_hash_count[h] > 1 {
            notes.push(Note {
                what: label(t),
                why: format!(
                    "audio hash matches {} earlier and {} new tracks; new id minted",
                    free.len().max(c.len()),
                    new_hash_count[h]
                ),
            });
        }
    }
    let stamp = now();
    let mut remap: HashMap<String, String> = HashMap::new();
    for (j, t) in new.tracks.iter_mut().enumerate() {
        if let Some(i) = matched[j] {
            let o = &old.tracks[i];
            remap.insert(t.id.clone(), o.id.clone());
            t.id = o.id.clone();
            t.updated = if body(t) == body(o) {
                o.updated.clone()
            } else {
                Some(stamp.clone())
            };
        }
    }
    if let (Some(nc), Some(oc)) = (new.collections.as_mut(), old.collections.as_ref()) {
        carry_collections(nc, oc);
        remap_refs(nc, &remap);
    }
    notes
}

fn label(t: &Track) -> String {
    t.metadata
        .as_ref()
        .and_then(|m| m.title.clone())
        .or_else(|| {
            t.identity
                .path_hints
                .as_ref()
                .and_then(|p| p.first().cloned())
        })
        .unwrap_or_else(|| t.id.clone())
}

/// Collections are matched by name within their parent.
fn carry_collections(new: &mut [Collection], old: &[Collection]) {
    let mut taken = HashSet::new();
    for n in new.iter_mut() {
        let name_of = |c: &Collection| match c {
            Collection::Folder { name, .. } | Collection::Playlist { name, .. } => name.clone(),
        };
        let kind_folder = matches!(n, Collection::Folder { .. });
        let nn = name_of(n);
        let Some((k, o)) = old.iter().enumerate().find(|(k, o)| {
            !taken.contains(k)
                && name_of(o) == nn
                && matches!(o, Collection::Folder { .. }) == kind_folder
        }) else {
            continue;
        };
        taken.insert(k);
        match (n, o) {
            (
                Collection::Folder { id, children, .. },
                Collection::Folder {
                    id: oid,
                    children: oc,
                    ..
                },
            ) => {
                *id = oid.clone();
                carry_collections(children, oc);
            }
            (Collection::Playlist { id, .. }, Collection::Playlist { id: oid, .. }) => {
                *id = oid.clone()
            }
            _ => {}
        }
    }
}

fn remap_refs(cs: &mut [Collection], map: &HashMap<String, String>) {
    for c in cs {
        match c {
            Collection::Folder { children, .. } => remap_refs(children, map),
            Collection::Playlist { tracks, .. } => {
                for t in tracks.iter_mut() {
                    if let Some(n) = map.get(t) {
                        *t = n.clone();
                    }
                }
            }
        }
    }
}
