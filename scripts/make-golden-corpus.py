#!/usr/bin/env python3
"""Generate the synthetic golden-corpus audio library for USB-export testing.

Synthesizes kick/hat/bass tracks with exactly known BPM, key root, and downbeat
positions, then encodes them across codecs and tag edge cases with ffmpeg.
Deterministic: re-running reproduces the same files (modulo encoder version).

Output: --output-dir (default target/golden-audio/, which is gitignored)
Ground truth: fixtures/rekordbox-golden/README.md

Usage: python3 scripts/make-golden-corpus.py
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import random
import shutil
import subprocess
import sys
import wave
from array import array
from pathlib import Path
from typing import Any


def say(*args: object, sep: str = " ", end: str = "\n") -> None:
    sys.stdout.write(sep.join(str(a) for a in args) + end)


ROOT = (Path(__file__).parent / "..").resolve()
DEFAULT_OUT = ROOT / "target" / "golden-audio"

# bpm spec: ("const", bpm) | ("ramp", start, end) | ("wobble", base, amp, period_s)
BpmSpec = tuple[Any, ...]
STANDARD_BAR_BEATS = 4  # 4/4 bars get hats; the waltz (3 beats) does not

LONG_TITLE = (
    "The Extraordinarily Long Title That Tests String Length Limits In The "
    "DeviceSQL Database Format And Truncation Behavior On Player Screens "
    "Including Scrolling Marquee Rendering (Original Extended Club Mix)"
)

NOTE_FREQS = {
    "E2": 82.41,
    "F2": 87.31,
    "G2": 98.00,
    "G#2": 103.83,
    "A2": 110.00,
    "A#2": 116.54,
    "B2": 123.47,
    "C3": 130.81,
    "C#3": 138.59,
    "D3": 146.83,
}

TRACKS: list[dict[str, Any]] = [
    # -- Group A: steady grids, codec + BPM/key variety, full tags --
    {
        "num": 1,
        "title": "Neon Corridor",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("const", 128.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
        "art": "red",
    },
    {
        "num": 2,
        "title": "Glass Harbor",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "House",
        "year": "2026",
        "bpm": ("const", 124.0),
        "root": "F2",
        "codec": "mp3_vbr",
        "sr": 44100,
    },
    {
        "num": 3,
        "title": "Cinder Line",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("const", 126.0),
        "root": "C3",
        "codec": "flac",
        "sr": 44100,
        "art": "blue",
    },
    {
        "num": 4,
        "title": "Vantablack Sun",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Melodic Techno",
        "year": "2025",
        "bpm": ("const", 130.0),
        "root": "G2",
        "codec": "flac",
        "sr": 48000,
    },
    {
        "num": 5,
        "title": "Meridian Drift",
        "artist": "Signal Bench",
        "album": "Golden Corpus Vol. 1",
        "genre": "Progressive House",
        "year": "2025",
        "bpm": ("const", 132.0),
        "root": "D3",
        "codec": "m4a",
        "sr": 44100,
        "art": "green",
    },
    {
        "num": 6,
        "title": "Copper Veil",
        "artist": "Signal Bench",
        "album": "Golden Corpus Vol. 1",
        "genre": "Electro",
        "year": "2024",
        "bpm": ("const", 140.0),
        "root": "E2",
        "codec": "aiff",
        "sr": 44100,
    },
    {
        "num": 7,
        "title": "Breakline Echo",
        "artist": "Signal Bench",
        "album": "Golden Corpus Vol. 1",
        "genre": "Drum & Bass",
        "year": "2026",
        "bpm": ("const", 174.0),
        "root": "B2",
        "codec": "mp3_cbr",
        "sr": 44100,
    },
    {
        "num": 8,
        "title": "Halfstep Ritual",
        "artist": "Signal Bench",
        "album": "Golden Corpus Vol. 1",
        "genre": "Dubstep",
        "year": "2026",
        "bpm": ("const", 87.5),
        "root": "G#2",
        "codec": "mp3_cbr",
        "sr": 44100,
    },
    {
        "num": 9,
        "title": "Fraction Theory",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Minimal",
        "year": "2025",
        "bpm": ("const", 122.3),
        "root": "A#2",
        "codec": "flac",
        "sr": 44100,
    },
    {
        "num": 10,
        "title": "Redshift Avenue",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Hard Techno",
        "year": "2026",
        "bpm": ("const", 150.0),
        "root": "C#3",
        "codec": "m4a",
        "sr": 44100,
    },
    # -- Group B: tag edge cases (steady 125 BPM / A min underneath) --
    {
        "num": 11,
        "title": "Größenwahn (Åccented Mix)",
        "artist": "Björn Dvořák",
        "album": "Éclat Übermaß",
        "genre": "Tech House",
        "year": "2026",
        "bpm": ("const", 125.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
    },
    {
        "num": 12,
        "title": "🔥東京テスト🔥 (Extended Mix)",
        "artist": "電気試験隊",
        "album": "実験アルバム",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("const", 125.0),
        "root": "A2",
        "codec": "flac",
        "sr": 44100,
        "art": "red",
    },
    {
        "num": 13,
        "title": LONG_TITLE,
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("const", 125.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
        "filename": "13 Test Pattern - The Extraordinarily Long Title.mp3",
    },
    {
        "num": 14,
        "title": "Untitled Signal",
        "artist": None,
        "album": None,
        "genre": None,
        "year": None,
        "bpm": ("const", 125.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
    },
    {
        "num": 15,
        "title": "No Album Here",
        "artist": "Signal Bench",
        "album": None,
        "genre": None,
        "year": None,
        "bpm": ("const", 125.0),
        "root": "A2",
        "codec": "m4a",
        "sr": 44100,
    },
    {
        "num": 16,
        "title": "Collab Anthem (feat. Second Artist & Third Artist)",
        "artist": "First Artist feat. Second Artist & Third Artist",
        "album": "Split Release",
        "genre": "House",
        "year": "2026",
        "bpm": ("const", 125.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
    },
    # -- Group C: grid stress --
    {
        "num": 17,
        "title": "Accelerant",
        "artist": "Grid Stress",
        "album": "Golden Corpus Vol. 1",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("ramp", 120.0, 130.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
    },
    {
        "num": 18,
        "title": "Loose Tape",
        "artist": "Grid Stress",
        "album": "Golden Corpus Vol. 1",
        "genre": "Live",
        "year": "2026",
        "bpm": ("wobble", 124.0, 1.5, 8.0),
        "root": "C3",
        "codec": "flac",
        "sr": 44100,
    },
    {
        "num": 19,
        "title": "Cold Open",
        "artist": "Grid Stress",
        "album": "Golden Corpus Vol. 1",
        "genre": "Melodic Techno",
        "year": "2026",
        "bpm": ("const", 128.0),
        "root": "A2",
        "codec": "mp3_cbr",
        "sr": 44100,
        "intro_pad": 16.0,
    },
    {
        "num": 20,
        "title": "Waltz Protocol",
        "artist": "Grid Stress",
        "album": "Golden Corpus Vol. 1",
        "genre": "Experimental",
        "year": "2026",
        "bpm": ("const", 120.0),
        "root": "G2",
        "codec": "aiff",
        "sr": 44100,
        "beats_per_bar": 3,
    },
    {
        "num": 21,
        "title": "Sprint",
        "artist": "Grid Stress",
        "album": "Golden Corpus Vol. 1",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("const", 128.0),
        "root": "E2",
        "codec": "mp3_cbr",
        "sr": 44100,
        "duration": 45.0,
    },
    {
        "num": 22,
        "title": "Raw Signal",
        "artist": "Test Pattern",
        "album": "Golden Corpus Vol. 1",
        "genre": "Techno",
        "year": "2026",
        "bpm": ("const", 126.0),
        "root": "C3",
        "codec": "wav",
        "sr": 44100,
    },
]

CODECS = {
    "mp3_cbr": ("mp3", ["-c:a", "libmp3lame", "-b:a", "320k"]),
    "mp3_vbr": ("mp3", ["-c:a", "libmp3lame", "-q:a", "0"]),
    "flac": ("flac", ["-c:a", "flac"]),
    "m4a": ("m4a", ["-c:a", "aac", "-b:a", "256k"]),
    "aiff": ("aiff", ["-c:a", "pcm_s16be"]),
    "wav": ("wav", ["-c:a", "pcm_s16le"]),
}

ART_COLORS = {"red": "0xE23A2E", "blue": "0x2E6BE2", "green": "0x2EA05A"}


def bpm_at(spec: BpmSpec, t: float, duration: float) -> float:
    kind = spec[0]
    if kind == "const":
        return spec[1]
    if kind == "ramp":
        return spec[1] + (spec[2] - spec[1]) * (t / duration)
    if kind == "wobble":
        return spec[1] + spec[2] * math.sin(2 * math.pi * t / spec[3])
    raise ValueError(kind)


def beat_times(spec: BpmSpec, t0: float, t1: float, duration: float) -> list[float]:
    """Beat onset times in [t0, t1), integrating the tempo curve."""
    if spec[0] == "const":
        interval = 60.0 / spec[1]
        times: list[float] = []
        t = t0
        while t < t1:
            times.append(t)
            t += interval
        return times
    times = []
    t, phase, next_beat = t0, 0.0, 0.0
    dt = 0.0005
    while t < t1:
        if phase >= next_beat:
            times.append(t)
            next_beat += 1.0
        phase += bpm_at(spec, t - t0, duration) / 60.0 * dt
        t += dt
    return times


def synth_kick(sr: int, amp: float) -> array[float]:
    n = int(0.30 * sr)
    out = array("f", bytes(4 * n))
    phase = 0.0
    for i in range(n):
        t = i / sr
        freq = 48.0 + 112.0 * math.exp(-t / 0.035)
        phase += 2 * math.pi * freq / sr
        env = math.exp(-t / 0.09) * min(1.0, t / 0.002)
        out[i] = amp * env * math.sin(phase)
    return out


def synth_hat(sr: int, amp: float, seed: int = 42) -> array[float]:
    rng = random.Random(seed)
    n = int(0.06 * sr)
    out = array("f", bytes(4 * n))
    for i in range(n):
        t = i / sr
        out[i] = amp * math.exp(-t / 0.014) * (rng.random() * 2 - 1)
    return out


def synth_bass_note(sr: int, freq: float, amp: float) -> array[float]:
    n = int(0.28 * sr)
    out = array("f", bytes(4 * n))
    for i in range(n):
        t = i / sr
        env = math.exp(-t / 0.22) * min(1.0, t / 0.004)
        out[i] = (
            amp
            * env
            * (
                math.sin(2 * math.pi * freq * t)
                + 0.30 * math.sin(4 * math.pi * freq * t)
            )
        )
    return out


def mix(master: array[float], burst: array[float], offset: int) -> None:
    end = min(len(master), offset + len(burst))
    for i in range(offset, end):
        master[i] += burst[i - offset]


def render(track: dict[str, Any]) -> array[int]:
    sr = track["sr"]
    duration = track.get("duration", 90.0)
    intro_pad = track.get("intro_pad", 0.0)
    beats_per_bar = track.get("beats_per_bar", 4)
    total = int(duration * sr)
    master = array("f", bytes(4 * total))

    root = NOTE_FREQS[track["root"]]
    kick = synth_kick(sr, 0.85)
    kick_accent = synth_kick(sr, 1.0)
    hat = synth_hat(sr, 0.22)
    # minor triad arpeggio: root, minor third (+3 st), fifth (+7 st), octave
    semis = [0, 3, 7, 12]
    bass = {s: synth_bass_note(sr, root * 2 ** (s / 12.0), 0.32) for s in semis}
    # eighth-note arpeggio pattern per 4/4 bar (waltz uses first 6)
    arp = [0, 0, 3, 3, 7, 7, 12, 7]

    # beatless intro: sustained minor-triad pad (grid-anchor stress case)
    if intro_pad > 0:
        for i in range(int(intro_pad * sr)):
            t = i / sr
            env = min(1.0, t / 2.0) * min(1.0, (intro_pad - t) / 1.0) * 0.13
            master[i] = env * sum(
                math.sin(2 * math.pi * root * 2 ** (s / 12.0) * t) for s in (0, 3, 7)
            )

    beats = beat_times(track["bpm"], intro_pad, duration - 1.5, duration - intro_pad)
    for b, t in enumerate(beats):
        mix(master, kick_accent if b % beats_per_bar == 0 else kick, int(t * sr))
        next_t = (
            beats[b + 1] if b + 1 < len(beats) else t + (t - beats[b - 1] if b else 0.5)
        )
        half = (next_t - t) / 2.0
        if beats_per_bar == STANDARD_BAR_BEATS:
            mix(master, hat, int((t + half) * sr))
        eighth_in_bar = (b % beats_per_bar) * 2
        mix(master, bass[arp[eighth_in_bar]], int(t * sr))
        mix(master, bass[arp[eighth_in_bar + 1]], int((t + half) * sr))

    # fade-out and clamp
    fade = int(1.5 * sr)
    for i in range(max(0, total - fade), total):
        master[i] *= (total - i) / fade
    pcm = array("h", bytes(2 * 2 * total))  # interleaved stereo
    for i in range(total):
        v = int(max(-1.0, min(1.0, master[i] * 0.9)) * 32767)
        pcm[2 * i] = v
        pcm[2 * i + 1] = v
    return pcm


def write_wav(path: Path, sr: int, pcm: array[int]) -> None:
    with wave.open(str(path), "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(sr)
        w.writeframes(pcm.tobytes())


def make_art(color: str, path: Path) -> None:
    subprocess.run(
        [
            ffmpeg_path(),
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            f"color=c={ART_COLORS[color]}:s=600x600:d=1",
            "-frames:v",
            "1",
            str(path),
        ],
        check=True,
    )


def ffmpeg_path() -> str:
    found = shutil.which("ffmpeg")
    if found is None:
        sys.exit("ffmpeg is required (brew install ffmpeg)")
    return found


def sanitize(name: str) -> str:
    return "".join("_" if c in "/\\:" else c for c in name)


def encode(
    track: dict[str, Any],
    wav_path: Path,
    art_paths: dict[str, Path],
    out_dir: Path,
) -> str:
    ext, codec_args = CODECS[track["codec"]]
    if "filename" in track:
        out_name = track["filename"]
    else:
        artist = track.get("artist")
        base = (
            f"{track['num']:02d} {artist} - {track['title']}"
            if artist
            else f"{track['num']:02d} {track['title']}"
        )
        out_name = f"{sanitize(base)}.{ext}"
    out_path = out_dir / out_name

    cmd = [ffmpeg_path(), "-y", "-v", "error", "-i", str(wav_path)]
    art = track.get("art")
    if art and ext in ("mp3", "flac", "m4a"):
        cmd += [
            "-i",
            str(art_paths[art]),
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:v",
            "mjpeg",
            "-metadata:s:v",
            "comment=Cover (front)",
        ]
        if ext != "mp3":
            cmd += ["-disposition:v", "attached_pic"]
    else:
        cmd += ["-map", "0:a"]
    cmd += codec_args
    if ext == "mp3":
        cmd += ["-id3v2_version", "3"]
    elif ext == "aiff":
        cmd += ["-write_id3v2", "1"]  # AIFF drops tags without an ID3 chunk
    for key, field in [
        ("title", "title"),
        ("artist", "artist"),
        ("album", "album"),
        ("genre", "genre"),
        ("year", "date"),
    ]:
        if track.get(key):
            cmd += ["-metadata", f"{field}={track[key]}"]
    cmd += ["-metadata", f"track={track['num']}", str(out_path)]
    subprocess.run(cmd, check=True)
    return out_name


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output-dir", help="Generate into an isolated fixture directory"
    )
    args = parser.parse_args()
    out_dir = Path(args.output_dir).resolve() if args.output_dir else DEFAULT_OUT
    ffmpeg = ffmpeg_path()
    out_dir.mkdir(parents=True, exist_ok=True)
    tmp = out_dir / ".tmp"
    tmp.mkdir(parents=True, exist_ok=True)
    art_paths: dict[str, Path] = {}
    for color in ART_COLORS:
        art_paths[color] = tmp / f"art_{color}.jpg"
        make_art(color, art_paths[color])
    files = []
    for track in TRACKS:
        wav_path = tmp / f"{track['num']:02d}.wav"
        write_wav(wav_path, track["sr"], render(track))
        name = encode(track, wav_path, art_paths, out_dir)
        content = (out_dir / name).read_bytes()
        files.append(
            {
                "id": f"golden-{track['num']:02d}",
                "path": name,
                "sha256": hashlib.sha256(content).hexdigest(),
                "size": len(content),
                "sample_rate": track["sr"],
                "duration": track.get("duration", 90.0),
            }
        )
        spec = track["bpm"]
        bpm_desc = (
            f"{spec[1]}"
            if spec[0] == "const"
            else f"{spec[0]} {spec[1]}\u2013{spec[2]}"
        )
        say(f"  {name}  [{bpm_desc} BPM, root {track['root']}]")
    shutil.rmtree(tmp)
    generator_sha = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    manifest = {
        "version": 1,
        "generator_sha256": generator_sha,
        "python": sys.version.split()[0],
        "ffmpeg": subprocess.check_output([ffmpeg, "-version"], text=True).splitlines()[
            0
        ],
        "files": files,
    }
    with (out_dir / "manifest.json").open("w", encoding="utf-8") as manifest_file:
        json.dump(manifest, manifest_file, ensure_ascii=False, indent=2)
        manifest_file.write("\n")
    say(f"\nDone → {out_dir}")


if __name__ == "__main__":
    main()
