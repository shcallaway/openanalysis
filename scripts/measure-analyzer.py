#!/usr/bin/env python3
"""Scores `openanalysis-analyze` against a Rekordbox XML export (tools layer, not shipped).

usage: measure-analyzer.py XML ANALYZED.oa.json [--trusted FILE] [--baseline DIR] [--out FILE]

XML: the Rekordbox collection export (its TRACK `Location` file stem names the track).
ANALYZED: a library written by `openanalysis-analyze --library` over the same audio files;
    each track's `path_hints[0]` is `<stem>.<ext>`.
--trusted: file with one stem per line (tracks he has put in playlists: grids he relies on).
--baseline: a folder of `<stem>.<ext>.oa.json` sidecars (the values the app currently holds),
    scored the same way, as the no-regression reference.

Scores per track: tempo (within 0.1 BPM, or a musical-ratio error), grid (median beat offset
and downbeat), key (exact and MIREX weighted). Lossless files are exact; MP3 and AAC grid timing
is reported apart because Rekordbox's offsets for them are unmeasured.
"""

import argparse
import html
import json
import re
import statistics
import sys
from dataclasses import dataclass, field
from pathlib import Path
from urllib.parse import unquote

LOSSLESS = {"flac", "wav", "aiff", "aif"}
TEMPO_EXACT_BPM = 0.1
RATIO_TOLERANCE = 0.01
CONSTANT_TEMPO_BPM = 0.015
OFFSET_BAR_SECONDS = 0.010
SEMITONES = 12
MINOR_THIRD = 3
FAMILY = (1 / 3, 0.5, 2 / 3, 0.75, 0.8, 1.25, 4 / 3, 1.5, 2.0, 3.0)
NOTES = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}
CAMELOT_MAJOR = {
    1: 11,
    2: 6,
    3: 1,
    4: 8,
    5: 3,
    6: 10,
    7: 5,
    8: 0,
    9: 7,
    10: 2,
    11: 9,
    12: 4,
}
CAMELOT_MINOR = {
    1: 8,
    2: 3,
    3: 10,
    4: 5,
    5: 0,
    6: 7,
    7: 2,
    8: 9,
    9: 4,
    10: 11,
    11: 6,
    12: 1,
}

Key = tuple[int, str]


def parse_key(text: str | None) -> Key | None:
    """(tonic pitch class, "major" or "minor") from `A:minor`, `Am`, `F#m`, `Db` or `8A`."""
    if not text or text.strip().upper() == "N":
        return None
    text = text.strip()
    camelot = re.fullmatch(r"(\d{1,2})([ABab])", text)
    if camelot:
        n, letter = int(camelot.group(1)), camelot.group(2).upper()
        if n not in CAMELOT_MAJOR:
            return None
        return (
            (CAMELOT_MAJOR[n], "major")
            if letter == "B"
            else (CAMELOT_MINOR[n], "minor")
        )
    named = re.fullmatch(r"([A-Ga-g])([#b♯♭]?)(?::?(major|minor|maj|min|m|M)?)", text)
    if not named:
        return None
    pc = NOTES[named.group(1).upper()]
    pc += {"#": 1, "♯": 1, "b": -1, "♭": -1}.get(named.group(2), 0)
    mode = "minor" if named.group(3) in ("minor", "min", "m") else "major"
    return pc % 12, mode


def mirex(a: Key | None, b: Key | None) -> float:
    if a is None or b is None:
        return 0.0
    if a == b:
        return 1.0
    (pa, ma), (pb, mb) = a, b
    if ma == mb and (pa - pb) % SEMITONES in (5, 7):
        return 0.5
    if ma != mb:
        major, minor = (a, b) if ma == "major" else (b, a)
        if (major[0] - minor[0]) % SEMITONES == MINOR_THIRD:
            return 0.3
        if pa == pb:
            return 0.2
    return 0.0


class Grid:
    """A constant grid: beat times `first + k * 60 / bpm`, a downbeat every `bpb` beats."""

    def __init__(self, bpm: float, first_downbeat: float, bpb: int = 4) -> None:
        self.bpm = bpm
        self.first = first_downbeat
        self.bpb = bpb

    @property
    def period(self) -> float:
        return 60.0 / self.bpm


@dataclass
class RefTrack:
    """The parts of a Rekordbox `TRACK` the scoring uses."""

    tonality: str | None
    tempos: list[dict[str, str]] = field(default_factory=list)


