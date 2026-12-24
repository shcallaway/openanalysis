#!/usr/bin/env bash
# Serato writer on damaged tags. Real libraries hold files whose tags tag libraries refuse (a bad
# APE tag, a TDRC with a bad month and a stray NUL, a truncated POPM, a bad COMM language) and
# files whose ID3 version, sync-safe sizes or unsynchronisation differ. The writer must copy them
# with only Serato's frames changed: same ID3 version, every other frame and every trailer
# byte for byte. The fixtures are made here from the short click vectors; nothing is committed.
# Checks, per file:
#  1. the write succeeds and the copy has the source's audio_sha256;
#  2. the ID3 version byte is unchanged;
#  3. every frame that is not Serato's managed GEOB, and every byte after the tag (APE and
#     ID3v1 trailers), is identical to the source's;
#  4. the Serato frames are there, and an unmanaged Serato frame (Autotags) was kept;
#  5. the Serato data can be read back from the damaged copies.
# The fixtures: ID3v2.3 with damaged frames and invalid APE/ID3v1 trailers, ID3v2.4 with
# unsynchronisation and a non-sync-safe frame size, ID3v2.2, and a WAV with a damaged `id3 ` chunk.
# Usage: scripts/smoke-serato-damaged.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }
mkdir "$tmp/src"

python3 - "$tmp/src" <<'PY' || { echo "FAIL: could not make the fixtures" >&2; exit 1; }
import struct, sys
out = sys.argv[1]

def ss(n):  # sync-safe int
    return bytes([(n >> 21) & 127, (n >> 14) & 127, (n >> 7) & 127, n & 127])

def frame(fid, body, ver, plain_size=False, flags=b"\0\0"):
    size = struct.pack(">I", len(body)) if (ver == 3 or plain_size) else ss(len(body))
    return fid + size + flags + body

def unsync(b):
    o = bytearray()
    for i, c in enumerate(b):
        o.append(c)
        if c == 0xFF and (i + 1 == len(b) or b[i + 1] >= 0xE0 or b[i + 1] == 0):
            o.append(0)
    return bytes(o)

def geob(name, data):
    return b"\0application/octet-stream\0\0" + name + b"\0" + data

def audio_of(path):
    b = open(path, "rb").read()
    if b[:3] == b"ID3":
        n = ss_int(b[6:10]) + 10
        b = b[n:]
    return b

def ss_int(b):
    return (b[0] << 21) | (b[1] << 14) | (b[2] << 7) | b[3]

audio = audio_of("vectors/click-lame-header.mp3")
ape = b"APETAGEX" + struct.pack("<IIII", 2000, 9999, 7, 0xC0000000) + b"\0" * 8 + b"garbage" * 5
v1 = b"TAG" + b"Damaged".ljust(30, b"\0") + b"\0" * 95

# A: ID3v2.3, damaged frames, an old Serato frame to replace, Autotags to keep, padding,
#    then an invalid APE tag and an ID3v1 tag.
frames = [
    frame(b"TIT2", b"\0Damaged", 3),
    frame(b"TDRC", b"\x00" + b"2022-25-04\0", 3),
    frame(b"POPM", b"a@b.c\0", 3),
    frame(b"COMM", b"\0\xff\xfe\xfd\0desc\0text", 3),
    frame(b"GEOB", geob(b"Serato Autotags", b"\x01\x01" + b"-3.5\0" * 3), 3),
    frame(b"GEOB", geob(b"Serato Markers2", b"old junk"), 3),
]
body = b"".join(frames) + b"\0" * 300
open(f"{out}/damaged-v23.mp3", "wb").write(
    b"ID3\3\0\0" + ss(len(body)) + body + audio + ape + v1)

# B: ID3v2.4 with the tag-level unsynchronisation flag, a frame with a plain (non
#    sync-safe) size and a frame body that needs unsynchronising.
f24 = [
    frame(b"TIT2", b"\x03Unsynced", 4),
    frame(b"TXXX", unsync(b"\x03x\0\xff\xe0\xff\xff\x00tail"), 4),
    frame(b"APIC", b"\x00image/png\0\3\0" + bytes(range(150)), 4, plain_size=True),
]
body = b"".join(f24) + b"\0" * 64
open(f"{out}/unsync-v24.mp3", "wb").write(
    b"ID3\4\0\x80" + ss(len(body)) + body + audio + v1)

# D: ID3v2.2 (3-character frame ids, 6-byte frame headers): Serato's items go in as GEO frames.
def f22(fid, body):
    return fid + struct.pack(">I", len(body))[1:] + body
