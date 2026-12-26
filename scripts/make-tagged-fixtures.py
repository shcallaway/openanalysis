#!/usr/bin/env python3
"""Writes tagged copies of the timing vectors for the analyzer's tag smoke test (standard
library only): `tagged.mp3` (ID3v2.4), `tagged.flac` (Vorbis comments), `tagged.m4a` (MP4
atoms) and `tagged-v1.mp3` (ID3v1 only), all with the same expected values.

Usage: make-tagged-fixtures.py <vectors dir> <out dir>. Only the tag blocks are new; the
audio payload bytes are copied unchanged."""

import struct
import sys
from pathlib import Path

ARGS = 2
FLAC_LAST_BLOCK = 0x80
FLAC_TYPE_MASK = 0x7F
FLAC_VORBIS_COMMENT = 4
ID3V1_SIZE = 128
ID3V1_FIELD = 30
ID3V1_ELECTRONIC = 52
NOT_FLAC = "not a FLAC stream"
MOOV_ORDER = "moov must be the last box"
USAGE = "usage: make-tagged-fixtures.py <vectors dir> <out dir>"
MBID = "5b11f4ce-a62d-471e-81fc-a69a8278c7da"


def syncsafe(n: int) -> bytes:
    return bytes([(n >> 21) & 127, (n >> 14) & 127, (n >> 7) & 127, n & 127])


def text_frame(frame_id: bytes, *values: str) -> bytes:
    body = b"\x03" + b"\0".join(v.encode() for v in values)
    return frame_id + syncsafe(len(body)) + b"\0\0" + body


def id3_frame(frame_id: bytes, body: bytes) -> bytes:
    return frame_id + syncsafe(len(body)) + b"\0\0" + body


def strip_id3(d: bytes) -> bytes:
    if d[:3] == b"ID3":
        s = d[6:10]
        d = d[10 + ((s[0] << 21) | (s[1] << 14) | (s[2] << 7) | s[3]) :]
    if d[-ID3V1_SIZE:-125] == b"TAG":
        d = d[:-ID3V1_SIZE]
    return d


def mp3(d: bytes) -> bytes:
    frames = b"".join(
        [
            text_frame(b"TIT2", "Tagged Title"),
            text_frame(b"TPE1", "Artist One", "Artist, Two"),
            text_frame(b"TPE4", "Remixer One"),
            text_frame(b"TALB", "The Album"),
            text_frame(b"TPE2", "Various"),
            text_frame(b"TCON", "House", "Techno"),
            text_frame(b"TPUB", "Some Label"),
            text_frame(b"TDRC", "2024-06-07"),
            text_frame(b"TRCK", "03/12"),
            text_frame(b"TPOS", "1/2"),
            text_frame(b"TBPM", "128"),
            text_frame(b"TSRC", "GB-AJY-24-00001"),
            id3_frame(b"COMM", b"\x03eng\0A comment"),
            id3_frame(b"POPM", b"someone@example.org\0" + bytes([196]) + b"\0\0\0\0"),
            id3_frame(b"UFID", b"http://musicbrainz.org\0" + MBID.encode()),
        ]
    )
    return b"ID3\x04\x00\x00" + syncsafe(len(frames)) + frames + strip_id3(d)


def mp3_v1(d: bytes) -> bytes:
    def field(s: str) -> bytes:
        return s.encode().ljust(ID3V1_FIELD, b"\0")

    tag = (
        b"TAG"
        + field("V1 Title")
        + field("V1 Artist")
        + field("V1 Album")
        + b"2001"
        + b"V1 comment".ljust(ID3V1_FIELD - 2, b"\0")
        + b"\0"
        + bytes([7, ID3V1_ELECTRONIC])
    )
    return strip_id3(d) + tag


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
    fields = [
        "TITLE=Tagged Title",
        "ARTIST=Artist One",
        "ARTIST=Artist, Two",
        "REMIXER=Remixer One",
        "ALBUM=The Album",
        "ALBUMARTIST=Various",
        "GENRE=House",
        "GENRE=Techno",
        "LABEL=Some Label",
        "DATE=2024-06-07",
        "TRACKNUMBER=3/12",
        "DISCNUMBER=1",
        "DISCTOTAL=2",
        "BPM=128",
        "ISRC=GBAJY2400001",
        "COMMENT=A comment",
        "RATING=80",
        f"MUSICBRAINZ_TRACKID={MBID}",
    ]
    vendor = b"fixture"
    vorbis = struct.pack("<I", len(vendor)) + vendor + struct.pack("<I", len(fields))
    for f in fields:
        raw = f.encode()
        vorbis += struct.pack("<I", len(raw)) + raw
    blocks = [b for b in blocks if b[0] != FLAC_VORBIS_COMMENT] + [
        (FLAC_VORBIS_COMMENT, vorbis)
    ]
    out = b"fLaC"
    for i, (t, body) in enumerate(blocks):
        last = FLAC_LAST_BLOCK if i == len(blocks) - 1 else 0
        out += bytes([t | last]) + len(body).to_bytes(3, "big") + body
    return out + d[pos:]


