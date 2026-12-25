#!/usr/bin/env python3
"""Regenerate the timing vectors. Needs ffmpeg, lame, flac and opusenc on PATH.

Every vector is 2.0 s of silence with four click bursts. A burst is a Hann-windowed
2 kHz sine, 129 samples long, centred on the click sample, so its energy centroid is
the click position even after a lossy codec smears it.

Run from the repo root:  python3 vectors/generate.py [file names to rewrite]
With no names every file is rewritten; with names only those (expected.json always is).
The committed files are the output of this script (encoders: LAME 3.101, ffmpeg 8 native
AAC, opusenc 0.2). Re-running may change bytes but must not change the expected JSON.
"""

import json
import math
import shutil
import struct
import subprocess
import sys
import tempfile
import wave
from collections.abc import Callable, Iterator
from pathlib import Path
from typing import NamedTuple

HERE = Path(__file__).resolve().parent
CLICK_SECONDS = [0.05, 0.5, 1.0, 1.5]
DURATION_S = 2.0
BURST = 129
BOX_HEADER = 8
STEREO = 2
MOOV_FIRST = "expected moov after mdat"
LAME_EXT = 36
SYNC_BYTE = 0xFF
SYNC_MASK = 0xE0
NO_XING = "no Xing/Info frame"
NO_LAME_AFTER_XING = "expected a LAME extension after the Xing fields"
NO_LAME = "no LAME extension"
LAME_CRC_AT = 34
LAME_LOWPASS_AT = 10
# Tempo-change vector: 6 beats at 120 BPM from 0.25 s, then 150 BPM from 3.25 s (meter 3).
TEMPO_SECONDS = 6.0
TEMPO_BEATS = [0.25 + 0.5 * k for k in range(6)] + [3.25 + 0.4 * k for k in range(7)]


class Source(NamedTuple):
    """A generated source file: sample rate, click sample positions, length in samples."""

    rate: int
    clicks: list[int]
    n: int


