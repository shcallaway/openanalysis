//! `_Serato_/database V2` and `Subcrates/*.crate`: nested records of a 4-letter tag, a
//! 4-byte big-endian length and a value. Text values are UTF-16BE; tags starting with `o`
//! hold more records, `u` a u32 and `b` one byte.

pub fn rec(tag: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = tag.as_bytes().to_vec();
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
}

fn from_utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}

fn records(buf: &[u8]) -> Result<Vec<(String, &[u8])>, String> {
    let mut out = Vec::new();
    let mut p = 0;
    while p < buf.len() {
        let head = buf.get(p..p + 8).ok_or("truncated record header")?;
        let tag = String::from_utf8_lossy(&head[..4]).into_owned();
        let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let val = buf
            .get(p + 8..p + 8 + len)
            .ok_or_else(|| format!("record {tag} runs past the end"))?;
        out.push((tag, val));
        p += 8 + len;
    }
    Ok(out)
}

/// One `otrk` record of the database.
#[derive(Debug, Default, Clone)]
pub struct DbTrack {
    /// `pfil`: the path as Serato spelled it, relative to the drive root.
    pub path: String,
    /// Other text fields, by tag (`tsng`, `tart`, ...).
    pub text: Vec<(String, String)>,
    /// u32 fields, by tag (`uadd`, `ufsb`, ...).
    pub num: Vec<(String, u32)>,
}

impl DbTrack {
    pub fn get(&self, tag: &str) -> Option<&str> {
        self.text
            .iter()
            .find(|(k, _)| k == tag)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
    }
    pub fn num(&self, tag: &str) -> Option<u32> {
        self.num.iter().find(|(k, _)| k == tag).map(|(_, v)| *v)
    }
}

pub fn parse_database(bytes: &[u8]) -> Result<Vec<DbTrack>, String> {
    let mut out = Vec::new();
    for (tag, val) in records(bytes)? {
        if tag != "otrk" {
            continue;
        }
        let mut t = DbTrack::default();
        for (k, v) in records(val)? {
            match k.as_bytes()[0] {
                b't' => t.text.push((k, from_utf16(v))),
                b'p' if k == "pfil" => t.path = from_utf16(v),
                b'u' if v.len() == 4 => t
                    .num
                    .push((k, u32::from_be_bytes([v[0], v[1], v[2], v[3]]))),
                _ => {}
            }
        }
        if t.path.is_empty() {
            return Err("an otrk record has no pfil path".into());
        }
        out.push(t);
    }
    Ok(out)
}

pub fn write_database(tracks: &[DbTrack]) -> Vec<u8> {
    let mut out = rec("vrsn", &utf16("2.0/Serato Scratch LIVE Database"));
    for t in tracks {
        let mut body = Vec::new();
        for (k, v) in &t.text {
            body.extend(rec(k, &utf16(v)));
        }
        body.extend(rec("pfil", &utf16(&t.path)));
        for (k, v) in &t.num {
            body.extend(rec(k, &v.to_be_bytes()));
        }
        body.extend(rec("bmis", &[0]));
        out.extend(rec("otrk", &body));
    }
    out
}

pub fn parse_crate(bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for (tag, val) in records(bytes)? {
        if tag != "otrk" {
            continue;
        }
        for (k, v) in records(val)? {
            if k == "ptrk" {
                paths.push(from_utf16(v));
            }
        }
    }
    Ok(paths)
}

pub fn write_crate(paths: &[&str]) -> Vec<u8> {
    let mut out = rec("vrsn", &utf16("1.0/Serato ScratchLive Crate"));
    let mut sort = rec("tvcn", &utf16("key"));
    sort.extend(rec("brev", &[0]));
    out.extend(rec("osrt", &sort));
    for col in ["song", "artist", "album", "bpm", "key", "year", "genre"] {
        let mut c = rec("tvcn", &utf16(col));
        c.extend(rec("tvcw", &utf16("0")));
        out.extend(rec("ovct", &c));
    }
    for p in paths {
        out.extend(rec("otrk", &rec("ptrk", &utf16(p))));
    }
    out
}
