#!/usr/bin/env python3
"""Check a Rekordbox USB export (export.pdb, exportExt.pdb, ANLZ) without any hardware.

The export is read back with parsers that share no code with the writer, and compared two ways:

1. Independent read-back. Every track, playlist (with folders and order), cue, loop, beat
   grid and waveform that the writer was handed (an openanalysis document) is compared with
   what the third-party readers parse out of the stick:
     - Kaitai Struct, compiled from crate-digger's rekordbox_pdb.ksy (pinned) -> export.pdb,
       exportExt.pdb
     - rekordcrate (Rust, scripts/verify-rekordbox-usb/)                       -> export.pdb, ANLZ
     - pyrekordbox (Python)                                                    -> ANLZ
   Any parse error, missing file or mismatch fails the run.
2. Golden diff. The same readers parse Rekordbox's own export of the same corpus
   (fixtures/rekordbox-golden/golden-v1, Rekordbox 7.2.14) and the tool lists every
   structural difference: tables, row counts, track fields, playlists, ANLZ tags, cues, beats,
   waveforms. Differences listed in scripts/verify-rekordbox-usb/known-differences.json are
   accepted, each with a reason; anything else fails the run.

Usage:
  scripts/verify-rekordbox-usb.sh                run the whole corpus: write the golden
                                                 library with the writer, then verify it
  scripts/verify-rekordbox-usb.sh --self-test    ... and prove that broken exports are caught
  scripts/verify-rekordbox-usb.sh --stick DIR --doc FILE.oa.json
                                                 verify an existing export against the
                                                 document it was written from (no golden diff)
  scripts/verify-rekordbox-usb.sh --update-known rewrite known-differences.json from this run

Needs: cargo, python3 with `pip install -r scripts/verify-rekordbox-usb/requirements.txt`,
java (compiles the Kaitai spec once), ffmpeg (the synthetic corpus audio), curl, and a built
target/debug/openanalysis (`cargo build -p openanalysis-cli`).
"""

from __future__ import annotations

import argparse
import collections
import hashlib
import importlib
import itertools
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, TextIO

ROOT = Path(__file__).resolve().parent.parent
HERE = ROOT / "scripts" / "verify-rekordbox-usb"
GOLDEN = (
    ROOT / "fixtures" / "rekordbox-golden" / "golden-v1"
)  # the default; --golden picks another
KNOWN_DIFFS = HERE / "known-differences.json"
CACHE = ROOT / "target" / "verify-rekordbox-usb"
DEFAULT_BIN = ROOT / "target" / "debug" / "openanalysis"

# Pinned third-party inputs (fetched once into target/verify-rekordbox-usb, hash-checked).
KSY_URL = (
    "https://raw.githubusercontent.com/Deep-Symmetry/crate-digger/"
    "4d1e7268a192e3df01a57ad906979bbe28ec49f4/src/main/kaitai/rekordbox_pdb.ksy"
)
KSY_SHA256 = "cb2276c21a3fa9919983ab57e314d9f4d51bfe716f3d373cb5ee7713c2af386c"
KSC_URL = (
    "https://github.com/kaitai-io/kaitai_struct_compiler/releases/download/"
    "0.10/kaitai-struct-compiler-0.10.zip"
)
KSC_SHA256 = "3d11d6cc46d058afb4680fda2e7195f645ca03b2843501d652a529646e55d16b"

NO_LOOP = 0xFFFFFFFF
CHECKED_TABLES = {
    "tracks",
    "genres",
    "artists",
    "albums",
    "keys",
    "playlisttree",
    "playlistentries",
    "artwork",
}

# Third-party parser objects (Kaitai, pyrekordbox) have no stubs: they are opaque here.
Opaque = Any
MIN_SERIES = 2
HEIGHT_CORRELATION = 0.95  # PWV5 against PWV3 heights
MAX_NAME = 255  # bytes in one FAT32 file or folder name
MAX_LINES = 60
TIME_TOLERANCE_MS = (
    1  # the writer and this tool round seconds to milliseconds separately
)
MAX_CLOCK_OFFSET_MS = (
    60  # Rekordbox's clock runs a few ms behind gapless time for MP3 and MP4
)
WAVE_PWAV, WAVE_PWV2, WAVE_PWV4 = 400, 100, 1200
# Colour-preview waveforms the writer fits to Rekordbox's (the method is unpublished): mean
# absolute error per byte, against Rekordbox's own file, that still counts as the same shape.
APPROX_WAVES = {"PWV4": 12.0, "PWV6": 5.0}


def say(
    *args: object, sep: str = " ", end: str = "\n", file: TextIO | None = None
) -> None:
    (file or sys.stdout).write(sep.join(str(a) for a in args) + end)


class VerifyError(Exception):
    """Something that makes the verification itself impossible (tool or setup)."""


@dataclass
class Report:
    """Problems found, keyed so a known one can be allowed with a reason."""

    failures: list[tuple[str, str]] = field(default_factory=list)

    def fail(self, key: str, source: str, message: str) -> None:
        self.failures.append((key, f"[{source}] {message}"))


# --------------------------------------------------------------------------- tools


def run(cmd: list[str], cwd: Path | None = None) -> str:
    proc = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        msg = f"{' '.join(cmd)} failed ({proc.returncode}):\n{proc.stderr[-2000:]}"
        raise VerifyError(msg)
    return proc.stdout


def build_dumper() -> Path:
    """The rekordcrate reader, built once with cargo (its own workspace)."""
    run(["cargo", "build", "--release", "--manifest-path", str(HERE / "Cargo.toml")])
    exe = HERE / "target" / "release" / "rekordcrate-dump"
    if not exe.exists():
        msg = f"missing build output {exe}"
        raise VerifyError(msg)
    return exe


def download(url: str, dest: Path, sha256: str | None = None) -> None:
    if not url.startswith("https://"):
        msg = f"refusing non-https url {url}"
        raise VerifyError(msg)
    run(["curl", "-fsSL", "--retry", "3", "-o", str(dest), url])
    digest = hashlib.sha256(dest.read_bytes()).hexdigest()
    if sha256 and digest != sha256:
        msg = f"{url}: hash mismatch {digest}"
        raise VerifyError(msg)


def ensure_kaitai() -> Path:
    """Compile crate-digger's rekordbox_pdb.ksy to Python once; return its directory."""
    out = CACHE / "kaitai"
    if (out / "rekordbox_pdb.py").exists():
        return out
    out.mkdir(parents=True, exist_ok=True)
    ksy, zpath = CACHE / "rekordbox_pdb.ksy", CACHE / "ksc.zip"
    download(KSY_URL, ksy, KSY_SHA256)
    download(KSC_URL, zpath, KSC_SHA256)
    with zipfile.ZipFile(zpath) as z:
        z.extractall(CACHE)
    compiler = CACHE / "kaitai-struct-compiler-0.10" / "bin" / "kaitai-struct-compiler"
    compiler.chmod(0o755)
    run([str(compiler), "-t", "python", "--outdir", str(out), str(ksy)])
    return out


# ------------------------------------------------------------ small value helpers


def norm_table(name: object) -> str:
    """Kaitai `playlist_tree`, rekordcrate `PlaylistTree`, `Unknown(9)` -> one spelling."""
    text = str(name).split(".")[-1]
    return re.sub(r"[^a-z0-9]", "", text.lower())


def pearson(a: list[int], b: list[int]) -> float:
    n = min(len(a), len(b))
    if n < MIN_SERIES:
        return 0.0
    a, b = a[:n], b[:n]
    ma, mb = sum(a) / n, sum(b) / n
    cov = sum((x - ma) * (y - mb) for x, y in zip(a, b, strict=True))
    va = sum((x - ma) ** 2 for x in a)
    vb = sum((y - mb) ** 2 for y in b)
    if va == 0 or vb == 0:
        return 0.0
    return cov / math.sqrt(va * vb)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


# ----------------------------------------------------------------- Debug text parser

_TOKEN = re.compile(
    r'\s*(?:("(?:[^"\\]|\\.)*")|([A-Za-z_][A-Za-z_0-9]*)|(-?\d+\.?\d*)|(.))'
)


def _unescape(raw: str) -> str:
    body = raw[1:-1]

    def sub(m: re.Match[str]) -> str:
        esc = m.group(1)
        if esc.startswith("u{"):
            return chr(int(esc[2:-1], 16))
        return {"n": "\n", "t": "\t", "r": "\r", '"': '"', "\\": "\\", "'": "'"}.get(
            esc, esc
        )

    return re.sub(r"\\(u\{[0-9a-fA-F]+\}|.)", sub, body)


_NOT_SCALAR = object()


def _scalar(tok: str) -> Opaque:
    if tok.startswith('"'):
        return _unescape(tok)
    if re.fullmatch(r"-?\d+", tok):
        return int(tok)
    if re.fullmatch(r"-?\d+\.\d*", tok):
        return float(tok)
    return _NOT_SCALAR


class DebugParser:
    """Parses the `{:?}` text of rekordcrate's row structs into dicts and lists."""

    def __init__(self, text: str) -> None:
        self.tokens = [
            next(g for g in m.groups() if g is not None) for m in _TOKEN.finditer(text)
        ]
        self.i = 0

    def peek(self) -> str | None:
        return self.tokens[self.i] if self.i < len(self.tokens) else None

    def take(self) -> str:
        tok = self.tokens[self.i]
        self.i += 1
        return tok

    def value(self) -> Opaque:
        tok = self.take()
        scalar = _scalar(tok)
        if scalar is not _NOT_SCALAR:
            return scalar
        if tok in "[(":
            return self._seq("]" if tok == "[" else ")")
        if self.peek() == "{":
            self.take()
            return self._fields()
        if self.peek() == "(":
            self.take()
            items = self._seq(")")
            return items[0] if len(items) == 1 else items
        return None if tok == "None" else tok

    def _seq(self, close: str) -> list[Any]:
        items: list[Any] = []
        while self.peek() != close:
            items.append(self.value())
            if self.peek() == ",":
                self.take()
        self.take()
        return items

    def _fields(self) -> dict[str, Any]:
        out: dict[str, Any] = {}
        while self.peek() != "}":
            name = self.take()
            self.take()  # ':'
            out[name] = self.value()
            if self.peek() == ",":
                self.take()
        self.take()
        return out


