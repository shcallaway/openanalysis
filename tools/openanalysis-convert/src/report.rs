//! The loss report: a document compared with the same document read back from the
//! written file, by field path.

use openanalysis::Document;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Loss {
    pub path: String,
    /// `changed`, `dropped` (in the document, gone after the write) or `added`.
    pub kind: &'static str,
    /// Tracks affected (1 for document-level paths).
    pub count: usize,
    pub unit: &'static str,
}

fn flatten(v: &Value, path: String, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Object(m) if !m.is_empty() => {
            for (k, x) in m {
                flatten(x, format!("{path}.{k}"), out);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            for (i, x) in a.iter().enumerate() {
                flatten(x, format!("{path}[{i}]"), out);
            }
        }
        _ => {
            out.insert(path, v.clone());
        }
    }
}

/// `cues[3].color` -> `cues[].color`
fn generalize(path: &str) -> String {
    let mut out = String::new();
    let mut in_idx = false;
    for c in path.trim_start_matches('.').chars() {
        match c {
            '[' => {
                in_idx = true;
                out.push('[');
            }
            ']' => {
                in_idx = false;
                out.push(']');
            }
            _ if in_idx => {}
            _ => out.push(c),
        }
    }
    out
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() < 5e-7,
            _ => x == y,
        },
        _ => a == b,
    }
}

type Seen = BTreeMap<(String, &'static str), BTreeSet<usize>>;

const EXT_PREFIX: &str = "dev.openanalysis.";

/// Another app's `ext` data is one line per app, not one per field: the target format has
/// no place for any of it. Data the written file's own app adds on read-back (ids, raw
/// attributes) is bookkeeping, not loss: `None` skips it.
fn ext_path(path: &str, kind: &str, native: &str) -> Option<String> {
    let Some(i) = path.find(EXT_PREFIX) else {
        return Some(path.to_string());
    };
    let rest = &path[i + EXT_PREFIX.len()..];
    let app = rest.split(['.', '[']).next().unwrap_or("");
    if format!("{EXT_PREFIX}{app}") == native {
        return (kind != "added").then(|| path.to_string());
    }
    Some(path[..i + EXT_PREFIX.len() + app.len()].to_string())
}

fn compare(a: &Value, b: &Value, unit_id: usize, native: &str, seen: &mut Seen) {
    let (mut fa, mut fb) = (BTreeMap::new(), BTreeMap::new());
    flatten(a, String::new(), &mut fa);
    flatten(b, String::new(), &mut fb);
    for (p, x) in &fa {
        let kind = match fb.get(p) {
            None => "dropped",
            // `source` says which app a block was imported from, so it changes on every
            // write for another app; it is provenance, not data.
            Some(_) if p.ends_with(".source.app") || p.ends_with(".source.app_version") => continue,
            Some(y) if !same(x, y) => "changed",
            _ => continue,
        };
        if let Some(g) = ext_path(&generalize(p), kind, native) {
            seen.entry((g, kind)).or_default().insert(unit_id);
        }
    }
    for p in fb.keys().filter(|p| !fa.contains_key(*p)) {
        if let Some(g) = ext_path(&generalize(p), "added", native) {
            seen.entry((g, "added")).or_default().insert(unit_id);
        }
    }
}

/// Compare `doc` with `back`, the same document read from the written file. `written`
/// lists the indexes of `doc.tracks` the writer wrote, in file order. Both documents'
/// track and collection ids must already agree. `native` is the `ext` key of the app the
/// file was written for.
pub fn diff(doc: &Document, written: &[usize], back: &Document, native: &str) -> Vec<Loss> {
    let mut seen = Seen::new();
    for (j, &i) in written.iter().enumerate() {
        let Some(bt) = back.tracks.get(j) else { break };
        let (mut a, mut b) = (
            serde_json::to_value(&doc.tracks[i]).unwrap(),
            serde_json::to_value(bt).unwrap(),
        );
        for v in [&mut a, &mut b] {
            if let Some(o) = v.as_object_mut() {
                o.remove("id");
            }
        }
        compare(&a, &b, i, native, &mut seen);
    }
    let coll = |d: &Document| serde_json::to_value(&d.collections).unwrap();
    let mut doc_level = Seen::new();
    compare(&coll(doc), &coll(back), 0, native, &mut doc_level);
    let mut out: Vec<Loss> = seen
        .into_iter()
        .map(|((path, kind), ids)| Loss {
            path: format!("tracks[].{path}"),
            kind,
            count: ids.len(),
            unit: "tracks",
        })
        .collect();
    out.extend(doc_level.into_iter().map(|((path, kind), _)| Loss {
        path: format!("collections{path}"),
        kind,
        count: 1,
        unit: "library",
    }));
    out.sort();
    out
}

/// Make `back` use the ids of `doc`: tracks by position in `written`, collections by kind
/// and name within their parent (an app may list them in another order), so the comparison
/// never reports ids. `back`'s collections are put in `doc`'s order; the result says whether
/// any list had to be reordered, which the report states as loss.
pub fn align_ids(doc: &Document, written: &[usize], back: &mut Document) -> bool {
    use openanalysis::Collection;
    let mut map = BTreeMap::new();
    for (j, &i) in written.iter().enumerate() {
        if let Some(bt) = back.tracks.get_mut(j) {
            map.insert(bt.id.clone(), doc.tracks[i].id.clone());
            bt.id = doc.tracks[i].id.clone();
        }
    }
    fn key(c: &Collection) -> (bool, &str) {
        match c {
            Collection::Folder { name, .. } => (true, name),
            Collection::Playlist { name, .. } => (false, name),
        }
    }
    fn walk(a: &[Collection], b: &mut Vec<Collection>, map: &BTreeMap<String, String>) -> bool {
        // Put b in a's order: each a takes the first unused b with the same kind and name.
        let mut pool: Vec<Option<Collection>> = std::mem::take(b).into_iter().map(Some).collect();
        let mut ordered = Vec::new();
        let mut from = Vec::new();
        for x in a {
            let hit = pool
                .iter()
                .position(|y| y.as_ref().is_some_and(|y| key(y) == key(x)));
            if let Some(k) = hit {
                from.push(k);
                ordered.push(pool[k].take().unwrap());
            }
        }
        ordered.extend(pool.into_iter().flatten());
        *b = ordered;
        let mut reordered = !from.windows(2).all(|w| w[0] < w[1]);
        for (x, y) in a.iter().zip(b.iter_mut()) {
            match (x, y) {
                (
                    Collection::Folder {
                        id: ia,
                        children: ca,
                        ..
                    },
                    Collection::Folder {
                        id: ib,
                        children: cb,
                        ..
                    },
                ) => {
                    *ib = ia.clone();
                    reordered |= walk(ca, cb, map);
                }
                (
                    Collection::Playlist { id: ia, .. },
                    Collection::Playlist { id: ib, tracks, .. },
                ) => {
                    *ib = ia.clone();
                    for t in tracks.iter_mut() {
                        if let Some(n) = map.get(t) {
                            *t = n.clone();
                        }
                    }
                }
                _ => {}
            }
        }
        reordered
    }
    let reordered = match (&doc.collections, &mut back.collections) {
        (Some(a), Some(b)) => walk(a, b, &map),
        _ => false,
    };
    // An app without folders flattens them, so the trees need not line up: every
    // reference still gets the document's track id.
    fn remap(cs: &mut [Collection], map: &BTreeMap<String, String>) {
        for c in cs {
            match c {
                Collection::Folder { children, .. } => remap(children, map),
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
    if let Some(b) = &mut back.collections {
        remap(b, &map);
    }
    reordered
}