ATTR = re.compile(r'(\w+)="([^"]*)"')
TRACK = re.compile(r'<TRACK\s((?:[^>"]|"[^"]*")*)>(.*?)</TRACK>', re.DOTALL)
TEMPO = re.compile(r"<TEMPO\s([^>]*?)/?>")


def load_reference(path: Path) -> dict[str, RefTrack]:
    """Collection tracks by the file stem of their `Location`."""
    text = path.read_text(encoding="utf-8")
    start = text.index("<COLLECTION")
    end = text.index("</COLLECTION>")
    tracks: dict[str, RefTrack] = {}
    for match in TRACK.finditer(text[start:end]):
        attrs = {k: html.unescape(v) for k, v in ATTR.findall(match.group(1))}
        tempos = [
            {k: html.unescape(v) for k, v in ATTR.findall(t)}
            for t in TEMPO.findall(match.group(2))
        ]
        location = unquote(attrs.get("Location", ""))
        tracks[Path(location).stem] = RefTrack(attrs.get("Tonality"), tempos)
    return tracks


def reference_grid(track: RefTrack) -> tuple[Grid | None, bool]:
    """The first Rekordbox tempo segment as a grid, and whether the whole track is constant."""
    tempos = track.tempos
    if not tempos:
        return None, False
    first = tempos[0]
    bpm = float(first.get("Bpm", "0"))
    if bpm <= 0:
        return None, False
    constant = all(
        abs(float(t.get("Bpm", "0")) - bpm) < CONSTANT_TEMPO_BPM for t in tempos
    )
    battito = int(first.get("Battito", "1"))
    start = float(first.get("Inizio", "0"))
    # `Battito` is the beat number at `Inizio`; the next downbeat is (5 - battito) % 4 beats on.
    downbeat = start + ((5 - battito) % 4) * 60.0 / bpm
    return Grid(bpm, downbeat), constant


def tempo_class(measured: float, reference: float) -> str:
    if abs(measured - reference) <= TEMPO_EXACT_BPM:
        return "exact"
    ratio = measured / reference
    if any(abs(ratio - r) <= RATIO_TOLERANCE for r in FAMILY):
        return "family"
    return "other"


def beat_offsets(candidate: Grid, reference: Grid, duration: float) -> list[float]:
    """Seconds from each candidate beat to the nearest reference beat, over the track."""
    offsets = []
    k = 0
    while True:
        t = candidate.first + k * candidate.period
        if t > duration:
            break
        n = round((t - reference.first) / reference.period)
        offsets.append(abs(t - (reference.first + n * reference.period)))
        k += 1
    return offsets


def downbeat_match(candidate: Grid, reference: Grid) -> bool:
    k = round((reference.first - candidate.first) / candidate.period)
    return k % candidate.bpb == 0


def pct(n: int, d: int) -> float:
    return round(100.0 * n / d, 1) if d else float("nan")


class Tally:
    def __init__(self) -> None:
        self.tracks = 0
        self.tempo_exact = 0
        self.tempo_family = 0
        self.tempo_scored = 0
        self.grid_scored = 0
        self.offset_ok = 0
        self.downbeat_ok = 0
        self.offsets: list[float] = []
        self.key_scored = 0
        self.key_exact = 0
        self.key_score = 0.0
        self.has_grid = 0

    def report(self) -> dict[str, object]:
        return {
            "tracks": self.tracks,
            "grid_coverage_pct": pct(self.has_grid, self.tracks),
            "tempo_scored": self.tempo_scored,
            "tempo_within_0.1_pct": pct(self.tempo_exact, self.tempo_scored),
            "tempo_musical_ratio_pct": pct(self.tempo_family, self.tempo_scored),
            "grid_scored": self.grid_scored,
            "beat_offset_le_10ms_pct": pct(self.offset_ok, self.grid_scored),
            "downbeat_match_pct": pct(self.downbeat_ok, self.grid_scored),
            "median_offset_ms_all": round(1000 * statistics.median(self.offsets), 2)
            if self.offsets
            else None,
            "key_scored": self.key_scored,
            "key_exact_pct": pct(self.key_exact, self.key_scored),
            "key_mirex": round(self.key_score / self.key_scored, 3)
            if self.key_scored
            else None,
        }