def parse_debug(text: str) -> dict[str, Any]:
    value = DebugParser(text).value()
    # `Track(Track { ... })` unwraps to the inner struct through value().
    return value if isinstance(value, dict) else {"value": value}


# ------------------------------------------------------------------------- PDB models


def empty_model() -> dict[str, Any]:
    return {
        "tables": {},
        "tracks": [],
        "playlists": [],
        "entries": [],
        "artwork": [],
        "names": {"artists": {}, "albums": {}, "genres": {}, "keys": {}},
    }


def finish_tracks(model: dict[str, Any]) -> None:
    """Resolve foreign keys to names so models compare by meaning, not by row id."""
    names = model["names"]
    for t in model["tracks"]:
        t["artist"] = names["artists"].get(t.pop("artist_id"), "")
        t["album"] = names["albums"].get(t.pop("album_id"), "")
        t["genre"] = names["genres"].get(t.pop("genre_id"), "")
        t["key"] = names["keys"].get(t.pop("key_id"), "")
        # The artwork row's path (rows are numbered 1.. in file order), so models compare by
        # which picture a track shows, not by row id.
        art_id = t.pop("artwork_id")
        t["artwork"] = model["artwork"][art_id - 1] if art_id else ""


TRACK_FIELDS = (
    "id",
    "title",
    "filename",
    "file_path",
    "analyze_path",
    "date_added",
    "tempo",
    "year",
    "track_number",
    "bitrate",
    "sample_rate",
    "duration",
    "file_size",
    "artist_id",
    "album_id",
    "genre_id",
    "key_id",
    "artwork_id",
)


def parser_errors() -> tuple[type[BaseException], ...]:
    """What a reader may raise on a damaged file: any of these is a finding, not a crash."""
    kaitai = importlib.import_module("kaitaistruct")
    construct = importlib.import_module("construct")
    return (
        VerifyError,
        kaitai.KaitaiStructError,
        construct.ConstructError,
        ValueError,
        KeyError,
        IndexError,
        AttributeError,
        TypeError,
        OSError,
        EOFError,
    )


def table_type(table: Opaque) -> object:
    """The page type of a table: `type` in export.pdb, `type_ext` in exportExt.pdb."""
    return table.type if hasattr(table, "type") else table.type_ext


def kaitai_text(s: Opaque) -> str:
    return s.body.text if s is not None else ""


def kaitai_open(pdb: Path, kt_dir: Path, *, ext: bool = False) -> tuple[Opaque, int]:
    """Open export.pdb (or exportExt.pdb) with the Kaitai-generated parser."""
    sys.path.insert(0, str(kt_dir))
    kaitai = importlib.import_module("kaitaistruct")
    rbpdb = importlib.import_module("rekordbox_pdb")
    data = pdb.read_bytes()
    stream = kaitai.KaitaiStream(kaitai.BytesIO(data))
    return rbpdb.RekordboxPdb(is_ext=ext, _io=stream), len(data)


def kaitai_model(pdb: Path, kt_dir: Path, *, ext: bool = False) -> dict[str, Any]:
    """Read export.pdb (or exportExt.pdb) with the Kaitai-generated crate-digger parser."""
    parsed, size = kaitai_open(pdb, kt_dir, ext=ext)
    model = empty_model()
    model["page_size"] = parsed.len_page
    for table in parsed.tables:
        name = norm_table(table_type(table))
        pages, rows = kaitai_walk_table(parsed, table, size)
        model["tables"][name] = {"pages": pages, "rows": len(rows)}
        if name in CHECKED_TABLES:
            for row in rows:
                kaitai_add_row(model, name, row.body)
    finish_tracks(model)
    return model


def kaitai_walk_table(
    parsed: Opaque, table: Opaque, size: int
) -> tuple[int, list[Any]]:
    """Follow first_page -> last_page, check the chain, return (pages, present rows)."""
    name = norm_table(table_type(table))
    ref = table.first_page
    seen: set[int] = set()
    rows: list[Any] = []
    while True:
        if ref.index in seen:
            msg = f"table {name}: page chain loops at {ref.index}"
            raise VerifyError(msg)
        if (ref.index + 1) * parsed.len_page > size:
            msg = f"table {name}: page {ref.index} is past the end of the file"
            raise VerifyError(msg)
        seen.add(ref.index)
        page = ref.body
        if page.page_index != ref.index:
            msg = f"table {name}: page {ref.index} says it is page {page.page_index}"
            raise VerifyError(msg)
        for group in page.row_groups or []:
            rows.extend(r for r in group.rows if r.present)
        if ref.index == table.last_page.index:
            return len(seen), rows
        ref = page.next_page


def kaitai_add_row(model: dict[str, Any], table: str, row: Opaque) -> None:
    names = model["names"]
    if table == "tracks":
        t: dict[str, Any] = {}
        for f in TRACK_FIELDS:
            v = getattr(row, f)
            t[f] = kaitai_text(v) if hasattr(v, "body") else v
        model["tracks"].append(t)
    elif table in ("artists", "albums", "genres", "keys"):
        names[table][row.id] = kaitai_text(row.name)
    elif table == "artwork":
        model["artwork"].append(kaitai_text(row.path))
    elif table == "playlisttree":
        model["playlists"].append(
            {
                "id": row.id,
                "parent_id": row.parent_id,
                "name": kaitai_text(row.name),
                "is_folder": bool(row.is_folder),
                "sort_order": row.sort_order,
            }
        )
    elif table == "playlistentries":
        model["entries"].append(
            {
                "playlist_id": row.playlist_id,
                "track_id": row.track_id,
                "entry_index": row.entry_index,
            }
        )


def rekordcrate_model(dump: dict[str, Any]) -> dict[str, Any]:
    """Build the same model from rekordcrate's parse (pdb_dump JSON)."""
    if "error" in dump:
        msg = f"rekordcrate could not parse export.pdb: {dump['error']}"
        raise VerifyError(msg)
    model = empty_model()
    model["page_size"] = dump["page_size"]
    for table in dump["tables"]:
        name = norm_table(table["type"])
        model["tables"][name] = {"pages": table["pages"], "rows": len(table["rows"])}
        if name not in CHECKED_TABLES:
            continue
        for text in table["rows"]:
            rekordcrate_add_row(model, name, parse_debug(text))
    finish_tracks(model)
    return model


def rekordcrate_add_row(model: dict[str, Any], table: str, row: dict[str, Any]) -> None:
    names = model["names"]
    if table == "tracks":
        model["tracks"].append({f: row[f] for f in TRACK_FIELDS})
    elif table in ("artists", "albums", "genres", "keys"):
        names[table][row["id"]] = row["name"]
    elif table == "artwork":
        model["artwork"].append(row["path"])
    elif table == "playlisttree":
        model["playlists"].append(
            {
                "id": row["id"],
                "parent_id": row["parent_id"],
                "name": row["name"],
                "is_folder": row["node_is_folder"] != 0,
                "sort_order": row["sort_order"],
            }
        )
    elif table == "playlistentries":
        model["entries"].append(
            {
                "playlist_id": row["playlist_id"],
                "track_id": row["track_id"],
                "entry_index": row["entry_index"],
            }
        )


# ------------------------------------------------- expected (what the writer was handed)


def key_name(value: str | None) -> str:
    """The document's `A:minor` as the key name a stick shows (`Am`)."""
    if not value or ":" not in value:
        return value or ""
    note, mode = value.split(":", 1)
    return note + ("m" if mode == "minor" else "")


def expected_beats(
    grid: dict[str, Any], duration: float
) -> list[tuple[int, int, float]]:
    """(beat in bar, centi-BPM, seconds) for every beat, from the grid as the spec defines it.

    Written from the openanalysis spec (section on grids), not from the writer: a marker with
    `beats_to_next` runs that many beats up to the next marker; the last marker runs at its
    `bpm` to the end of the track; `bar_beat` says where in its bar a marker sits.
    """
    markers = grid["markers"]
    per_bar = grid.get("beats_per_bar", 4)
    out: list[tuple[int, int, float]] = []
    for i, m in enumerate(markers):
        per_bar = m.get("beats_per_bar", per_bar)
        in_bar = m.get("bar_beat", 1)
        last = i + 1 == len(markers)
        if last:
            tempo = m["bpm"]
        else:
            tempo = 60 * m["beats_to_next"] / (markers[i + 1]["time"] - m["time"])
        k = 0
        while (
            (k < m["beats_to_next"])
            if not last
            else (m["time"] + k * 60 / tempo < duration)
        ):
            out.append((in_bar, round(tempo * 100), m["time"] + k * 60 / tempo))
            in_bar = in_bar % per_bar + 1
            k += 1
    return out


def load_expected(doc_path: Path) -> dict[str, Any]:
    doc = json.loads(doc_path.read_text())
    by_id = {}
    tracks = []
    for t in doc["tracks"]:
        md = t["metadata"]
        grid = (t.get("analysis") or {}).get("grid")
        wf = (t.get("analysis") or {}).get("waveform_detail")
        points: list[int] | None = None
        bands: list[int] | None = None
        if wf:
            raw = (doc_path.parent / wf["path"]).read_bytes()
            points = list(raw[0::4])  # bands are interleaved all, low, mid, high
            bands = [v for i, v in enumerate(raw) if i % 4]  # low, mid, high per point
        duration = t["audio"].get("duration", 0.0)
        beats = expected_beats(grid, duration) if grid else []
        exp = {
            "id": t["id"],
            "title": md["title"],
            "artist": ", ".join(md.get("artists", [])),
            "album": md.get("album", ""),
            "genre": ", ".join(md.get("genres", [])),
            "key": key_name(((t.get("analysis") or {}).get("key") or {}).get("value")),
            "year": md.get("year", 0),
            "track_number": md.get("track_number", 0),
            "tempo": beats[0][1] if beats else 0,
            "duration": duration,
            "sample_rate": t["audio"].get("sample_rate", 0),
            "size_bytes": t["identity"].get("size_bytes"),
            "source": next(
                (Path(h) for h in t["identity"]["path_hints"] if Path(h).is_file()),
                None,
            ),
            "filename": Path(t["identity"]["path_hints"][0]).name,
            "beats": beats,
            "cues": [c for c in t.get("cues", []) if not c.get("role")],
            "wave": points,
            "bands": bands,
        }
        by_id[t["id"]] = exp
        tracks.append(exp)
    return {"tracks": tracks, "tree": expected_tree(doc.get("collections", []), by_id)}