body = f22(b"TT2", b"\0Old tag") + f22(b"TYE", b"\0" + b"2001") + b"\0" * 40
open(f"{out}/v22.mp3", "wb").write(b"ID3\2\0\0" + ss(len(body)) + body + audio)

# C: a WAV whose id3 chunk (odd length) holds a damaged v2.3 tag, then a LIST chunk.
wav = open("vectors/click-44k.wav", "rb").read()
tag_frames = frame(b"TIT2", b"\0Wav", 3) + frame(b"TDRC", b"\0" + b"2020-00-00\0", 3)
tag = b"ID3\3\0\0" + ss(len(tag_frames) + 7) + tag_frames + b"\0" * 7
chunk = b"id3 " + struct.pack("<I", len(tag)) + tag + (b"\0" if len(tag) % 2 else b"")
lst = b"LIST" + struct.pack("<I", 4) + b"INFO"
wav2 = wav + chunk + lst
wav2 = wav2[:4] + struct.pack("<I", len(wav2) - 8) + wav2[8:]
open(f"{out}/damaged.wav", "wb").write(wav2)
PY

cat > "$tmp/lib.xml" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0">
  <PRODUCT Name="rekordbox" Version="7.0.9" Company="AlphaTheta"/>
  <COLLECTION Entries="4">
    <TRACK TrackID="1" Name="Damaged v2.3" Location="file://localhost$tmp/src/damaged-v23.mp3">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Drop" Type="0" Start="0.500" Num="0" Red="40" Green="226" Blue="20"/>
    </TRACK>
    <TRACK TrackID="2" Name="Unsynced v2.4" Location="file://localhost$tmp/src/unsync-v24.mp3">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Intro" Type="0" Start="0.250" Num="0" Red="255" Green="0" Blue="0"/>
    </TRACK>
    <TRACK TrackID="4" Name="ID3v2.2" Location="file://localhost$tmp/src/v22.mp3">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Old" Type="0" Start="0.300" Num="0" Red="255" Green="255" Blue="0"/>
    </TRACK>
    <TRACK TrackID="3" Name="Damaged wav" Location="file://localhost$tmp/src/damaged.wav">
      <TEMPO Inizio="0.050" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="Cue" Type="0" Start="0.400" Num="0" Red="0" Green="0" Blue="255"/>
    </TRACK>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="1">
      <NODE Name="All" Type="1" KeyType="0" Entries="4"><TRACK Key="1"/><TRACK Key="2"/><TRACK Key="3"/><TRACK Key="4"/></NODE>
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>
XML

before="$(cd "$tmp/src" && sha256sum ./*)"
"$bin" convert "$tmp/lib.xml" --from rekordbox-xml --to serato -o "$tmp/out" 2> "$tmp/w.log" || { cat "$tmp/w.log"; fail "the write failed on damaged tags"; }
cat "$tmp/w.log"
grep -q "wrote 4 of 4 tracks" "$tmp/w.log" || fail "expected 4 of 4 tracks written"
[ "$(cd "$tmp/src" && sha256sum ./*)" = "$before" ] || fail "a source file changed"

for f in damaged-v23.mp3 unsync-v24.mp3 v22.mp3 damaged.wav; do
  [ -f "$tmp/out/$f" ] || { fail "missing copy $f"; continue; }
  [ "$("$bin" hash "$tmp/out/$f" | cut -d' ' -f1)" = "$("$bin" hash "$tmp/src/$f" | cut -d' ' -f1)" ] || fail "audio_sha256 of $f differs"
done

python3 - "$tmp/src" "$tmp/out" <<'PY' || status=1
import struct, sys
src, out = sys.argv[1:3]
bad = 0
def fail(m):
    global bad
    print("FAIL:", m, file=sys.stderr)
    bad = 1

def ssi(b): return (b[0] << 21) | (b[1] << 14) | (b[2] << 7) | b[3]

def deunsync(b):
    o = bytearray(); i = 0
    while i < len(b):
        o.append(b[i])
        if b[i] == 0xFF and i + 1 < len(b) and b[i + 1] == 0: i += 1
        i += 1
    return bytes(o)

def split(tag):
    """(version, frames [(id, raw)], after) of an ID3 tag, tolerating plain sizes in 2.4."""
    ver, flags, size = tag[3], tag[5], ssi(tag[6:10])
    body = tag[10:10 + size]
    if ver == 3 and flags & 0x80: body = deunsync(body)
    frames, p = [], 0
    while p + 10 <= len(body) and body[p] != 0:
        raw = body[p + 4:p + 8]
        cands = [ssi(raw), struct.unpack(">I", raw)[0]] if ver == 4 else [struct.unpack(">I", raw)[0]]
        for n in cands:
            e = p + 10 + n
            if e <= len(body) and (e + 10 > len(body) or body[e] == 0 or body[e:e + 4].isalnum()):
                break
        else:
            fail("cannot split frames"); break
        frames.append((body[p:p + 4], body[p:e])); p = e
    return ver, flags, frames, tag[10 + size:]

