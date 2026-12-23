#!/usr/bin/env python3
"""Rewrite the tags of an audio file without touching its audio payload (smoke helper).

Usage: retag.py <in> <out>. Adds an ID3v2 tag plus ID3v1 and APEv2 trailers (MP3), a Vorbis
comment block (FLAC), a LIST/INFO chunk (WAV), a NAME chunk (AIFF), or a udta box plus a
trailing free box (M4A, whose moov must come after mdat so no sample offset moves).
"""

import struct
import sys
from pathlib import Path

ID3V1_SIZE = 128
FLAC_LAST_BLOCK = 0x80
FLAC_TYPE_MASK = 0x7F
FLAC_VORBIS_COMMENT = 4
RIFF_HEADER = 12
ARGS = 2
NOT_FLAC = "not a FLAC stream"
MOOV_FIRST = "moov must follow mdat"
MOOV_NOT_LAST = "moov must be last"
USAGE = "usage: retag.py <in> <out>"


def mp3(d: bytes) -> bytes:
    body = b"TIT2" + struct.pack(">I", 12) + b"\0\0" + b"\x03retagged\0" + b"\0" * 64
    n = len(body)
    syncsafe = bytes([(n >> 21) & 127, (n >> 14) & 127, (n >> 7) & 127, n & 127])
    id3v2 = b"ID3\x04\x00\x00" + syncsafe + body
    ape_items = struct.pack("<II", 8, 0) + b"Title\x00" + b"retagged"
    ape_size = len(ape_items) + 32
    ape_footer = b"APETAGEX" + struct.pack("<IIII", 2000, ape_size, 1, 0) + b"\0" * 8
    id3v1 = b"TAG" + b"retagged".ljust(30, b"\0") + b"\0" * 95
    # Strip an existing ID3v2 tag and ID3v1 tag first, then wrap the audio again.
    if d[:3] == b"ID3":
        s = d[6:10]
        d = d[10 + ((s[0] << 21) | (s[1] << 14) | (s[2] << 7) | s[3]) :]
    if d[-ID3V1_SIZE:-125] == b"TAG":
        d = d[:-ID3V1_SIZE]
    return id3v2 + d + ape_items + ape_footer + id3v1


def flac(d: bytes) -> bytes:
    if d[:4] != b"fLaC":
        raise ValueError(NOT_FLAC)
    pos = 4
    blocks: list[tuple[int, bytes]] = []
    while True:
        h = d[pos]
        size = int.from_bytes(d[pos + 1 : pos + 4], "big")
        blocks.append((h & FLAC_TYPE_MASK, d[pos + 4 : pos + 4 + size]))
        pos += 4 + size
        if h & FLAC_LAST_BLOCK:
            break
    vendor = b"retag"
    comment = b"TITLE=retagged"
    vorbis = (
        struct.pack("<I", len(vendor))
        + vendor
        + struct.pack("<I", 1)
        + struct.pack("<I", len(comment))
        + comment
    )
    blocks = [b for b in blocks if b[0] != FLAC_VORBIS_COMMENT] + [
        (FLAC_VORBIS_COMMENT, vorbis)
    ]
    out = b"fLaC"
    for i, (t, body) in enumerate(blocks):
        last = FLAC_LAST_BLOCK if i == len(blocks) - 1 else 0
        out += bytes([t | last]) + len(body).to_bytes(3, "big") + body
    return out + d[pos:]


def riff_like(
    d: bytes, endian: str, name_chunk: tuple[bytes, bytes], name_at: bytes
) -> bytes:
    """Insert a chunk before the first chunk called name_at and fix the container size."""
    fmt = endian + "I"
    i = d.index(name_at, RIFF_HEADER)
    pad = b"\0" if len(name_chunk[1]) & 1 else b""
    chunk = name_chunk[0] + struct.pack(fmt, len(name_chunk[1])) + name_chunk[1] + pad
    out = d[:i] + chunk + d[i:]
    return out[:4] + struct.pack(fmt, len(out) - 8) + out[8:]


def wav(d: bytes) -> bytes:
    info = b"INFO" + b"INAM" + struct.pack("<I", 9) + b"retagged\0" + b"\0"
    return riff_like(d, "<", (b"LIST", info), b"data")


def aiff(d: bytes) -> bytes:
    return riff_like(d, ">", (b"NAME", b"retagged"), b"SSND")


def m4a(d: bytes) -> bytes:
    pos = 0
    boxes: list[tuple[bytes, int, int]] = []
    while pos < len(d):
        size = struct.unpack(">I", d[pos : pos + 4])[0]
        boxes.append((d[pos + 4 : pos + 8], pos, size))
        pos += size
    kinds = [b[0] for b in boxes]
    if kinds.index(b"mdat") > kinds.index(b"moov"):
        raise ValueError(MOOV_FIRST)
    _, mpos, msize = boxes[kinds.index(b"moov")]
    if mpos + msize != len(d):
        raise ValueError(MOOV_NOT_LAST)
    udta = (
        struct.pack(">I", 8 + 16)
        + b"udta"
        + struct.pack(">I", 16)
        + b"free"
        + b"retagged\0\0\0\0\0\0\0\0"[:8]
    )
    moov = struct.pack(">I", msize + len(udta)) + d[mpos + 4 : mpos + msize] + udta
    return d[:mpos] + moov + struct.pack(">I", 16) + b"free" + b"retagged\0\0\0\0"


def main() -> None:
    args = sys.argv[1 : ARGS + 1]
    if len(args) != ARGS:
        raise SystemExit(USAGE)
    d = Path(args[0]).read_bytes()
    if d[:4] == b"RIFF":
        out = wav(d)
    elif d[:4] == b"FORM":
        out = aiff(d)
    elif d[4:8] == b"ftyp":
        out = m4a(d)
    elif d[:4] == b"fLaC":
        out = flac(d)
    else:
        out = mp3(d)
    _ = Path(args[1]).write_bytes(out)


main()
