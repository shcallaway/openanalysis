#!/usr/bin/env python3
"""Write the detail waveform vector (spec section 10a) for click-44k.flac.

Output: click-44k.flac.oa.json (a sidecar with `analysis.waveform_detail`) and
click-44k.flac.oa.waveform (the binary file it points at). Deterministic: running it
twice gives the same bytes.

What the vector pins down is the part of section 10a every implementation must agree
on: which samples fall in which point, the `all` value (peak absolute sample over all
channels, linear, 255 = full scale), the byte layout, and the binding to the audio by
`audio_sha256`. Band filters are writer-defined, so the band values here are idealised:
the clicks are a 2 kHz tone, which is written wholly to `mid` (`low` and `high` are 0).

Run from the repo root:  python3 vectors/waveform.py
"""

import hashlib
import json
import struct
from pathlib import Path

from generate import DURATION_S, click_pcm

HERE = Path(__file__).resolve().parent
AUDIO = "click-44k.flac"
RATE = 44100
POINTS_PER_SECOND = 150
FULL_SCALE = 32768  # 16-bit samples: full scale is 2^15
FLAC_LAST_BLOCK = 0x80
FLAC_MAGIC = b"fLaC"
NOT_FLAC = "not a FLAC file"


def flac_audio_sha256(path: Path) -> str:
    """Spec section 3.2: the bytes after the last FLAC metadata block."""
    data = path.read_bytes()
    if not data.startswith(FLAC_MAGIC):
        raise ValueError(NOT_FLAC)
    pos = len(FLAC_MAGIC)
    while True:
        header = data[pos]
        length = struct.unpack(">I", b"\0" + data[pos + 1 : pos + 4])[0]
        pos += 4 + length
        if header & FLAC_LAST_BLOCK:
            break
    return hashlib.sha256(data[pos:]).hexdigest()


def quantise(peak: int) -> int:
    return min(255, round(min(1.0, peak / FULL_SCALE) * 255))


def waveform_bytes() -> tuple[bytes, int]:
    pcm = click_pcm(RATE)
    points = -(-round(DURATION_S * RATE) * POINTS_PER_SECOND // RATE)  # ceil
    peaks = [0] * points
    for n, s in enumerate(pcm):
        i = n * POINTS_PER_SECOND // RATE
        peaks[i] = max(peaks[i], abs(s))
    out = bytearray()
    for p in peaks:
        v = quantise(p)
        out += bytes([v, 0, v, 0])  # all, low, mid, high
    return bytes(out), points


def main() -> None:
    data, points = waveform_bytes()
    wave_name = f"{AUDIO}.oa.waveform"
    (HERE / wave_name).write_bytes(data)
    audio = HERE / AUDIO
    doc = {
        "format": "openanalysis",
        "version": "1.1",
        "generator": {"name": "openanalysis vectors"},
        "tracks": [
            {
                "id": "019b4c6e-2f00-7a10-8c3e-5b1d2e7f9a02",
                "identity": {
                    "audio_sha256": flac_audio_sha256(audio),
                    "size_bytes": audio.stat().st_size,
                },
                "audio": {
                    "container": "flac",
                    "sample_rate": RATE,
                    "channels": 2,
                    "duration": DURATION_S,
                    "timeline": "gapless-v1",
                },
                "metadata": {"title": "Clicks"},
                "analysis": {
                    "waveform_detail": {
                        "rate": POINTS_PER_SECOND,
                        "points": points,
                        "bands": ["all", "low", "mid", "high"],
                        "encoding": "u8",
                        "path": wave_name,
                        "sha256": hashlib.sha256(data).hexdigest(),
                        "audio_sha256": flac_audio_sha256(audio),
                        "source": {
                            "method": "analyzer",
                            "app": "openanalysis vectors",
                        },
                    }
                },
            }
        ],
    }
    text = json.dumps(doc, indent=2, ensure_ascii=False) + "\n"
    (HERE / f"{AUDIO}.oa.json").write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