def geob_name(raw):
    b = raw[10:]
    if b[:1] not in (b"\0", b"\3"): return None
    parts = b[1:].split(b"\0", 3)
    return parts[2] if len(parts) > 3 else None

for name in ("damaged-v23.mp3", "unsync-v24.mp3"):
    s = open(f"{src}/{name}", "rb").read(); o = open(f"{out}/{name}", "rb").read()
    sv, sf, sfr, srest = split(s); ov, of, ofr, orest = split(o)
    if sv != ov: fail(f"{name}: ID3 version changed from 2.{sv} to 2.{ov}")
    if sf != of: fail(f"{name}: ID3 header flags changed")
    keep = lambda fr: [r for i, r in fr if not (i == b"GEOB" and geob_name(r) in (b"Serato Markers2", b"Serato Markers_", b"Serato BeatGrid"))]
    if keep(sfr) != keep(ofr): fail(f"{name}: a frame other than Serato's changed")
    if srest != orest: fail(f"{name}: bytes after the tag (audio, APE, ID3v1) changed")
    names = [geob_name(r) for i, r in ofr if i == b"GEOB"]
    if b"Serato Markers2" not in names or b"Serato BeatGrid" not in names: fail(f"{name}: no Serato frames written ({names})")
    if name.startswith("damaged") and b"Serato Autotags" not in names: fail(f"{name}: Serato Autotags was not kept")
    if name.startswith("damaged") and names.count(b"Serato Markers2") != 1: fail(f"{name}: old Markers2 not replaced")

# ID3v2.2 keeps its version and its own frames; Serato's data is in GEO frames.
s = open(f"{src}/v22.mp3", "rb").read(); o = open(f"{out}/v22.mp3", "rb").read()
def split22(tag):
    size = ssi(tag[6:10]); body = tag[10:10 + size]; fr, p = [], 0
    while p + 6 <= len(body) and body[p] != 0:
        n = int.from_bytes(body[p + 3:p + 6], "big"); fr.append((body[p:p + 3], body[p:p + 6 + n])); p += 6 + n
    return tag[3], fr, tag[10 + size:]
sv, sfr, srest = split22(s); ov, ofr, orest = split22(o)
if ov != 2: fail("v22.mp3: ID3 version changed")
if [r for i, r in sfr] != [r for i, r in ofr if i != b"GEO"]: fail("v22.mp3: a frame other than Serato's changed")
if srest != orest: fail("v22.mp3: the audio changed")
if not any(i == b"GEO" for i, r in ofr): fail("v22.mp3: no Serato GEO frames written")

s = open(f"{src}/damaged.wav", "rb").read(); o = open(f"{out}/damaged.wav", "rb").read()
if struct.unpack("<I", o[4:8])[0] != len(o) - 8: fail("damaged.wav: RIFF size is wrong")
i = o.find(b"id3 "); n = struct.unpack("<I", o[i + 4:i + 8])[0]
tag = o[i + 8:i + 8 + n]
if tag[3] != 3: fail("damaged.wav: ID3 version changed")
_, _, sfr, _ = split(s[s.find(b"id3 ") + 8:])
_, _, ofr, _ = split(tag)
if [r for i_, r in sfr] != [r for i_, r in ofr if i_ != b"GEOB"]: fail("damaged.wav: a frame other than Serato's changed")
if not o.endswith(b"LIST\4\0\0\0INFO"): fail("damaged.wav: the chunk after the ID3 chunk changed")
sys.exit(bad)
PY

# The Serato data is readable from the damaged copies.
"$bin" convert "$tmp/out" --from serato -o "$tmp/a.oa.json" 2> "$tmp/r.log" || { cat "$tmp/r.log"; fail "read serato"; }
grep -q "read: 4 of 4 tracks, 0 skipped" "$tmp/r.log" || fail "expected 4 of 4 tracks read back from the damaged copies"
grep -q '"name": "Drop"' "$tmp/a.oa.json" || fail "the cue written to the damaged MP3 was not read back"

if [ "$status" -eq 0 ]; then echo "smoke-serato-damaged: all good"; else echo "smoke-serato-damaged: FAILED"; fi
exit "$status"