def score(
    tally: Tally,
    measured: dict[str, object],
    track: RefTrack,
    duration: float,
    *,
    trusted: bool,
) -> None:
    ref_grid, constant = reference_grid(track)
    tally.tracks += 1
    candidate = measured.get("grid")
    bpm = measured.get("bpm")
    if isinstance(candidate, Grid):
        tally.has_grid += 1
    if ref_grid is not None and constant and isinstance(bpm, float):
        tally.tempo_scored += 1
        cls = tempo_class(bpm, ref_grid.bpm)
        tally.tempo_exact += cls == "exact"
        tally.tempo_family += cls in ("exact", "family")
    if trusted and ref_grid is not None and constant and isinstance(candidate, Grid):
        tally.grid_scored += 1
        offsets = beat_offsets(candidate, ref_grid, duration)
        median = statistics.median(offsets) if offsets else 1.0
        tally.offsets.append(median)
        tally.offset_ok += median <= OFFSET_BAR_SECONDS
        tally.downbeat_ok += downbeat_match(candidate, ref_grid)
    ref_key = parse_key(track.tonality)
    if ref_key is not None:
        tally.key_scored += 1
        raw_key = measured.get("key")
        got = parse_key(raw_key if isinstance(raw_key, str) else None)
        tally.key_exact += got == ref_key
        tally.key_score += mirex(got, ref_key)


def from_document(track: dict[str, object]) -> dict[str, object]:
    analysis = track.get("analysis") or {}
    if not isinstance(analysis, dict):
        return {}
    out: dict[str, object] = {}
    grid = analysis.get("grid")
    if isinstance(grid, dict) and grid.get("markers"):
        marker = grid["markers"][0]
        bpb = int(grid.get("beats_per_bar", 4))
        bpm = float(marker["bpm"])
        # `bar_beat` is the marker's beat number in its bar (default 1): the next downbeat is
        # (bpb - (bar_beat - 1)) % bpb beats on.
        ahead = (bpb - (int(marker.get("bar_beat", 1)) - 1)) % bpb
        out["grid"] = Grid(bpm, float(marker["time"]) + ahead * 60.0 / bpm, bpb)
        out["bpm"] = bpm
    elif isinstance(analysis.get("tempo"), dict):
        out["bpm"] = float(analysis["tempo"]["bpm"])
    key = analysis.get("key")
    if isinstance(key, dict):
        out["key"] = key.get("value")
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("xml", type=Path)
    parser.add_argument("analyzed", type=Path)
    parser.add_argument("--trusted", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    trusted: set[str] = set()
    if args.trusted:
        trusted = {
            ln.strip() for ln in args.trusted.read_text().splitlines() if ln.strip()
        }
    baseline_dir: Path | None = args.baseline

    tracks = load_reference(args.xml)
    analyzed = json.loads(args.analyzed.read_text())["tracks"]
    groups = ("all", "trusted", "trusted lossless", "trusted mp3/aac")
    mine = {g: Tally() for g in groups}
    base = {g: Tally() for g in groups}
    missing = 0
    for t in analyzed:
        name = Path(t["identity"]["path_hints"][0]).stem
        ext = Path(t["identity"]["path_hints"][0]).suffix.lstrip(".").lower()
        ref = tracks.get(name)
        if ref is None:
            missing += 1
            continue
        duration = float(t["audio"]["duration"])
        is_trusted = name in trusted
        chosen = ["all"]
        if is_trusted:
            chosen += [
                "trusted",
                "trusted lossless" if ext in LOSSLESS else "trusted mp3/aac",
            ]
        values = from_document(t)
        base_values: dict[str, object] | None = None
        if baseline_dir is not None:
            sidecar = (
                baseline_dir / f"{Path(t['identity']['path_hints'][0]).name}.oa.json"
            )
            if sidecar.exists():
                base_values = from_document(
                    json.loads(sidecar.read_text())["tracks"][0]
                )
        for g in chosen:
            score(mine[g], values, ref, duration, trusted=is_trusted)
            if base_values is not None:
                score(base[g], base_values, ref, duration, trusted=is_trusted)
    result = {
        "analyzer": {g: mine[g].report() for g in groups},
        "baseline": {g: base[g].report() for g in groups} if baseline_dir else None,
        "analyzed_tracks_not_in_xml": missing,
    }
    text = json.dumps(result, indent=2)
    if args.out:
        args.out.write_text(text + "\n")
    sys.stdout.write(text + "\n")


if __name__ == "__main__":
    main()
