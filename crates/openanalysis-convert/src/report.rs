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

fn compare(a: &Value, b: &Value, unit_id: usize, seen: &mut Seen) {
    let (mut fa, mut fb) = (BTreeMap::new(), BTreeMap::new());
    flatten(a, String::new(), &mut fa);
    flatten(b, String::new(), &mut fb);
    for (p, x) in &fa {
        let kind = match fb.get(p) {
            None => "dropped",
            Some(y) if !same(x, y) => "changed",
            _ => continue,
        };
        seen.entry((generalize(p), kind))
            .or_default()
            .insert(unit_id);
    }
    for p in fb.keys().filter(|p| !fa.contains_key(*p)) {
        seen.entry((generalize(p), "added"))
            .or_default()
            .insert(unit_id);
    }
}

/// Compare `doc` with `back`, the same document read from the written file. `written`
/// lists the indexes of `doc.tracks` the writer wrote, in file order. Both documents'
/// track and collection ids must already agree.
pub fn diff(doc: &Document, written: &[usize], back: &Document) -> Vec<Loss> {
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
        compare(&a, &b, i, &mut seen);
    }
    let coll = |d: &Document| serde_json::to_value(&d.collections).unwrap();
    let mut doc_level = Seen::new();
    compare(&coll(doc), &coll(back), 0, &mut doc_level);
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

/// Make `back` use the ids of `doc`: tracks by position in `written`, collections by
/// position in the tree, so the comparison never reports ids.
pub fn align_ids(doc: &Document, written: &[usize], back: &mut Document) {
    use openanalysis::Collection;
    let mut map = BTreeMap::new();
    for (j, &i) in written.iter().enumerate() {
        if let Some(bt) = back.tracks.get_mut(j) {
            map.insert(bt.id.clone(), doc.tracks[i].id.clone());
            bt.id = doc.tracks[i].id.clone();
        }
    }
    fn walk(a: &[Collection], b: &mut [Collection], map: &BTreeMap<String, String>) {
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
                    walk(ca, cb, map);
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
    }
    if let (Some(a), Some(b)) = (&doc.collections, &mut back.collections) {
        walk(a, b, &map);
    }
}
