#!/usr/bin/env python3
"""Regenerate the timing vectors. Needs ffmpeg, lame, flac and opusenc on PATH.

Every vector is 2.0 s of silence with four click bursts. A burst is a Hann-windowed
2 kHz sine, 129 samples long, centred on the click sample, so its energy centroid is
the click position even after a lossy codec smears it.

Run from the repo root:  python3 vectors/generate.py
The committed files are the output of this script (encoders: LAME 3.101, ffmpeg 8 native
AAC, opusenc 0.2). Re-running may change bytes but must not change the expected JSON.
"""

import json
import math
import shutil
import struct
import subprocess
import tempfile
import wave
from collections.abc import Iterator
from pathlib import Path
from typing import NamedTuple

HERE = Path(__file__).resolve().parent
CLICK_SECONDS = [0.05, 0.5, 1.0, 1.5]
DURATION_S = 2.0
BURST = 129
BOX_HEADER = 8
STEREO = 2
MOOV_FIRST = "expected moov after mdat"


class Source(NamedTuple):
    """A generated source file: sample rate, click sample positions, length in samples."""

    rate: int
    clicks: list[int]
    n: int


def write_source(path: Path, rate: int) -> Source:
    n = round(DURATION_S * rate)
    pcm = [0.0] * n
    clicks = [round(t * rate) for t in CLICK_SECONDS]
    for c in clicks:
        for k in range(-(BURST // 2), BURST // 2 + 1):
            w = 0.5 * (1 + math.cos(math.pi * k / (BURST // 2 + 1)))
            pcm[c + k] += 0.8 * w * math.sin(2 * math.pi * 2000 * k / rate)
    with wave.open(str(path), "wb") as f:
        f.setnchannels(STEREO)
        f.setsampwidth(2)
        f.setframerate(rate)
        f.writeframes(
            b"".join(struct.pack("<hh", s := round(v * 32767), s) for v in pcm)
        )
    return Source(rate, clicks, n)


def run(*cmd: str | Path) -> None:
    exe = shutil.which(str(cmd[0]))
    if exe is None:
        raise FileNotFoundError(cmd[0])
    _ = subprocess.run(
        [exe, *map(str, cmd[1:])],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


# --- minimal MP4 box editing (for the iTunSMPB-only vector) -------------------------
def boxes(
    buf: bytes | bytearray, start: int = 0, end: int | None = None
) -> Iterator[tuple[str, int, int]]:
    end = len(buf) if end is None else end
    i = start
    while i + BOX_HEADER <= end:
        size, typ = struct.unpack(">I4s", buf[i : i + BOX_HEADER])
        yield typ.decode("latin1"), i, size
        i += size


def find(
    buf: bytes | bytearray,
    path: list[str],
    start: int = 0,
    end: int | None = None,
) -> tuple[int, int]:
    """Return (offset, size) of the box at `path` (list of types)."""
    for typ, off, size in boxes(buf, start, end):
        if typ == path[0]:
            if len(path) == 1:
                return off, size
            inner = off + BOX_HEADER + (4 if typ == "meta" else 0)
            return find(buf, path[1:], inner, off + size)
    raise KeyError(path)


def to_itunsmpb_only(
    src: Path, dst: Path, priming: int, padding: int, total: int
) -> None:
    buf = bytearray(src.read_bytes())
    # moov must follow mdat so chunk offsets stay valid.
    moov_off, _ = find(buf, ["moov"])
    mdat_off, _ = find(buf, ["mdat"])
    if mdat_off >= moov_off:
        raise ValueError(MOOV_FIRST)
    # drop the edit list
    trak_off, trak_size = find(buf, ["moov", "trak"])
    edts_off, edts_size = find(buf, ["edts"], trak_off + 8, trak_off + trak_size)
    del buf[edts_off : edts_off + edts_size]
    for off in (trak_off, moov_off):
        struct.pack_into(
            ">I", buf, off, struct.unpack_from(">I", buf, off)[0] - edts_size
        )
    # add the iTunSMPB atom to ilst
    ilst_off, ilst_size = find(buf, ["moov", "udta", "meta", "ilst"])
    zeros = " 00000000" * 8
    text = f" 00000000 {priming:08X} {padding:08X} {total:016X}{zeros}"

    def box(t: bytes, payload: bytes) -> bytes:
        return struct.pack(">I4s", BOX_HEADER + len(payload), t) + payload

    mean = box(b"mean", b"\0\0\0\0" + b"com.apple.iTunes")
    name = box(b"name", b"\0\0\0\0" + b"iTunSMPB")
    data = box(b"data", struct.pack(">II", 1, 0) + text.encode())
    atom = box(b"----", mean + name + data)
    buf[ilst_off + ilst_size : ilst_off + ilst_size] = atom
    for box_path in (
        ["moov"],
        ["moov", "udta"],
        ["moov", "udta", "meta"],
        ["moov", "udta", "meta", "ilst"],
    ):
        off, size = find(buf, box_path)
        struct.pack_into(">I", buf, off, size + len(atom))
    _ = dst.write_bytes(buf)


def expected(
    name: str,
    fmt: str,
    src: Source,
    spec_clicks: list[int],
    spec_len: int | None,
    note: str,
    tol: int,
    **extra: int,
) -> dict[str, object]:
    d: dict[str, object] = {
        "file": name,
        "format": fmt,
        "sample_rate": src.rate,
        "channels": STEREO,
        "source_click_samples": src.clicks,
        "spec_click_samples": spec_clicks,
        "spec_length_samples": spec_len,
        "tolerance_samples": tol,
        "note": note,
    }
    d.update(extra)
    return d


def main() -> None:
    tmp = Path(tempfile.mkdtemp())
    try:
        src44 = tmp / "src44.wav"
        src48 = tmp / "src48.wav"
        s44 = write_source(src44, 44100)
        s48 = write_source(src48, 48000)
        c44, n44 = s44.clicks, s44.n
        out: list[dict[str, object]] = []

        def put(name: str) -> Path:
            return HERE / name

        _ = shutil.copy(src44, put("click-44k.wav"))
        out.append(expected("click-44k.wav", "wav", s44, c44, n44, "No trimming.", 2))
        run("flac", "-s", "-f", "-o", put("click-44k.flac"), src44)
        out.append(expected("click-44k.flac", "flac", s44, c44, n44, "No trimming.", 2))

        # LAME writes a Xing/Info + LAME tag: encoder delay 576, padding recorded.
        run("lame", "--quiet", "-b", "192", src44, put("click-lame-header.mp3"))
        out.append(
            expected(
                "click-lame-header.mp3",
                "mp3",
                s44,
                c44,
                n44,
                "LAME tag present: delay 576 + 529 decoder delay removed (1105); end padding removed.",
                48,
                encoder_delay=576,
            )
        )
        # Same encoder, tag switched off: nothing in the file signals the 576 encoder delay.
        run("lame", "--quiet", "-t", "-b", "192", src44, put("click-no-header.mp3"))
        out.append(
            expected(
                "click-no-header.mp3",
                "mp3",
                s44,
                [c + 576 for c in c44],
                None,
                (
                    "No Xing/LAME frame: spec removes only the 529 decoder delay, so the 576-sample "
                    + "encoder delay stays and each click lands 576 samples after its source position."
                ),
                48,
                encoder_delay_unsignalled=576,
            )
        )

        # AAC-LC in M4A; ffmpeg writes an edit list (media_time = 1024 priming).
        aac = put("click-aac-editlist.m4a")
        run(
            "ffmpeg",
            "-y",
            "-loglevel",
            "error",
            "-i",
            src44,
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            aac,
        )
        out.append(
            expected(
                "click-aac-editlist.m4a",
                "mp4",
                s44,
                c44,
                n44,
                "AAC-LC, edit list removes the 1024-sample priming.",
                48,
                priming=1024,
            )
        )
        # Same stream, edit list removed, priming only in iTunSMPB.
        padding = ((n44 + 1024 + 1023) // 1024) * 1024 - n44 - 1024
        to_itunsmpb_only(aac, put("click-aac-itunsmpb.m4a"), 1024, padding, n44)
        out.append(
            expected(
                "click-aac-itunsmpb.m4a",
                "mp4",
                s44,
                c44,
                n44,
                "AAC-LC, no edit list; iTunSMPB atom carries priming 1024, padding and length.",
                48,
                priming=1024,
                itunsmpb_padding=padding,
            )
        )

        run("opusenc", "--quiet", "--bitrate", "128", src48, put("click-48k.opus"))
        out.append(
            expected(
                "click-48k.opus",
                "ogg",
                s48,
                s48.clicks,
                s48.n,
                "Opus, 48 kHz; pre-skip from the header is removed.",
                48,
            )
        )

        # Made on macOS 26.2, not regenerated here: afconvert -f m4af -d aac -b 128000 click-44k.wav
        # (Apple encoder: priming 2112, remainder 824, iTunSMPB atom, no edit list).
        out.append(
            expected(
                "click-aac-apple.m4a",
                "mp4",
                s44,
                c44,
                n44,
                (
                    "AAC-LC from Apple's encoder (afconvert, macOS 26.2): no edit list, iTunSMPB priming 2112, "
                    + "padding 824. Committed as made; generate.py does not recreate it."
                ),
                48,
                priming=2112,
                itunsmpb_padding=824,
            )
        )

        doc = {
            "timeline": "gapless-v1",
            "clicks_seconds": CLICK_SECONDS,
            "vectors": out,
        }
        _ = put("expected.json").write_text(json.dumps(doc, indent=2) + "\n")
    finally:
        shutil.rmtree(tmp)


if __name__ == "__main__":
    main()