def box(kind: bytes, body: bytes) -> bytes:
    return struct.pack(">I", 8 + len(body)) + kind + body


def data_atom(flags: int, payload: bytes) -> bytes:
    return box(b"data", struct.pack(">II", flags, 0) + payload)


def m4a(d: bytes) -> bytes:
    pos = 0
    boxes: list[tuple[bytes, int, int]] = []
    while pos < len(d):
        size = struct.unpack(">I", d[pos : pos + 4])[0]
        boxes.append((d[pos + 4 : pos + 8], pos, size))
        pos += size
    kinds = [b[0] for b in boxes]
    _, mpos, msize = boxes[kinds.index(b"moov")]
    if mpos + msize != len(d) or kinds.index(b"mdat") > kinds.index(b"moov"):
        raise ValueError(MOOV_ORDER)

    def text(name: bytes, *values: str) -> bytes:
        return box(name, b"".join(data_atom(1, v.encode()) for v in values))

    def freeform(name: str, value: str) -> bytes:
        body = box(b"mean", b"\0\0\0\0com.apple.iTunes") + box(
            b"name", b"\0\0\0\0" + name.encode()
        )
        return box(b"----", body + data_atom(1, value.encode()))

    items = b"".join(
        [
            text(b"\xa9nam", "Tagged Title"),
            text(b"\xa9ART", "Artist One", "Artist, Two"),
            text(b"\xa9alb", "The Album"),
            text(b"aART", "Various"),
            text(b"\xa9gen", "House", "Techno"),
            text(b"\xa9day", "2024-06-07"),
            text(b"\xa9cmt", "A comment"),
            box(b"trkn", data_atom(0, struct.pack(">HHHH", 0, 3, 12, 0))),
            box(b"disk", data_atom(0, struct.pack(">HHHH", 0, 1, 2, 0))),
            box(b"tmpo", data_atom(21, struct.pack(">H", 128))),
            freeform("LABEL", "Some Label"),
            freeform("REMIXER", "Remixer One"),
            freeform("ISRC", "GBAJY2400001"),
            freeform("MusicBrainz Track Id", MBID),
        ]
    )
    hdlr = box(b"hdlr", b"\0\0\0\0\0\0\0\0mdir" + b"appl" + b"\0" * 9)
    meta = box(b"meta", b"\0\0\0\0" + hdlr + box(b"ilst", items))
    udta = box(b"udta", meta)
    moov = struct.pack(">I", msize + len(udta)) + d[mpos + 4 : mpos + msize] + udta
    return d[:mpos] + moov


def main() -> None:
    args = sys.argv[1 : ARGS + 1]
    if len(args) != ARGS:
        raise SystemExit(USAGE)
    src, out = Path(args[0]), Path(args[1])
    out.mkdir(parents=True, exist_ok=True)
    _ = (out / "tagged.mp3").write_bytes(
        mp3((src / "click-lame-header.mp3").read_bytes())
    )
    _ = (out / "tagged-v1.mp3").write_bytes(
        mp3_v1((src / "click-lame-header.mp3").read_bytes())
    )
    _ = (out / "tagged.flac").write_bytes(flac((src / "click-44k.flac").read_bytes()))
    _ = (out / "tagged.m4a").write_bytes(
        m4a((src / "click-aac-editlist.m4a").read_bytes())
    )


main()