def expected_tree(nodes: list[dict[str, Any]], by_id: dict[str, Any]) -> list[Any]:
    """Playlists and folders in document order: (name, kind, titles or children)."""
    out: list[Any] = []
    for n in nodes:
        if n["type"] == "playlist":
            out.append(
                (
                    n["name"],
                    "playlist",
                    [by_id[i]["title"] for i in n.get("tracks", [])],
                )
            )
        else:
            out.append(
                (n["name"], "folder", expected_tree(n.get("children", []), by_id))
            )
    return out


# ------------------------------------------------------------- read-back: export.pdb


def actual_tree(model: dict[str, Any]) -> list[Any]:
    title = {t["id"]: t["title"] for t in model["tracks"]}
    entries: dict[int, list[Any]] = {}
    for e in model["entries"]:
        entries.setdefault(e["playlist_id"], []).append(e)

    def children(parent: int) -> list[Any]:
        kids = sorted(
            (p for p in model["playlists"] if p["parent_id"] == parent),
            key=lambda p: (p["sort_order"], p["id"]),
        )
        out: list[Any] = []
        for p in kids:
            if p["is_folder"]:
                out.append((p["name"], "folder", children(p["id"])))
            else:
                rows = sorted(entries.get(p["id"], []), key=lambda e: e["entry_index"])
                names = [
                    title.get(e["track_id"], f"<no track {e['track_id']}>")
                    for e in rows
                ]
                out.append((p["name"], "playlist", names))
        return out

    return children(0)


def flatten_tree(tree: list[Any], prefix: str = "") -> dict[str, Any]:
    out: dict[str, Any] = {}
    for name, kind, body in tree:
        path = f"{prefix}/{name}"
        out[path] = kind if kind == "folder" else body
        if kind == "folder":
            out.update(flatten_tree(body, path))
    return out


def check_tree(
    source: str, model: dict[str, Any], exp: dict[str, Any], rep: Report
) -> None:
    want, have = flatten_tree(exp["tree"]), flatten_tree(actual_tree(model))
    for path in sorted(set(want) - set(have)):
        rep.fail(
            "readback.playlist.missing", source, f"playlist or folder missing: {path}"
        )
    for path in sorted(set(have) - set(want)):
        rep.fail(
            "readback.playlist.extra", source, f"unexpected playlist or folder: {path}"
        )
    for path in sorted(set(want) & set(have)):
        if want[path] != have[path]:
            if isinstance(want[path], list) and isinstance(have[path], list):
                msg = f"playlist {path}: written order {want[path]}, read {have[path]}"
                rep.fail("readback.playlist.order", source, msg)
            else:
                rep.fail(
                    "readback.playlist.kind",
                    source,
                    f"{path}: folder/playlist mixed up",
                )
    sibling_order = [p[0] for p in exp["tree"]]
    have_order = [p[0] for p in actual_tree(model)]
    if sibling_order != have_order:
        msg = f"top-level order: written {sibling_order}, read {have_order}"
        rep.fail("readback.playlist.sibling_order", source, msg)


def strip_dedupe(want: str, have: str, *, shared: bool) -> str:
    """Two tracks with one file name are told apart on the stick by ` [8 hex digits]` (the
    player finds a track's analysis by a hash of its path, so names must not collide). The
    suffix is accepted only for a name another track shares."""
    stem, dot, ext = want.rpartition(".")
    m = re.fullmatch(re.escape(stem) + r" \[[0-9a-f]{8}\]" + re.escape(dot + ext), have)
    return want if m and shared else have


def check_pdb_tracks(
    source: str, model: dict[str, Any], exp: dict[str, Any], rep: Report
) -> None:
    want = {t["title"]: t for t in exp["tracks"]}
    got = {t["title"]: t for t in model["tracks"]}
    same_name = collections.Counter(t["filename"] for t in exp["tracks"])
    same_name = collections.defaultdict(int, {n: c > 1 for n, c in same_name.items()})
    if len(got) != len(model["tracks"]):
        rep.fail(
            "readback.track.duplicate", source, "duplicate track titles in export.pdb"
        )
    for title in sorted(set(want) - set(got)):
        rep.fail(
            "readback.track.missing",
            source,
            f"track missing from export.pdb: {title!r}",
        )
    for title in sorted(set(got) - set(want)):
        rep.fail(
            "readback.track.extra", source, f"unexpected track in export.pdb: {title!r}"
        )
    for title, e in want.items():
        g = got.get(title)
        if g is None:
            continue
        fields = {
            "artist": (e["artist"], g["artist"]),
            "album": (e["album"], g["album"]),
            "genre": (e["genre"], g["genre"]),
            "key": (e["key"], g["key"]),
            "year": (e["year"], g["year"]),
            "track_number": (e["track_number"], g["track_number"]),
            "filename": (
                e["filename"],
                strip_dedupe(
                    e["filename"], g["filename"], shared=bool(same_name[e["filename"]])
                ),
            ),
            "tempo": (e["tempo"], g["tempo"]),
            "sample_rate": (e["sample_rate"], g["sample_rate"]),
            "file_size": (e["size_bytes"], g["file_size"]),
        }
        for name, (w, h) in fields.items():
            if w is not None and w != h:
                msg = f"track {title!r}: {name} written {w!r}, read {h!r}"
                rep.fail(f"readback.track.{name}", source, msg)
        if abs(e["duration"] - g["duration"]) > 1:
            msg = f"track {title!r}: duration written {e['duration']:.2f} s, read {g['duration']} s"
            rep.fail("readback.track.duration", source, msg)


def check_audio_file(
    root: Path, t: dict[str, Any], source: Path | None, rep: Report
) -> None:
    """The audio a track row points at is on the stick and is the file that was exported."""
    path, label = t["file_path"], repr(t["title"])
    file = root / path.lstrip("/")
    if not file.is_file():
        rep.fail(
            "readback.layout.audio_missing",
            "layout",
            f"{label}: {path!r} is not a file on the stick",
        )
    elif (
        source is not None
        and source.is_file()
        and sha256_file(file) != sha256_file(source)
    ):
        rep.fail(
            "readback.layout.audio_differs",
            "layout",
            f"{label}: {path!r} is not the audio that was exported",
        )


def check_layout(
    root: Path, model: dict[str, Any], exp: dict[str, Any], rep: Report
) -> None:
    """File paths and folder layout: every path the database holds must lead to a real file."""
    src = "layout"
    want = {t["title"]: t for t in exp["tracks"]}
    seen: dict[str, str] = {}
    for t in model["tracks"]:
        path = t["file_path"]
        label = repr(t["title"])
        if not path.startswith("/Contents/"):
            rep.fail(
                "readback.layout.contents",
                src,
                f"{label}: file_path {path!r} is not under /Contents/",
            )
        check_audio_file(root, t, want.get(t["title"], {}).get("source"), rep)
        if Path(path).name != t["filename"]:
            rep.fail(
                "readback.layout.filename",
                src,
                f"{label}: filename {t['filename']!r} is not the last part of {path!r}",
            )
        bad = [
            part
            for part in path.split("/")
            if re.search(r'[<>:"|?*\\\x00-\x1f]', part) or len(part.encode()) > MAX_NAME
        ]
        if bad:
            rep.fail(
                "readback.layout.fat32", src, f"{label}: {bad} cannot be a FAT32 name"
            )
        if path.lower() in seen:
            rep.fail(
                "readback.layout.duplicate",
                src,
                f"{label}: same path as {seen[path.lower()]}",
            )
        seen[path.lower()] = label
        for kind, p in anlz_paths(root, t["analyze_path"]).items():
            if kind != "2EX" and not p.is_file():
                rep.fail(
                    "readback.layout.anlz_missing",
                    src,
                    f"{label}: {kind} file {p.relative_to(root)} missing",
                )
    for art in model["artwork"]:
        for suffix, edge in (("", ARTWORK_SMALL), ("_m", ARTWORK_MEDIUM)):
            file = root / art.lstrip("/").replace(".jpg", f"{suffix}.jpg")
            if not file.is_file():
                rep.fail(
                    "readback.layout.artwork_missing",
                    src,
                    f"artwork {file.name!r} is not a file on the stick",
                )
            elif jpeg_size(file.read_bytes()) != (edge, edge):
                rep.fail(
                    "readback.layout.artwork_size",
                    src,
                    f"{file.name!r} is not a {edge}x{edge} JPEG",
                )
    on_stick = {
        p.relative_to(root).as_posix()
        for p in (root / "Contents").rglob("*")
        if p.is_file()
    }
    listed = {t["file_path"].lstrip("/") for t in model["tracks"]}
    for stray in sorted(on_stick - listed):
        rep.fail(
            "readback.layout.stray_file",
            src,
            f"{stray} is on the stick but in no track row",
        )


# ---------------------------------------------------------------------------- ANLZ


def anlz_paths(root: Path, analyze_path: str) -> dict[str, Path]:
    dat = root / analyze_path.lstrip("/")
    return {"DAT": dat, "EXT": dat.with_suffix(".EXT"), "2EX": dat.with_suffix(".2EX")}


def pyrekordbox_read(path: Path) -> dict[str, Any]:
    """Normalise one ANLZ file as read by pyrekordbox."""
    anlz = importlib.import_module("pyrekordbox.anlz").AnlzFile.parse_file(str(path))
    out: dict[str, Any] = {"tags": [t.type for t in anlz.tags], "cues": [], "pcob": []}
    for tag in anlz.tags:
        c = tag.content
        if tag.type == "PQTZ":
            out["beats"] = [[e.beat, e.tempo, e.time] for e in c.entries]
        elif tag.type == "PQT2":
            out["pqt2"] = {
                "first": [c.bpm[0].beat, c.bpm[0].tempo, c.bpm[0].time],
                "last": [c.bpm[1].beat, c.bpm[1].tempo, c.bpm[1].time],
                "count": c.entry_count,
                "checksum": c.u3,
                "tail": [c.u4, c.u5],
                "thousandths": [(e.beat << 8) | e.unkown for e in c.entries],
            }
        elif tag.type == "PVB2":
            out["pvb2"] = {
                "total": c.total_samples,
                "count": c.entry_count,
                "entry_bytes": c.len_entry_bytes,
                "points": [[e.sample, e.offset, e.frame_samples] for e in c.entries],
            }
        elif tag.type == "PCOB":
            out["pcob"].extend(
                (e.hot_cue, e.time, None if e.loop_time == NO_LOOP else e.loop_time)
                for e in c.entries
            )
        elif tag.type == "PCO2":
            out["cues"].extend(
                (
                    e.hot_cue,
                    e.time,
                    None if e.loop_time == NO_LOOP else e.loop_time,
                    e.comment,
                    (e.color_red, e.color_green, e.color_blue),
                )
                for e in c.entries
            )
        elif tag.type in ("PWAV", "PWV2", "PWV3", "PWV4", "PWV5", "PWV6", "PWV7"):
            out.setdefault("wave", {})[tag.type] = wave_values(tag.type, c.entries)
    return out