def click_pcm(rate: int) -> list[int]:
    """The 16-bit samples of the click source (identical on both channels)."""
    n = round(DURATION_S * rate)
    pcm = [0.0] * n
    for c in (round(t * rate) for t in CLICK_SECONDS):
        for k in range(-(BURST // 2), BURST // 2 + 1):
            w = 0.5 * (1 + math.cos(math.pi * k / (BURST // 2 + 1)))
            pcm[c + k] += 0.8 * w * math.sin(2 * math.pi * 2000 * k / rate)
    return [round(v * 32767) for v in pcm]


def write_source(path: Path, rate: int) -> Source:
    pcm = click_pcm(rate)
    with wave.open(str(path), "wb") as f:
        f.setnchannels(STEREO)
        f.setsampwidth(2)
        f.setframerate(rate)
        f.writeframes(b"".join(struct.pack("<hh", s, s) for s in pcm))
    return Source(rate, [round(t * rate) for t in CLICK_SECONDS], len(pcm))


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


def drop_edit_list(buf: bytearray) -> None:
    """Remove the first track's `edts` box in place (moov must follow mdat)."""
    moov_off, _ = find(buf, ["moov"])
    mdat_off, _ = find(buf, ["mdat"])
    if mdat_off >= moov_off:
        raise ValueError(MOOV_FIRST)
    trak_off, trak_size = find(buf, ["moov", "trak"])
    edts_off, edts_size = find(buf, ["edts"], trak_off + 8, trak_off + trak_size)
    del buf[edts_off : edts_off + edts_size]
    for off in (trak_off, moov_off):
        struct.pack_into(
            ">I", buf, off, struct.unpack_from(">I", buf, off)[0] - edts_size
        )


def add_itunsmpb(buf: bytearray, priming: int, padding: int, total: int) -> None:
    """Append an `iTunSMPB` freeform atom to moov/udta/meta/ilst in place."""
    moov_off, _ = find(buf, ["moov"])
    mdat_off, _ = find(buf, ["mdat"])
    if mdat_off >= moov_off:
        raise ValueError(MOOV_FIRST)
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


def to_itunsmpb_only(
    src: Path, dst: Path, priming: int, padding: int, total: int
) -> None:
    buf = bytearray(src.read_bytes())
    drop_edit_list(buf)
    add_itunsmpb(buf, priming, padding, total)
    _ = dst.write_bytes(buf)


def strip_lame_fields(src: Path, dst: Path) -> None:
    """Keep the Xing/Info frame but blank the LAME extension that follows its fields.

    The result is a VBR MP3 whose first frame is a plain Xing header (frames, bytes, TOC,
    quality) with no encoder string, delay or padding: what pre-LAME encoders wrote.
    """
    buf = bytearray(src.read_bytes())
    i = 0
    if buf[:3] == b"ID3":
        size = (buf[6] << 21) | (buf[7] << 14) | (buf[8] << 7) | buf[9]
        i = 10 + size
    while not (buf[i] == SYNC_BYTE and buf[i + 1] & SYNC_MASK == SYNC_MASK):
        i += 1
    for tag in (b"Xing", b"Info"):
        at = buf.find(tag, i, i + 64)
        if at >= 0:
            break
    else:
        raise ValueError(NO_XING)
    flags = struct.unpack_from(">I", buf, at + 4)[0]
    pos = at + 8
    for bit, n in ((1, 4), (2, 4), (4, 100), (8, 4)):
        if flags & bit:
            pos += n
    if buf[pos : pos + 4] not in (b"LAME", b"Lavf", b"Lavc"):
        raise ValueError(NO_LAME_AFTER_XING)
    buf[pos : pos + LAME_EXT] = bytes(LAME_EXT)
    _ = dst.write_bytes(buf)


def with_mp3_itunsmpb(
    src: Path, dst: Path, priming: int, padding: int, total: int
) -> None:
    """Prefix an ID3v2.3 tag whose COMM frame carries iTunSMPB, as iTunes writes it."""
    zeros = " 00000000" * 8
    text = f" 00000000 {priming:08X} {padding:08X} {total:016X}{zeros}"
    body = b"\0" + b"eng" + b"iTunSMPB\0" + text.encode()
    frame = b"COMM" + struct.pack(">IH", len(body), 0) + body
    size = len(frame)
    syncsafe = bytes(
        [(size >> 21) & 0x7F, (size >> 14) & 0x7F, (size >> 7) & 0x7F, size & 0x7F]
    )
    _ = dst.write_bytes(b"ID3\x03\x00\x00" + syncsafe + frame + src.read_bytes())


def lame_crc(buf: bytes | bytearray, frame: int, ext: int) -> int:
    """LAME tag CRC: CRC-16/ARC over the first frame up to the CRC field (ext + 34)."""
    crc = 0
    for b in buf[frame : ext + LAME_CRC_AT]:
        crc ^= b
        for _ in range(8):
            crc = (crc >> 1) ^ 0xA001 if crc & 1 else crc >> 1
    return crc


def lame_ext_at(buf: bytes | bytearray) -> tuple[int, int]:
    """(first frame offset, LAME extension offset) of a LAME-encoded file with no ID3v2."""
    frame = 0
    while not (buf[frame] == SYNC_BYTE and buf[frame + 1] & SYNC_MASK == SYNC_MASK):
        frame += 1
    ext = buf.find(b"LAME", frame, frame + 400)
    if ext < 0:
        raise ValueError(NO_LAME)
    return frame, ext


def lame_mixed_case(src: Path, dst: Path) -> None:
    """Rewrite the encoder string from `LAME` to `Lame` and re-seal the tag CRC.

    This is what the real files look like (`Lame3.100`, valid CRC, delay 576).
    """
    buf = bytearray(src.read_bytes())
    frame, ext = lame_ext_at(buf)
    buf[ext : ext + 4] = b"Lame"
    struct.pack_into(">H", buf, ext + LAME_CRC_AT, lame_crc(buf, frame, ext))
    _ = dst.write_bytes(buf)


def lame_bad_crc(src: Path, dst: Path) -> None:
    """Keep `LAME` and the delay fields but break the tag CRC (as a tag editor might)."""
    buf = bytearray(src.read_bytes())
    _, ext = lame_ext_at(buf)
    buf[ext + LAME_LOWPASS_AT] ^= 0x01
    _ = dst.write_bytes(buf)


def decoded_frames(path: Path) -> int:
    """Frames ffmpeg decodes from `path` with no trimming signalled (MP3 without tags)."""
    with tempfile.TemporaryDirectory() as t:
        out = Path(t) / "d.wav"
        run("ffmpeg", "-y", "-loglevel", "error", "-i", path, "-f", "wav", out)
        with wave.open(str(out), "rb") as w:
            return w.getnframes()


def write_beat_source(
    path: Path, rate: int, beats_s: list[float], seconds: float
) -> Source:
    """Like write_source, with one click per beat time."""
    n = round(seconds * rate)
    pcm = [0.0] * n
    clicks = [round(t * rate) for t in beats_s]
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


def added_vectors(
    tmp: Path, src44: Path, s44: Source, put: Callable[[str], Path]
) -> list[dict[str, object]]:
    """Vectors added in the P4 review: AIFF, MP3 signalling variants, AAC with both signals,
    and the tempo-change grid."""
    c44, n44 = s44.clicks, s44.n
    out: list[dict[str, object]] = []
    # AIFF (big-endian PCM): no trimming, like WAV.
    run(
        "ffmpeg",
        "-y",
        "-loglevel",
        "error",
        "-i",
        src44,
        "-c:a",
        "pcm_s16be",
        put("click-44k.aiff"),
    )
    out.append(expected("click-44k.aiff", "aiff", s44, c44, n44, "No trimming.", 2))

    # VBR MP3 whose Xing frame has no LAME extension: nothing signals the 576 delay.
    vbr = tmp / "vbr.mp3"
    run("lame", "--quiet", "-V", "2", src44, vbr)
    strip_lame_fields(vbr, put("click-xing-no-lame.mp3"))
    out.append(
        expected(
            "click-xing-no-lame.mp3",
            "mp3",
            s44,
            [c + 576 for c in c44],
            None,
            (
                "Xing frame (frames, bytes, TOC) with the LAME extension blanked: no delay is "
                + "signalled, so like the headerless file only the 529 decoder delay is removed; "
                + "the Xing frame itself is not audio and produces no samples."
            ),
            48,
            encoder_delay_unsignalled=576,
        )
    )

    # LAME extension with a mixed-case encoder string (`Lame3.101`) and a valid tag CRC, as
    # re-tagged files in the wild carry it (`Lame3.100`).
    lame_mixed_case(HERE / "click-lame-header.mp3", put("click-lame-mixedcase.mp3"))
    out.append(
        expected(
            "click-lame-mixedcase.mp3",
            "mp3",
            s44,
            c44,
            None,
            (
                "LAME extension whose encoder string reads `Lame`, tag CRC valid: the delay "
                + "field counts, so 576 + 529 are removed as with the LAME header vector."
            ),
            48,
            encoder_delay=576,
        )
    )
    # LAME extension intact except one byte, so the tag CRC fails. The encoder string still
    # reads LAME, so the extension is trusted anyway (CoreAudio and ffmpeg do; symphonia not).
    lame_bad_crc(HERE / "click-lame-header.mp3", put("click-lame-badcrc.mp3"))
    out.append(
        expected(
            "click-lame-badcrc.mp3",
            "mp3",
            s44,
            c44,
            None,
            (
                "LAME extension with a failing tag CRC but the `LAME` encoder string: trusted, "
                + "so 576 + 529 are removed."
            ),
            48,
            encoder_delay=576,
        )
    )

    # ffmpeg's own MP3 muxer: Info frame + LAME-layout extension with encoder string `Lavc`.
    run(
        "ffmpeg",
        "-y",
        "-loglevel",
        "error",
        "-i",
        src44,
        "-c:a",
        "libmp3lame",
        "-b:a",
        "192k",
        "-map_metadata",
        "-1",
        "-id3v2_version",
        "0",
        "-write_id3v1",
        "0",
        put("click-lavc.mp3"),
    )
    out.append(
        expected(
            "click-lavc.mp3",
            "mp3",
            s44,
            c44,
            None,
            "ffmpeg-written Info frame, encoder string `Lavc`: trusted; signalled delay + 529 removed.",
            48,
            encoder_delay=576,
        )
    )

    # No Xing frame, but an iTunes-style iTunSMPB comment in ID3v2 (priming = the 576 delay).
    raw = HERE / "click-no-header.mp3"
    frames = decoded_frames(raw)
    with_mp3_itunsmpb(
        raw, put("click-itunsmpb.mp3"), 576, frames - 576 - 529 - n44, n44
    )
    out.append(
        expected(
            "click-itunsmpb.mp3",
            "mp3",
            s44,
            c44,
            n44,
            (
                "Headerless stream with an ID3v2 COMM iTunSMPB (priming 576, valid length): "
                + "priming + 529 removed, length from iTunSMPB."
            ),
            48,
            encoder_delay=576,
        )
    )

    # Edit list and iTunSMPB both present and disagreeing: the committed edit-list file
    # (media_time 1024) plus an iTunSMPB atom that claims Apple's 2112 priming.
    both = bytearray((HERE / "click-aac-editlist.m4a").read_bytes())
    wrong = 2112
    add_itunsmpb(both, wrong, ((n44 + wrong + 1023) // 1024) * 1024 - n44 - wrong, n44)
    _ = put("click-aac-editlist-itunsmpb.m4a").write_bytes(both)
    out.append(
        expected(
            "click-aac-editlist-itunsmpb.m4a",
            "mp4",
            s44,
            c44,
            n44,
            (
                "Edit list (media_time 1024, the true priming) and an iTunSMPB atom claiming 2112 "
                + "disagree; gapless-v1 takes the edit list."
            ),
            48,
            priming=1024,
            itunsmpb_priming_claimed=wrong,
        )
    )

    # Tempo change: clicks on every beat of a two-marker grid (see the sidecar next to it).
    srct = tmp / "tempo.wav"
    st = write_beat_source(srct, 44100, TEMPO_BEATS, TEMPO_SECONDS)
    run("flac", "-s", "-f", "-o", put("click-tempo-change.flac"), srct)
    out.append(
        expected(
            "click-tempo-change.flac",
            "flac",
            st,
            st.clicks,
            st.n,
            (
                "A click on every beat of the grid in click-tempo-change.flac.oa.json: 120 BPM "
                + "from 0.25 s for 6 beats, then 150 BPM from 3.25 s in 3/4. "
                + "oa-vectors check expands the grid and compares it with the clicks."
            ),
            2,
        )
    )
    out[-1]["grid_document"] = "click-tempo-change.flac.oa.json"
    return out


def main(only: set[str]) -> None:
    tmp = Path(tempfile.mkdtemp())
    try:
        src44 = tmp / "src44.wav"
        src48 = tmp / "src48.wav"
        s44 = write_source(src44, 44100)
        s48 = write_source(src48, 48000)
        c44, n44 = s44.clicks, s44.n
        out: list[dict[str, object]] = []

        def put(name: str) -> Path:
            # With names on the command line, only those files are rewritten; the rest are
            # encoded into the temp dir and thrown away (expected.json is always complete).
            return HERE / name if not only or name in only else tmp / name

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

        out += added_vectors(tmp, src44, s44, put)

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
        _ = (HERE / "expected.json").write_text(json.dumps(doc, indent=2) + "\n")
    finally:
        shutil.rmtree(tmp)


if __name__ == "__main__":
    main(set(sys.argv[1:]))
