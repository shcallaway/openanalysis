//! Read an export tree back with rekordcrate (an independent, third-party reader) and
//! print what it parsed as JSON. Used by `scripts/verify-rekordbox-usb.sh`; nothing here is shared
//! with the writer.
//!
//! Usage: rekordcrate-dump <export-root>      (the directory that contains PIONEER/)
//!
//! Output: {"pdb": {"error"?: str, "tables": [{"type", "pages", "rows": ["<Debug>"...]}]},
//!          "anlz": [{"path", "error"?: str, "sections": [...]}]}
//! Row values are the `Debug` text of rekordcrate's row structs (the crate keeps most
//! fields private); the caller parses it. A parse failure is reported in the JSON, never
//! swallowed: the caller decides what is fatal.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use binrw::BinRead;
use rekordcrate::anlz::{Content, ANLZ};
use rekordcrate::pdb::{Header, Page};
use serde_json::{json, Value};

fn pdb(path: &Path) -> Value {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => return json!({"error": format!("{}: {e}", path.display())}),
    };
    let mut reader = Cursor::new(&data);
    let header = match Header::read(&mut reader) {
        Ok(h) => h,
        Err(e) => return json!({"error": format!("header: {e}")}),
    };
    let mut tables = Vec::new();
    for table in &header.tables {
        let pages: Vec<Page> = match header.read_pages(
            &mut reader,
            binrw::Endian::Little,
            (&table.first_page, &table.last_page),
        ) {
            Ok(p) => p,
            Err(e) => {
                return json!({"error": format!("table {:?}: {e}", table.page_type)});
            }
        };
        let rows: Vec<String> = pages
            .iter()
            .flat_map(|p| p.row_groups.iter())
            .flat_map(|g| g.present_rows())
            .map(|r| format!("{r:?}"))
            .collect();
        tables.push(json!({
            "type": format!("{:?}", table.page_type),
            "pages": pages.len(),
            "rows": rows,
        }));
    }
    json!({"tables": tables, "page_size": header.page_size})
}

fn anlz(path: &Path) -> Value {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => return json!({"error": format!("read: {e}")}),
    };
    let parsed = match ANLZ::read(&mut Cursor::new(&data)) {
        Ok(a) => a,
        Err(e) => return json!({"error": format!("{e}")}),
    };
    let mut sections = Vec::new();
    for s in &parsed.sections {
        let kind = format!("{:?}", s.header.kind);
        let v = match &s.content {
            Content::BeatGrid(g) => json!({"kind": kind,
                "beats": g.beats.iter().map(|b| json!([b.beat_number, b.tempo, b.time])).collect::<Vec<_>>()}),
            Content::CueList(c) => json!({"kind": kind, "list_type": format!("{:?}", c.list_type),
                "cues": c.cues.iter().map(|q| json!({"hot_cue": q.hot_cue, "time": q.time,
                    "loop_time": q.loop_time, "cue_type": format!("{:?}", q.cue_type)})).collect::<Vec<_>>()}),
            Content::ExtendedCueList(c) => {
                json!({"kind": kind, "list_type": format!("{:?}", c.list_type),
                "cues": c.cues.iter().map(|q| json!({"hot_cue": q.hot_cue, "time": q.time,
                    "loop_time": q.loop_time, "cue_type": format!("{:?}", q.cue_type)})).collect::<Vec<_>>()})
            }
            Content::WaveformPreview(w) => json!({"kind": kind, "len": w.data.len(),
                "heights": w.data.iter().map(|c| c.height()).collect::<Vec<_>>()}),
            Content::TinyWaveformPreview(w) => json!({"kind": kind, "len": w.data.len()}),
            Content::WaveformDetail(w) => json!({"kind": kind, "len": w.data.len()}),
            Content::WaveformColorPreview(w) => json!({"kind": kind, "len": w.data.len()}),
            Content::WaveformColorDetail(w) => json!({"kind": kind, "len": w.data.len()}),
            _ => json!({"kind": kind}),
        };
        sections.push(v);
    }
    json!({"sections": sections})
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("ANLZ"))
        {
            out.push(p);
        }
    }
}

fn main() {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: rekordcrate-dump <export-root>"),
    );
    let mut files = Vec::new();
    walk(&root.join("PIONEER/USBANLZ"), &mut files);
    files.sort();
    let anlz_out: Vec<Value> = files
        .iter()
        .map(|f| {
            let mut v = anlz(f);
            v["path"] = json!(f
                .strip_prefix(&root)
                .unwrap_or(f)
                .to_string_lossy()
                .replace('\\', "/"));
            v
        })
        .collect();
    let out = json!({
        "pdb": pdb(&root.join("PIONEER/rekordbox/export.pdb")),
        "anlz": anlz_out,
    });
    println!("{}", serde_json::to_string(&out).expect("serialize"));
}