def wave_values(kind: str, entries: Opaque) -> list[int]:
    if kind in ("PWV4", "PWV6", "PWV7"):
        return list(bytes(entries))
    return [int(e) for e in entries]


def q(value: int, top: int) -> int:
    """A byte (0 to 255) scaled to 0..top the way every height in a waveform section is."""
    return (value * top + 127) // 255


def windowed(values: list[int], columns: int) -> list[int]:
    """The largest value in each of `columns` equal runs of `values`."""
    n = len(values)
    out = []
    for j in range(columns):
        lo = min(j * n // columns, n - 1)
        hi = min(max((j + 1) * n // columns, lo + 1), n)
        out.append(max(values[lo:hi]))
    return out


def check_pyrekordbox(
    root: Path, model: dict[str, Any], exp: dict[str, Any], rep: Report
) -> dict[str, dict[str, Any]]:
    src = "pyrekordbox"
    by_title = {t["title"]: t for t in model["tracks"]}
    anlz: dict[str, dict[str, Any]] = {}
    for e in exp["tracks"]:
        row = by_title.get(e["title"])
        if row is None:
            continue  # reported by the PDB checks
        paths = anlz_paths(root, row["analyze_path"])
        if not (paths["DAT"].is_file() and paths["EXT"].is_file()):
            continue  # reported by the layout check
        try:
            dat, ext = pyrekordbox_read(paths["DAT"]), pyrekordbox_read(paths["EXT"])
        except parser_errors() as err:
            rep.fail(
                "readback.anlz.parse",
                src,
                f"{e['title']!r}: parse error: {err!r}"[:300],
            )
            continue
        ex2 = pyrekordbox_read(paths["2EX"]) if paths["2EX"].is_file() else {"tags": []}
        anlz[e["title"]] = {"DAT": dat, "EXT": ext, "2EX": ex2}
        check_extended_grid(src, e, dat, ext, rep, root / row["file_path"].lstrip("/"))
        offset = check_beats(src, e, dat, rep)
        check_cues(src, e, dat, ext, offset, rep)
        check_waveforms(src, e, dat, ext, rep, ex2)
    return anlz


def check_beats(
    src: str, e: dict[str, Any], dat: dict[str, Any], rep: Report
) -> int | None:
    """Beat grid (static and dynamic). Returns the track's clock offset in ms, if it has a grid."""
    title, want, have = e["title"], e["beats"], dat.get("beats", [])
    if not want:
        if have:
            rep.fail(
                "readback.beats.extra",
                src,
                f"{title!r}: a grid was written for a track that has none",
            )
        return None
    if abs(len(want) - len(have)) > 1:
        rep.fail(
            "readback.beats.count",
            src,
            f"{title!r}: grid has {len(want)} beats, read back {len(have)}",
        )
    if not have:
        return None
    # Rekordbox's clock runs a few ms behind the document's (MP3 and MP4 start offsets): that
    # is one shift per track, so the first beat sets it and every other position must follow.
    offset = have[0][2] - round(want[0][2] * 1000)
    if not 0 <= offset <= MAX_CLOCK_OFFSET_MS:
        rep.fail(
            "readback.beats.offset",
            src,
            f"{title!r}: first beat is {offset} ms from the document's",
        )
    bad_no = bad_tempo = bad_time = 0
    for (n, cbpm, t), (hn, hcbpm, ht) in zip(want, have, strict=False):
        bad_no += n != hn
        bad_tempo += abs(cbpm - hcbpm) > 1
        bad_time += abs(round(t * 1000) + offset - ht) > TIME_TOLERANCE_MS + 2
    for count, what in (
        (bad_no, "beat-in-bar numbers"),
        (bad_tempo, "tempos"),
        (bad_time, "times"),
    ):
        if count:
            rep.fail(
                f"readback.beats.{what.split()[0].split('-')[0]}",
                src,
                f"{title!r}: {count} of {len(want)} beat {what} differ from the document's grid",
            )
    return offset


def check_cues(
    src: str,
    e: dict[str, Any],
    dat: dict[str, Any],
    ext: dict[str, Any],
    offset: int | None,
    rep: Report,
) -> None:
    """Hot cues, memory cues and loops: slot, position, loop end, name, colour."""
    title = e["title"]
    raw = sorted(
        (c["slot"] + 1 if "slot" in c else 0, round(c["time"] * 1000), c)
        for c in e["cues"]
    )
    have = sorted(ext["cues"], key=lambda x: (x[0], x[1]))
    shift = 0 if offset is None else offset
    if offset is None and raw and have:
        # No grid to take the clock offset from: the first cue sets it, the rest must follow.
        shift = int(have[0][1]) - raw[0][1]
        if not 0 <= shift <= MAX_CLOCK_OFFSET_MS:
            rep.fail(
                "readback.cues.offset",
                src,
                f"{title!r}: first cue is {shift} ms from the document's",
            )
    want = []
    for hot, start, c in raw:
        end = round(c["end"] * 1000) + shift if c.get("end") is not None else None
        rgb = hex_rgb(c["color"]) if hot and c.get("color") else None
        want.append((hot, start + shift, end, c.get("name", ""), rgb))
    want.sort(key=lambda x: (x[0], x[1]))
    if len(want) != len(have):
        rep.fail(
            "readback.cues.count",
            src,
            f"{title!r}: {len(want)} cues written, PCO2 holds {len(have)}",
        )
    for w, h in zip(want, have, strict=False):
        if (w[0], w[3]) != (h[0], h[3]):
            rep.fail(
                "readback.cues.slot_or_name",
                src,
                f"{title!r}: cue wrote slot {w[0]} name {w[3]!r}, read slot {h[0]} name {h[3]!r}",
            )
        if abs(w[1] - h[1]) > TIME_TOLERANCE_MS:
            rep.fail(
                "readback.cues.position",
                src,
                f"{title!r}: cue at {w[1]} ms read back at {h[1]} ms",
            )
        if (w[2] is None) != (h[2] is None) or (
            w[2] is not None and abs(w[2] - h[2]) > TIME_TOLERANCE_MS
        ):
            rep.fail(
                "readback.cues.loop",
                src,
                f"{title!r}: loop end wrote {w[2]}, read {h[2]}",
            )
        if w[4] is not None and w[4] != h[4]:
            rep.fail(
                "readback.cues.color",
                src,
                f"{title!r}: hot cue {w[0]} colour wrote {w[4]}, read {h[4]}",
            )
    have_classic = sorted(dat["pcob"] + ext["pcob"], key=lambda x: (x[0], x[1]))
    # PCOB sits in both .DAT and .EXT as two lists (hot, memory); together they are the cues.
    if len(have_classic) != 2 * len(want) and len(have_classic) != len(want):
        rep.fail(
            "readback.cues.pcob",
            src,
            f"{title!r}: PCOB lists hold {len(have_classic)} entries for {len(want)} cues",
        )


FLAC_SYNC = (
    0xFF,
    0xF8,
)  # first byte; second byte with its low bit (blocking strategy) masked
BLOCK_SIZES = {1: 192, 2: 576, 3: 1152, 4: 2304, 5: 4608}
UTF8_LEADS = ((0x80, 0x7F, 0), (0xE0, 0x1F, 1), (0xF0, 0x0F, 2), (0xF8, 0x07, 3))
PVB2_POINTS, PVB2_ENTRY_BYTES, MAX_THOUSANDTHS = 400, 20, 999


ARTWORK_SMALL, ARTWORK_MEDIUM = 80, 240
JPEG_MARKER = 0xFF
JPEG_SOF_FIRST, JPEG_SOF_LAST, JPEG_NOT_SOF = 0xC0, 0xCF, (0xC4, 0xC8, 0xCC)
FLAC_BLOCK_FROM_END = (6, 7)  # block-size codes whose size is stored after the number
FLAC_BLOCK_256_BASE = 8


def jpeg_size(data: bytes) -> tuple[int, int] | None:
    """(width, height) from a JPEG's start-of-frame marker, or None if it is not a JPEG."""
    if data[:2] != b"\xff\xd8":
        return None
    pos = 2
    while pos + 9 < len(data):
        if data[pos] != JPEG_MARKER:
            return None
        marker = data[pos + 1]
        if JPEG_SOF_FIRST <= marker <= JPEG_SOF_LAST and marker not in JPEG_NOT_SOF:
            return (
                int.from_bytes(data[pos + 7 : pos + 9], "big"),
                int.from_bytes(data[pos + 5 : pos + 7], "big"),
            )
        pos += 2 + int.from_bytes(data[pos + 2 : pos + 4], "big")
    return None


def crc8(data: bytes) -> int:
    crc = 0
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def flac_frame_at(data: bytes, at: int, block: int) -> tuple[int, int] | None:
    """(first sample, samples) of the FLAC frame whose header starts at `at`, if one does."""
    if data[at] != FLAC_SYNC[0] or data[at + 1] & 0xFE != FLAC_SYNC[1]:
        return None
    variable = data[at + 1] & 1
    bs_code, sr_code = data[at + 2] >> 4, data[at + 2] & 0xF
    first = data[at + 4]
    top, mask, extra = next(t for t in UTF8_LEADS if first < t[0])
    del top
    num = first & mask
    for i in range(extra):
        num = (num << 6) | (data[at + 5 + i] & 0x3F)
    p = at + 5 + extra
    if bs_code in BLOCK_SIZES:
        samples = BLOCK_SIZES[bs_code]
    elif bs_code >= FLAC_BLOCK_256_BASE:
        samples = 256 << (bs_code - 8)
    else:  # 6 and 7: the size is stored after the numbers, in 8 or 16 bits
        width = 1 if bs_code == FLAC_BLOCK_FROM_END[0] else 2
        samples = int.from_bytes(data[p : p + width], "big") + 1
        p += width
    p += {12: 1, 13: 2, 14: 2}.get(sr_code, 0)
    if data[p] != crc8(data[at:p]):
        return None
    return (num if variable else num * block, samples)


def check_flac_index(
    src: str, e: dict[str, Any], audio: Path, vb: dict[str, Any], rep: Report
) -> None:
    """Every PVB2 point must start a real FLAC frame of the file on the stick."""
    data = audio.read_bytes()
    pos, block, total = 4, 0, 0
    while True:
        length = int.from_bytes(data[pos + 1 : pos + 4], "big")
        if (
            data[pos] & 0x7F == 0
        ):  # STREAMINFO: block size, then 36 bits of total samples
            block = int.from_bytes(data[pos + 4 : pos + 6], "big")
            total = (
                int.from_bytes(data[pos + 17 : pos + 18], "big") & 0x0F
            ) << 32 | int.from_bytes(data[pos + 18 : pos + 22], "big")
        last = data[pos] & 0x80
        pos += 4 + length
        if last:
            break
    wrong = 0 if vb["total"] == total else len(vb["points"])
    for sample, offset, samples in vb["points"]:
        frame = flac_frame_at(data, pos + offset, block)
        wrong += frame != (sample, samples)
    if wrong:
        rep.fail(
            "readback.pvb2.frames",
            src,
            f"{e['title']!r}: {wrong} of 400 PVB2 points do not start the FLAC frame they name",
        )


def check_pqt2(
    src: str, e: dict[str, Any], dat: dict[str, Any], ext: dict[str, Any], rep: Report
) -> None:
    """PQT2 (the extended grid) must repeat PQTZ."""
    title, beats, q2 = e["title"], dat.get("beats", []), ext.get("pqt2")
    if beats and q2 is None:
        rep.fail("readback.pqt2.missing", src, f"{title!r}: grid written, no PQT2")
    if q2 is not None:
        total = sum(b[0] + b[1] + b[2] for b in beats) & 0xFFFFFFFF
        want = {
            "count": len(beats),
            "first": list(beats[0]) if beats else None,
            "last": list(beats[-1]) if beats else None,
            "checksum": total,
            "tail": [0, 0],
        }
        for key, value in want.items():
            if q2[key] != value:
                rep.fail(
                    "readback.pqt2.header",
                    src,
                    f"{title!r}: PQT2 {key} is {q2[key]}, PQTZ says {value}",
                )
        if (
            len(q2["thousandths"]) != q2["count"]
            or max(q2["thousandths"], default=0) > MAX_THOUSANDTHS
        ):
            rep.fail(
                "readback.pqt2.fractions",
                src,
                f"{title!r}: PQT2 holds {len(q2['thousandths'])} values for {q2['count']} beats, or one above 999",
            )


def check_extended_grid(
    src: str,
    e: dict[str, Any],
    dat: dict[str, Any],
    ext: dict[str, Any],
    rep: Report,
    audio: Path,
) -> None:
    """PQT2 (the extended grid) must repeat PQTZ; PVB2 (the FLAC seek index) must be sane."""
    title = e["title"]
    check_pqt2(src, e, dat, ext, rep)
    vb = ext.get("pvb2")
    if vb is None:
        if e["filename"].lower().endswith(".flac"):
            rep.fail("readback.pvb2.missing", src, f"{title!r}: FLAC with no PVB2")
        return
    points = vb["points"]
    if (
        vb["count"] != len(points)
        or vb["entry_bytes"] != PVB2_ENTRY_BYTES
        or len(points) != PVB2_POINTS
        or points[0][:2] != [0, 0]
        or any(b[0] < a[0] or b[1] < a[1] for a, b in itertools.pairwise(points))
        or any(p[2] == 0 or p[0] + p[2] > vb["total"] for p in points)
    ):
        rep.fail(
            "readback.pvb2.shape",
            src,
            f"{title!r}: PVB2 is not a 400-point non-decreasing index that starts at 0 and fits the track",
        )
    elif audio.is_file():
        check_flac_index(src, e, audio, vb, rep)


def hex_rgb(color: str) -> tuple[int, int, int]:
    return (int(color[1:3], 16), int(color[3:5], 16), int(color[5:7], 16))


def check_three_band(
    src: str, e: dict[str, Any], wave: dict[str, list[int]], rep: Report
) -> None:
    title = e["title"]
    # The 3-band detail (.2EX) is the stored low, mid and high bands on 0..=127, exactly.
    if "PWV7" in wave and e["bands"] is not None:
        want7 = [q(v, 127) for v in e["bands"]]
        if wave["PWV7"] != want7:
            bad = sum(a != b for a, b in zip(wave["PWV7"], want7, strict=False))
            rep.fail(
                "readback.wave.PWV7",
                src,
                f"{title!r}: PWV7 differs from the stored bands in {bad} of {len(want7)} values",
            )
    if "PWV6" in wave and len(wave["PWV6"]) != WAVE_PWV4 * 3:
        rep.fail(
            "readback.wave.PWV6",
            src,
            f"{title!r}: PWV6 has {len(wave['PWV6'])} bytes, expected {WAVE_PWV4 * 3}",
        )


def check_waveforms(
    src: str,
    e: dict[str, Any],
    dat: dict[str, Any],
    ext: dict[str, Any],
    rep: Report,
    ex2: dict[str, Any],
) -> None:
    """Preview, colour and detail waveforms against the stored detail waveform."""
    title, pts = e["title"], e["wave"]
    wave = {**dat.get("wave", {}), **ext.get("wave", {}), **ex2.get("wave", {})}
    for kind in ("PWAV", "PWV2", "PWV3", "PWV4", "PWV5", "PWV6", "PWV7"):
        if pts is not None and kind not in wave:
            rep.fail(
                "readback.wave.missing",
                src,
                f"{title!r}: waveform section {kind} missing",
            )
        if pts is None and kind in wave:
            rep.fail(
                "readback.wave.invented",
                src,
                f"{title!r}: {kind} written but the document has no waveform",
            )
    if pts is None:
        return
    n = len(pts)
    h31 = [q(v, 31) for v in pts]
    exact = {
        "PWV3": [x & 0x1F for x in wave.get("PWV3", [])],
        "PWAV": [x & 0x1F for x in wave.get("PWAV", [])],
        "PWV2": [x & 0x0F for x in wave.get("PWV2", [])],
    }
    wants = {
        "PWV3": h31,
        "PWAV": windowed(h31, WAVE_PWAV),
        "PWV2": windowed([q(v, 15) for v in pts], WAVE_PWV2),
    }
    for kind, want in wants.items():
        if kind in wave and exact[kind] != want:
            bad = sum(a != b for a, b in zip(exact[kind], want, strict=False)) + abs(
                len(want) - len(exact[kind])
            )
            rep.fail(
                f"readback.wave.{kind}",
                src,
                f"{title!r}: {kind} heights differ from the stored waveform in {bad} of {len(want)} columns",
            )
    check_three_band(src, e, wave, rep)
    if "PWV4" in wave and len(wave["PWV4"]) != WAVE_PWV4 * 6:
        rep.fail(
            "readback.wave.PWV4",
            src,
            f"{title!r}: PWV4 has {len(wave['PWV4'])} bytes, expected {WAVE_PWV4 * 6}",
        )
    if "PWV5" in wave:
        if len(wave["PWV5"]) != n:
            rep.fail(
                "readback.wave.PWV5",
                src,
                f"{title!r}: PWV5 has {len(wave['PWV5'])} columns for {n} points",
            )
        # Cross-check inside the file, from the published layout (Deep Symmetry's analysis of
        # ANLZ files, which pyrekordbox implements): a PWV5 column is 3 bits red, green, blue
        # then 5 bits of height, and its height must match PWV3's for the same column.
        h5 = [(v >> 2) & 0x1F for v in wave["PWV5"]]
        h3 = exact["PWV3"]
        if (
            len(h5) == len(h3)
            and h3
            and (
                pearson(h5, h3) < HEIGHT_CORRELATION
                or sum(abs(a - b) for a, b in zip(h5, h3, strict=True)) / len(h3) > 1.0
            )
        ):
            rep.fail(
                "readback.wave.PWV5_layout",
                src,
                f"{title!r}: PWV5 heights (published layout) disagree with PWV3: correlation {pearson(h5, h3):.2f}, first columns {h5[3:9]} vs {h3[3:9]}",
            )


# ------------------------------------------------------------------- rekordcrate


def rekordcrate_failures(dump: dict[str, Any]) -> set[str]:
    return {a["path"] for a in dump["anlz"] if "error" in a}


def first_line(err: str) -> str:
    """The line of rekordcrate's backtrace that says what it could not read."""
    lines = [re.sub(r"\x1b\[[0-9;]*m", "", ln).strip(" ┆│") for ln in err.splitlines()]
    for needle in ("Unexpected value", "assertion failed: `(", "While parsing field"):
        for line in lines:
            if needle in line:
                return line[:120]
    return next((ln[:120] for ln in lines if "Error" in ln), "parse error")


def check_rekordcrate(
    dump: dict[str, Any],
    golden_dump: dict[str, Any],
    exp: dict[str, Any],
    anlz: dict[str, dict[str, Any]],
    rep: Report,
) -> dict[str, Any]:
    src = "rekordcrate"
    try:
        model = rekordcrate_model(dump["pdb"])
    except VerifyError as err:
        rep.fail("readback.pdb.parse", src, str(err))
        return empty_model()
    check_pdb_tracks(src, model, exp, rep)
    check_tree(src, model, exp, rep)
    by_title = {t["title"]: t for t in model["tracks"]}
    files = {a["path"]: a for a in dump["anlz"]}
    golden_bad = len(rekordcrate_failures(golden_dump))
    for e in exp["tracks"]:
        row = by_title.get(e["title"])
        if row is None:
            continue
        for ext in ("DAT", "EXT"):
            rel = row["analyze_path"].lstrip("/")
            rel = rel if ext == "DAT" else rel[:-3] + "EXT"
            entry = files.get(rel)
            if entry is None:
                rep.fail(
                    "readback.anlz.parse",
                    src,
                    f"{e['title']!r}: {rel} not found by the reader",
                )
            elif "error" in entry:
                gap = "cue_type" in entry["error"] or "len_comment" in entry["error"]
                rep.fail(
                    "readback.rekordcrate.cue_gap" if gap else "readback.anlz.parse",
                    src,
                    f"{e['title']!r}: {rel} does not parse ({first_line(entry['error'])}); "
                    f"{golden_bad} ANLZ files in Rekordbox's own golden export fail the same way",
                )
            else:
                compare_rekordcrate_file(
                    src, e, entry["sections"], anlz.get(e["title"]), rep
                )
    return model


def compare_rekordcrate_file(
    src: str,
    e: dict[str, Any],
    sections: list[dict[str, Any]],
    other: dict[str, Any] | None,
    rep: Report,
) -> None:
    """rekordcrate and pyrekordbox must agree with each other and with the document."""
    title = e["title"]
    by_kind: dict[str, list[dict[str, Any]]] = {}
    for s in sections:
        by_kind.setdefault(s["kind"], []).append(s)
    if other is not None:
        for g in by_kind.get("BeatGrid", []):
            if g["beats"] != other["DAT"].get("beats"):
                rep.fail(
                    "readback.readers_disagree.beats",
                    src,
                    f"{title!r}: rekordcrate and pyrekordbox read different beat grids",
                )
        for s in by_kind.get("WaveformDetail", []) + by_kind.get(
            "WaveformColorDetail", []
        ):
            kind = "PWV3" if s["kind"] == "WaveformDetail" else "PWV5"
            have = len(other["EXT"]["wave"].get(kind, []))
            if s["len"] != have:
                rep.fail(
                    "readback.readers_disagree.wave",
                    src,
                    f"{title!r}: {s['kind']} has {s['len']} columns for rekordcrate, {have} for pyrekordbox",
                )
        for s in by_kind.get("WaveformPreview", []):
            want = [b & 0x1F for b in other["DAT"]["wave"]["PWAV"]]
            if s["heights"] != want:
                rep.fail(
                    "readback.readers_disagree.wave",
                    src,
                    f"{title!r}: PWAV heights differ between the readers",
                )
        got = sorted(
            (q["hot_cue"], q["time"], q["loop_time"])
            for s in by_kind.get("CueList", [])
            for q in s["cues"]
        )
        want_cues = sorted(
            (h, t, NO_LOOP if lp is None else lp)
            for h, t, lp in other["DAT"]["pcob"] + other["EXT"]["pcob"]
        )
        if by_kind.get("CueList") and not set(got) <= set(want_cues):
            rep.fail(
                "readback.readers_disagree.cues",
                src,
                f"{title!r}: rekordcrate cue list {got} is not what pyrekordbox read {want_cues}",
            )


def cross_check_tables(a: dict[str, Any], b: dict[str, Any], rep: Report) -> None:
    for name in sorted(set(a["tables"]) | set(b["tables"])):
        ta, tb = a["tables"].get(name), b["tables"].get(name)
        if ta != tb:
            rep.fail(
                "readback.readers_disagree.tables",
                "kaitai-vs-rekordcrate",
                f"table {name}: kaitai {ta}, rekordcrate {tb}",
            )


def check_ext_pdb(root: Path, kt_dir: Path, rep: Report) -> dict[str, Any]:
    """exportExt.pdb (My Tags and friends): must parse, page chains intact."""
    path = root / "PIONEER" / "rekordbox" / "exportExt.pdb"
    if not path.is_file():
        rep.fail("readback.ext.missing", "kaitai", "exportExt.pdb is missing")
        return empty_model()
    try:
        return kaitai_model(path, kt_dir, ext=True)
    except parser_errors() as err:
        rep.fail(
            "readback.ext.parse",
            "kaitai",
            f"exportExt.pdb does not parse: {err!r}"[:300],
        )
        return empty_model()


# --------------------------------------------------------------------- golden diff


def diff_models(ours: dict[str, Any], gold: dict[str, Any]) -> dict[str, list[str]]:
    diffs: dict[str, list[str]] = {}

    def add(key: str, detail: str) -> None:
        diffs.setdefault(key, []).append(detail)

    if ours["page_size"] != gold["page_size"]:
        add("pdb.page_size", f"{gold['page_size']} -> {ours['page_size']}")
    for name in sorted(set(ours["tables"]) | set(gold["tables"])):
        o = ours["tables"].get(name, {"pages": 0, "rows": 0})
        g = gold["tables"].get(name, {"pages": 0, "rows": 0})
        if o["rows"] != g["rows"]:
            add(f"pdb.rows.{name}", f"golden {g['rows']}, ours {o['rows']}")
    og = {t["title"]: t for t in ours["tracks"]}
    gg = {t["title"]: t for t in gold["tracks"]}
    for title in sorted(set(gg) - set(og)):
        add("pdb.track.missing", title)
    for title in sorted(set(og) - set(gg)):
        add("pdb.track.extra", title)
    skip = {
        "id",
        "analyze_path",
        "artist_id",
        "album_id",
        "genre_id",
        "key_id",
        "artwork_id",
    }
    for title in sorted(set(og) & set(gg)):
        for f in [
            *(x for x in TRACK_FIELDS if x not in skip),
            "artist",
            "album",
            "genre",
            "key",
        ]:
            if og[title][f] != gg[title][f]:
                add(
                    f"pdb.track.field.{f}",
                    f"{title}: golden {gg[title][f]!r}, ours {og[title][f]!r}",
                )
    want, have = flatten_tree(actual_tree(gold)), flatten_tree(actual_tree(ours))
    for path in sorted(set(want) - set(have)):
        add("pdb.playlist.missing", path)
    for path in sorted(set(have) - set(want)):
        add("pdb.playlist.extra", path)
    for path in sorted(set(want) & set(have)):
        if want[path] != have[path]:
            add("pdb.playlist.order", path)
    return diffs


COVER_COLOUR_TOLERANCE = 40
COLOUR_CHANNELS = 3


def mean_colour(file: Path) -> tuple[int, ...]:
    """The picture's average colour (RGB), by scaling it to one pixel with ffmpeg."""
    cmd = ["ffmpeg", "-v", "error", "-i", str(file), "-vf", "scale=1:1"]
    cmd += ["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
    proc = subprocess.run(cmd, capture_output=True, check=False)
    if proc.returncode != 0 or len(proc.stdout) < COLOUR_CHANNELS:
        msg = f"ffmpeg could not read {file}: {proc.stderr[-500:]!r}"
        raise VerifyError(msg)
    raw = proc.stdout
    return tuple(raw[:3])


def diff_cover(
    title: str,
    ours: tuple[Path, str],
    gold: tuple[Path, str],
    add: Callable[[str, str], None],
) -> None:
    """Same tracks have a cover, and it is the same picture. Rekordbox numbers its artwork rows
    in an order of its own, so the rows are compared by the picture they show, not by name."""
    (o_root, o_art), (g_root, g_art) = ours, gold
    if bool(o_art) != bool(g_art):
        add("pdb.track.field.artwork", f"{title}: golden {g_art!r}, ours {o_art!r}")
        return
    if not o_art:
        return
    for suffix in ("", "_m"):
        o = mean_colour(o_root / o_art.lstrip("/").replace(".jpg", f"{suffix}.jpg"))
        g = mean_colour(g_root / g_art.lstrip("/").replace(".jpg", f"{suffix}.jpg"))
        if max(abs(a - b) for a, b in zip(o, g, strict=True)) > COVER_COLOUR_TOLERANCE:
            add(
                "artwork.colour",
                f"{title}: golden colour {g}, ours {o} ({suffix or 'small'})",
            )


def diff_anlz(
    ours_root: Path,
    ours: dict[str, Any],
    gold_root: Path,
    gold: dict[str, Any],
    diffs: dict[str, list[str]],
) -> None:
    def add(key: str, detail: str) -> None:
        diffs.setdefault(key, []).append(detail)

    og = {t["title"]: t for t in ours["tracks"]}
    gg = {t["title"]: t for t in gold["tracks"]}
    same: dict[str, list[float]] = {}
    err: dict[str, list[float]] = {}
    for title in sorted(set(og) & set(gg)):
        diff_cover(
            title,
            (ours_root, og[title]["artwork"]),
            (gold_root, gg[title]["artwork"]),
            add,
        )
        op = anlz_paths(ours_root, og[title]["analyze_path"])
        gp = anlz_paths(gold_root, gg[title]["analyze_path"])
        for kind in ("DAT", "EXT", "2EX"):
            o_ok, g_ok = op[kind].is_file(), gp[kind].is_file()
            if g_ok and not o_ok:
                add(f"anlz.file.{kind}.missing", title)
            if o_ok and not g_ok:
                add(f"anlz.file.{kind}.extra", title)
            if not (o_ok and g_ok):
                continue
            o, g = pyrekordbox_read(op[kind]), pyrekordbox_read(gp[kind])
            for tag in sorted(set(g["tags"]) - set(o["tags"])):
                add(f"anlz.{kind}.tag.{tag}.missing", title)
            for tag in sorted(set(o["tags"]) - set(g["tags"])):
                add(f"anlz.{kind}.tag.{tag}.extra", title)
            diff_content(kind, title, o, g, add, same, err)
    for tag, fractions in same.items():
        worst = min(fractions)
        if worst < 1.0:
            mean_err = sum(err[tag]) / len(err[tag])
            what = "heights" if tag in ("PWAV", "PWV3", "PWV5") else "values"
            if tag in APPROX_WAVES and mean_err > APPROX_WAVES[tag]:
                add(
                    f"anlz.wave.{tag}.error_too_large",
                    f"mean error {mean_err:.2f} against Rekordbox's, allowed {APPROX_WAVES[tag]}",
                )
            add(
                f"anlz.wave.{tag}.values",
                f"{what} equal to Rekordbox's: worst track {worst:.0%}, mean {sum(fractions) / len(fractions):.0%} over {len(fractions)} tracks; mean error {mean_err:.2f}",
            )


def diff_content(
    kind: str,
    title: str,
    o: dict[str, Any],
    g: dict[str, Any],
    add: Callable[[str, str], None],
    same: dict[str, list[float]],
    err: dict[str, list[float]],
) -> None:
    ob, gb = o.get("beats", []), g.get("beats", [])
    if kind == "DAT":
        if len(ob) != len(gb):
            add("anlz.PQTZ.beat_count", f"{title}: golden {len(gb)}, ours {len(ob)}")
        if [b[:2] for b in ob] != [b[:2] for b in gb] and len(ob) == len(gb):
            add(
                "anlz.PQTZ.beat_number_or_tempo",
                f"{title}: golden {gb[0][:2]}.., ours {ob[0][:2]}..",
            )
        if ob and gb:
            shift = {b[2] - a[2] for a, b in zip(gb, ob, strict=False)}
            if shift != {0}:
                add(
                    "anlz.PQTZ.time_ms",
                    f"{title}: ours minus golden {sorted(shift)[:4]} ms",
                )
    if kind == "EXT" and o.get("pvb2") and g.get("pvb2"):
        # Byte offsets depend on the encoder that made the audio (the corpus audio is made
        # again here); the samples and frame sizes do not. Offsets are checked against the
        # audio file itself in the read-back.
        bad = sum(
            [a[0], a[2]] != [b[0], b[2]]
            for a, b in zip(o["pvb2"]["points"], g["pvb2"]["points"], strict=False)
        )
        if bad or o["pvb2"]["total"] != g["pvb2"]["total"]:
            add(
                "anlz.PVB2.values",
                f"{title}: {bad} of 400 points differ from Rekordbox's",
            )
    if kind == "EXT" and sorted(g["cues"], key=repr) != sorted(o["cues"], key=repr):
        add(
            "anlz.PCO2.cues",
            f"{title}: golden {sorted(g['cues'], key=repr)}, ours {sorted(o['cues'], key=repr)}",
        )
    if sorted(g["pcob"], key=repr) != sorted(o["pcob"], key=repr):
        add(
            f"anlz.{kind}.PCOB.cues",
            f"{title}: golden {sorted(g['pcob'], key=repr)}, ours {sorted(o['pcob'], key=repr)}",
        )
    diff_waves(title, o, g, add, same, err)


def diff_waves(
    title: str,
    o: dict[str, Any],
    g: dict[str, Any],
    add: Callable[[str, str], None],
    same: dict[str, list[float]],
    err: dict[str, list[float]],
) -> None:
    for tag, gv in g.get("wave", {}).items():
        ov = o.get("wave", {}).get(tag)
        if ov is None:
            continue
        if len(ov) != len(gv):
            add(f"anlz.wave.{tag}.length", f"{title}: golden {len(gv)}, ours {len(ov)}")
            continue
        if tag in ("PWAV", "PWV3"):
            heights = [(a & 0x1F, b & 0x1F) for a, b in zip(ov, gv, strict=True)]
        elif tag == "PWV5":
            heights = [
                ((a >> 2) & 0x1F, (b >> 2) & 0x1F) for a, b in zip(ov, gv, strict=True)
            ]
        else:
            heights = list(zip(ov, gv, strict=True))
        same.setdefault(tag, []).append(
            sum(a == b for a, b in heights) / max(len(gv), 1)
        )
        err.setdefault(tag, []).append(
            sum(abs(a - b) for a, b in heights) / max(len(gv), 1)
        )


# ------------------------------------------------------------------------ main flow


def load_known() -> dict[str, str]:
    if not KNOWN_DIFFS.exists():
        return {}
    return {k: v["reason"] for k, v in json.loads(KNOWN_DIFFS.read_text()).items()}


def settle(
    rep: Report, *, stale_check: bool, update: bool, label: str = ""
) -> tuple[list[tuple[str, str]], list[tuple[str, str]]]:
    """Split a report into new problems and known ones; print both."""
    known = load_known()
    groups: dict[str, list[str]] = {}
    for key, msg in rep.failures:
        groups.setdefault(key, []).append(msg)
    new = [(k, m) for k, ms in groups.items() if k not in known for m in ms]
    old = [(k, ms[0]) for k, ms in groups.items() if k in known]
    say(
        f"\n{label}{len(groups)} kinds of problem or difference: {len(new)} new, {len(old)} known"
    )
    for key in sorted(groups):
        status = "known" if key in known else "NEW  "
        ms = groups[key]
        say(f"  [{status}] {key} x{len(ms)}")
        for m in ms[: 1 if key in known else 3]:
            say(f"           {m[:220]}")
    if stale_check:
        for key in sorted(set(known) - set(groups)):
            say(
                f"  [stale] {key} no longer happens: remove it from known-differences.json"
            )
            new.append(
                (key, "stale entry in known-differences.json: it no longer happens")
            )
    if update:
        merged = {
            k: {"reason": known.get(k, "TODO: explain"), "example": groups[k][0][:240]}
            for k in sorted(groups)
        }
        KNOWN_DIFFS.write_text(json.dumps(merged, indent=2, ensure_ascii=False) + "\n")
        say(f"wrote {KNOWN_DIFFS}")
        return [], old
    return new, old


@dataclass
class Readers:
    dumper: Path
    kt_dir: Path
    golden_dump: dict[str, Any]
    golden_model: dict[str, Any]
    golden_root: Path


def make_readers(golden: Path) -> Readers:
    dumper, kt_dir = build_dumper(), ensure_kaitai()
    golden_dump = json.loads(run([str(dumper), str(golden)]))
    golden_model = kaitai_model(golden / "PIONEER/rekordbox/export.pdb", kt_dir)
    return Readers(dumper, kt_dir, golden_dump, golden_model, golden)


def verify_export(
    root: Path, exp: dict[str, Any], rd: Readers, *, golden: bool
) -> Report:
    rep = Report()
    pdb = root / "PIONEER" / "rekordbox" / "export.pdb"
    if not pdb.is_file():
        rep.fail("readback.pdb.missing", "export", f"{pdb} does not exist")
        return rep
    try:
        kmodel = kaitai_model(pdb, rd.kt_dir)
    except parser_errors() as err:
        rep.fail(
            "readback.pdb.parse", "kaitai", f"export.pdb does not parse: {err!r}"[:300]
        )
        kmodel = empty_model()
    check_pdb_tracks("kaitai", kmodel, exp, rep)
    check_tree("kaitai", kmodel, exp, rep)
    check_layout(root, kmodel, exp, rep)
    ext_model = check_ext_pdb(root, rd.kt_dir, rep)
    dump = json.loads(run([str(rd.dumper), str(root)]))
    anlz = check_pyrekordbox(root, kmodel, exp, rep)
    rmodel = check_rekordcrate(dump, rd.golden_dump, exp, anlz, rep)
    cross_check_tables(kmodel, rmodel, rep)
    if golden:
        diffs = diff_models(kmodel, rd.golden_model)
        diff_anlz(root, kmodel, rd.golden_root, rd.golden_model, diffs)
        gold_ext = kaitai_model(
            rd.golden_root / "PIONEER/rekordbox/exportExt.pdb", rd.kt_dir, ext=True
        )
        for name in sorted(set(ext_model["tables"]) | set(gold_ext["tables"])):
            o = ext_model["tables"].get(name, {"rows": 0})["rows"]
            g = gold_ext["tables"].get(name, {"rows": 0})["rows"]
            if o != g:
                diffs.setdefault(f"ext.rows.{name}", []).append(f"golden {g}, ours {o}")
        for key, details in diffs.items():
            examples = "; ".join(details[:2])
            rep.fail(f"golden.{key}", "golden", f"x{len(details)}: {examples}")
    return rep


# ------------------------------------------------------------------------ the corpus


def build_corpus(tmp: Path, binary: Path, rd: Readers) -> tuple[Path, Path]:
    """Golden library -> openanalysis document -> stick written by the writer under test."""
    audio = tmp / "audio"
    run(
        [
            sys.executable,
            str(ROOT / "scripts" / "make-golden-corpus.py"),
            "--output-dir",
            str(audio),
        ]
    )
    stage = tmp / "stage"
    shutil.copytree(rd.golden_root / "PIONEER", stage / "PIONEER")
    by_number = {p.name[:2]: p for p in audio.iterdir() if p.name[:2].isdigit()}
    for t in rd.golden_model["tracks"]:
        src = by_number[t["filename"][:2]]
        dest = stage / t["file_path"].lstrip("/")
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dest)
    docs = tmp / "doc"
    docs.mkdir()
    doc = docs / "corpus.oa.json"
    run([str(binary), "convert", str(stage), "--from", "rekordbox-usb", "-o", str(doc)])
    data = json.loads(doc.read_text())
    for t in data["tracks"]:
        w = t["analysis"]["waveform_detail"]
        # A stick stores no length in seconds with decimals; the corpus tracks are 90 s, and the
        # stored waveform says how many 150-per-second points they had.
        t["audio"]["duration"] = (w["points"] - 0.5) / w["rate"]
    doc.write_text(json.dumps(data, indent=1, ensure_ascii=False))
    stick = tmp / "stick"
    proc = subprocess.run(
        [str(binary), "convert", str(doc), "--to", "rekordbox-usb", "-o", str(stick)],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        msg = f"the writer failed:\n{proc.stderr[-2000:]}"
        raise VerifyError(msg)
    say(
        "writer:",
        next(
            (ln for ln in proc.stderr.splitlines() if ln.startswith("wrote")),
            "(no summary line)",
        ),
    )
    return doc, stick


# ----------------------------------------------------------------------- self test


def kaitai_rows(parsed: Opaque, table_name: str) -> list[tuple[int, Opaque]]:
    """(byte offset in the file, row) for every present row of a table."""
    out = []
    for table in parsed.tables:
        if norm_table(table_type(table)) != table_name:
            continue
        ref = table.first_page
        while True:
            page = ref.body
            for group in page.row_groups or []:
                out.extend(
                    (ref.index * parsed.len_page + r.row_base, r.body)
                    for r in group.rows
                    if r.present
                )
            if ref.index == table.last_page.index:
                break
            ref = page.next_page
    return out


def mutate_truncate(root: Path, rd: Readers) -> None:
    pdb = root / "PIONEER/rekordbox/export.pdb"
    page = kaitai_open(pdb, rd.kt_dir)[0].len_page
    data = pdb.read_bytes()
    pdb.write_bytes(data[: len(data) - page * 2])


def mutate_swap_playlist(root: Path, rd: Readers) -> None:
    """Swap the first two tracks of the Warmup playlist (an order bug)."""
    pdb = root / "PIONEER/rekordbox/export.pdb"
    parsed, _ = kaitai_open(pdb, rd.kt_dir)
    pid = next(
        b.id
        for _off, b in kaitai_rows(parsed, "playlisttree")
        if b.name.body.text == "Warmup"
    )
    rows = [
        (b.entry_index, off)
        for off, b in kaitai_rows(parsed, "playlistentries")
        if b.playlist_id == pid
    ]
    (_, a), (_, b) = sorted(rows)[:2]
    data = bytearray(pdb.read_bytes())
    data[a + 4 : a + 8], data[b + 4 : b + 8] = data[b + 4 : b + 8], data[a + 4 : a + 8]
    pdb.write_bytes(bytes(data))


def mutate_bpm(root: Path, rd: Readers) -> None:
    pdb = root / "PIONEER/rekordbox/export.pdb"
    parsed, _ = kaitai_open(pdb, rd.kt_dir)
    off = (
        next(
            o
            for o, b in kaitai_rows(parsed, "tracks")
            if b.title.body.text == "Neon Corridor"
        )
        + 56
    )
    data = bytearray(pdb.read_bytes())
    data[off : off + 4] = (13000).to_bytes(4, "little")  # TrackRow.tempo
    pdb.write_bytes(bytes(data))


def _anlz_of(root: Path, rd: Readers, title: str, kind: str) -> Path:
    model = kaitai_model(root / "PIONEER/rekordbox/export.pdb", rd.kt_dir)
    row = next(t for t in model["tracks"] if t["title"] == title)
    return anlz_paths(root, row["analyze_path"])[kind]


def mutate_cue(root: Path, rd: Readers) -> None:
    """Nudge Neon Corridor's first hot cue by 5 ms in its .EXT file (the check allows 1 ms)."""
    ext = _anlz_of(root, rd, "Neon Corridor", "EXT")
    ms = next(c[1] for c in pyrekordbox_read(ext)["cues"] if c[0])
    data = bytearray(ext.read_bytes())
    at = data.find(ms.to_bytes(4, "big"))
    data[at : at + 4] = (ms + 5).to_bytes(4, "big")
    ext.write_bytes(bytes(data))


def mutate_waveform(root: Path, rd: Readers) -> None:
    dat = _anlz_of(root, rd, "Neon Corridor", "DAT")
    data = bytearray(dat.read_bytes())
    at = data.find(b"PWAV")
    data[at + 20 : at + 20 + WAVE_PWAV] = bytes(WAVE_PWAV)
    dat.write_bytes(bytes(data))


def mutate_pwv7(root: Path, rd: Readers) -> None:
    ex2 = _anlz_of(root, rd, "Neon Corridor", "2EX")
    data = bytearray(ex2.read_bytes())
    at = data.find(b"PWV7")
    data[at + 24 : at + 24 + 300] = bytes(300)
    ex2.write_bytes(bytes(data))


def mutate_pvb2(root: Path, rd: Readers) -> None:
    """Make Cinder Line's FLAC seek index run backwards (offsets of two points swapped)."""
    ext = _anlz_of(root, rd, "Cinder Line", "EXT")
    data = bytearray(ext.read_bytes())
    at = (
        data.find(b"PVB2") + 32
    )  # header, then 20-byte points: sample u8, offset u8, samples u4
    a, b = at + 20 * 10 + 8, at + 20 * 11 + 8
    data[a : a + 8], data[b : b + 8] = data[b : b + 8], data[a : a + 8]
    ext.write_bytes(bytes(data))


def mutate_artwork(root: Path, _rd: Readers) -> None:
    """Lose one cover image's medium size."""
    (root / "PIONEER/Artwork/00001/a1_m.jpg").unlink()


def mutate_beat(root: Path, rd: Readers) -> None:
    """Shift one beat of Neon Corridor's grid by 5 ms."""
    dat = _anlz_of(root, rd, "Neon Corridor", "DAT")
    beats = pyrekordbox_read(dat)["beats"]
    data = bytearray(dat.read_bytes())
    at = data.find(b"PQTZ") + 24 + 8 * 10  # header, then the 11th 8-byte entry
    time = int.from_bytes(data[at + 4 : at + 8], "big")  # beat u2, tempo u2, time u4
    if time != beats[10][2]:
        msg = "PQTZ entry not where expected"
        raise VerifyError(msg)
    data[at + 4 : at + 8] = (time + 5).to_bytes(4, "big")
    dat.write_bytes(bytes(data))


def mutate_drop_anlz(root: Path, rd: Readers) -> None:
    _anlz_of(root, rd, "Cinder Line", "EXT").unlink()


def mutate_audio(root: Path, rd: Readers) -> None:
    model = kaitai_model(root / "PIONEER/rekordbox/export.pdb", rd.kt_dir)
    (root / model["tracks"][3]["file_path"].lstrip("/")).unlink()


MUTATIONS: dict[str, Callable[[Path, Readers], None]] = {
    "export.pdb truncated (last 2 pages lost)": mutate_truncate,
    "two playlist entries swapped (an order bug)": mutate_swap_playlist,
    "wrong BPM in a track row": mutate_bpm,
    "hot cue moved by 5 ms in the ANLZ file": mutate_cue,
    "PWAV preview waveform zeroed": mutate_waveform,
    "3-band detail waveform (.2EX PWV7) zeroed": mutate_pwv7,
    "FLAC seek index (PVB2) out of order": mutate_pvb2,
    "a cover image missing": mutate_artwork,
    "one beat of the grid moved by 5 ms": mutate_beat,
    "an ANLZ .EXT file missing": mutate_drop_anlz,
    "an audio file missing (a PDB path leads nowhere)": mutate_audio,
}


def copy_stick(good: Path, broken: Path) -> None:
    """PIONEER copied (it gets damaged); the audio hard-linked (it is only read)."""
    shutil.copytree(good / "PIONEER", broken / "PIONEER")
    shutil.copytree(good / "Contents", broken / "Contents", copy_function=_link_or_copy)


def _link_or_copy(src: str, dst: str) -> None:
    try:
        os.link(src, dst)
    except OSError:
        shutil.copy2(src, dst)


def self_test(good: Path, exp: dict[str, Any], rd: Readers) -> bool:
    say("\n=== self-test: deliberately broken exports must be caught ===")
    all_caught = True
    known = load_known()
    for label, mutate in MUTATIONS.items():
        with tempfile.TemporaryDirectory(
            prefix="verify-rekordbox-usb-broken-", dir=good.parent
        ) as tmp:
            broken = Path(tmp) / "stick"
            copy_stick(good, broken)
            mutate(broken, rd)
            try:
                rep = verify_export(broken, exp, rd, golden=False)
            except parser_errors() as err:
                rep = Report()
                rep.fail("selftest.crash", "verify", f"crashed: {err!r}"[:200])
        new = [(k, m) for k, m in rep.failures if k not in known]
        all_caught &= bool(new)
        say(f"  {'CAUGHT' if new else 'MISSED':6} {label}")
        for _k, m in new[:2]:
            say(f"           {m[:200]}")
    return all_caught


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument(
        "--stick", type=Path, help="verify an existing export root (needs --doc)"
    )
    ap.add_argument(
        "--doc", type=Path, help="the .oa.json document the export was written from"
    )
    ap.add_argument(
        "--golden",
        type=Path,
        default=GOLDEN,
        help="the Rekordbox export to diff against (golden-v2 has the playlist change)",
    )
    ap.add_argument(
        "--bin", type=Path, default=DEFAULT_BIN, help="the openanalysis binary"
    )
    ap.add_argument(
        "--self-test", action="store_true", help="also prove broken exports fail"
    )
    ap.add_argument(
        "--update-known", action="store_true", help="rewrite known-differences.json"
    )
    ap.add_argument(
        "--keep", type=Path, help="write the corpus export here and keep it"
    )
    args = ap.parse_args()
    try:
        return run_all(args)
    except VerifyError as err:
        say(f"verify-rekordbox-usb: cannot run: {err}", file=sys.stderr)
        return 2


def describe(exp: dict[str, Any]) -> str:
    tree = flatten_tree(exp["tree"])
    lists = [v for v in tree.values() if isinstance(v, list)]
    parts = [
        f"{len(exp['tracks'])} tracks",
        f"{len(tree) - len(lists)} folders, {len(lists)} playlists with {sum(map(len, lists))} entries",
        f"{sum(len(t['cues']) for t in exp['tracks'])} cues and loops",
        f"{sum(len(t['beats']) for t in exp['tracks'])} beats in {sum(len(t['beats']) > 0 for t in exp['tracks'])} grids",
        f"{sum(len(t['wave'] or []) for t in exp['tracks'])} detail waveform points",
    ]
    return ", ".join(parts)


def run_all(args: argparse.Namespace) -> int:
    rd = make_readers(args.golden)
    with tempfile.TemporaryDirectory(prefix="verify-rekordbox-usb-") as tmp_name:
        tmp = Path(tmp_name)
        if args.stick:
            if not args.doc:
                msg = "--stick needs --doc"
                raise VerifyError(msg)
            stick, doc, full = args.stick, args.doc, False
        else:
            if not args.bin.exists():
                msg = f"{args.bin} not found: run `cargo build -p openanalysis-cli`"
                raise VerifyError(msg)
            doc, stick = build_corpus(tmp, args.bin, rd)
            full = True
            if args.keep:
                shutil.copytree(stick, args.keep, dirs_exist_ok=True)
        exp = load_expected(doc)
        say(f"verify-rekordbox-usb: {stick}")
        say("checking: " + describe(exp))
        rep = verify_export(stick, exp, rd, golden=full)
        new, _old = settle(rep, stale_check=full, update=args.update_known)
        say(
            f"\n{'FAIL' if new else 'OK'}: independent read-back"
            + (" and golden diff" if full else "")
        )
        ok = not new
        if args.self_test:
            caught = self_test(stick, exp, rd)
            say(
                "self-test: "
                + (
                    "every broken export was caught"
                    if caught
                    else "A BROKEN EXPORT SLIPPED THROUGH"
                )
            )
            ok &= caught
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
