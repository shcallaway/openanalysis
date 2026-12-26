#!/usr/bin/env bash
# Rekordbox USB smoke run: the hand-written Rekordbox XML in examples/rekordbox/ goes XML ->
# OpenAnalysis -> stick -> OpenAnalysis -> stick. The stick must be byte-identical when
# written twice, must read back with the same tracks, grids and cues (to the millisecond a
# stick stores), must write again byte-identical from what was read back, and the writer
# must refuse a folder that already has files in it.
# Usage: scripts/smoke-rekordbox-usb.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/library.xml"
"$bin" convert "$tmp/library.xml" --from rekordbox-xml -o "$tmp/a.oa.json" 2> /dev/null || fail "read xml"

# The stick writer decodes no audio, so the length must come from the document: the Rekordbox
# XML adapter records none, so give every track one (a caller with an analyser does the same).
python3 - "$tmp/a.oa.json" <<'PY' || fail "set durations"
import json, sys
d = json.load(open(sys.argv[1]))
for t in d["tracks"]:
    t["audio"]["duration"] = 600.0
json.dump(d, open(sys.argv[1], "w"))
PY
"$bin" convert "$tmp/a.oa.json" --to rekordbox-usb -o "$tmp/stick1" 2> "$tmp/write.log" || fail "write stick"
cat "$tmp/write.log"
grep -q "^wrote 6 of 6 tracks" "$tmp/write.log" || fail "expected 6 of 6 tracks written"
for f in PIONEER/rekordbox/export.pdb PIONEER/rekordbox/exportExt.pdb PIONEER/openanalysis-manifest.json; do
  [ -s "$tmp/stick1/$f" ] || fail "missing $f"
done
dat=$(find "$tmp/stick1/PIONEER/USBANLZ" -name 'ANLZ0000.DAT' | wc -l)
ext=$(find "$tmp/stick1/PIONEER/USBANLZ" -name 'ANLZ0000.EXT' | wc -l)
[ "$dat" -eq 6 ] && [ "$ext" -eq 6 ] || fail "expected 6 DAT and 6 EXT files, got $dat and $ext"
grep -q "no waveform stored or supplied" "$tmp/write.log" || fail "loss report does not say the stick has no waveforms"
if grep -rlE "PWAV|PWV[2-5]" "$tmp/stick1/PIONEER/USBANLZ" > /dev/null; then fail "a waveform section was written with no waveform data"; fi

"$bin" convert "$tmp/a.oa.json" --to rekordbox-usb -o "$tmp/stick2" 2> /dev/null || fail "second write"
diff -r "$tmp/stick1" "$tmp/stick2" > /dev/null || fail "two writes of the same document differ"

"$bin" convert "$tmp/a.oa.json" --to rekordbox-usb -o "$tmp/stick1" 2> "$tmp/refuse.log" && fail "wrote into a non-empty folder"
grep -q "not empty" "$tmp/refuse.log" || fail "no 'not empty' message for a non-empty folder"

"$bin" convert "$tmp/stick1" --from rekordbox-usb -o "$tmp/b.oa.json" 2> "$tmp/read.log" || fail "read stick"
grep -q "^read: 6 of 6 tracks, 0 skipped" "$tmp/read.log" || fail "expected 6 of 6 tracks read"
"$bin" validate "$tmp/b.oa.json" || fail "b.oa.json does not validate"

python3 - "$tmp/a.oa.json" "$tmp/b.oa.json" <<'PY' || status=1
import json, sys
a, b = (json.load(open(p)) for p in sys.argv[1:3])
bad = []
def title(t): return t["metadata"]["title"]
if [title(t) for t in a["tracks"]] != [title(t) for t in b["tracks"]]:
    bad.append("track order or titles differ")
def markers(t):
    g = (t.get("analysis") or {}).get("grid")
    return g["markers"] if g else []
for ta, tb in zip(a["tracks"], b["tracks"]):
    ma, mb = markers(ta), markers(tb)
    if len(ma) != len(mb):
        bad.append(f"{title(ta)}: {len(ma)} grid markers became {len(mb)}")
    for x, y in zip(ma, mb):
        if abs(x["time"] - y["time"]) > 0.0006:
            bad.append(f"{title(ta)}: marker moved {x['time']} -> {y['time']}")
        if x.get("bpm") is not None and abs(x["bpm"] - (y.get("bpm") or 0)) > 0.006:
            bad.append(f"{title(ta)}: tempo {x['bpm']} -> {y.get('bpm')}")
    # A stick has no fade or load cues; every other cue must come back at its time.
    ca = [c for c in ta.get("cues", []) if not c.get("role")]
    cb = tb.get("cues", [])
    if len(ca) != len(cb):
        bad.append(f"{title(ta)}: {len(ca)} cues became {len(cb)}")
    for x, y in zip(sorted(ca, key=lambda c: (c["time"], c.get("slot", -1))), cb):
        if abs(x["time"] - y["time"]) > 0.0006 or x.get("slot") != y.get("slot") or x["kind"] != y["kind"]:
            bad.append(f"{title(ta)}: cue {x} became {y}")
def names(cs, out=()):
    for c in cs or []:
        out = (*out, (c["type"], c["name"]))
        out = names(c.get("children"), out)
    return out
if names(a.get("collections")) != names(b.get("collections")):
    bad.append(f"collections differ: {names(a.get('collections'))} vs {names(b.get('collections'))}")
for m in bad: print("FAIL:", m, file=sys.stderr)
sys.exit(1 if bad else 0)
PY

# A stick stores only whole seconds, so the read-back document carries no length: the caller
# supplies it again, as it did the first time.
python3 - "$tmp/b.oa.json" <<'PY' || fail "set durations on the read-back document"
import json, sys
d = json.load(open(sys.argv[1]))
for t in d["tracks"]:
    t.setdefault("audio", {})["duration"] = 600.0
json.dump(d, open(sys.argv[1], "w"))
PY
"$bin" convert "$tmp/b.oa.json" --to rekordbox-usb -o "$tmp/stick3" 2> "$tmp/again.log" || fail "write from the read-back document"
diff -r "$tmp/stick1" "$tmp/stick3" > /dev/null || fail "writing what was read back changed the stick"
grep -q "^loss: none" "$tmp/again.log" || sed -n '/^loss/,$p' "$tmp/again.log" | grep -v "path_hints\|audio.duration" | grep -q "tracks" && fail "round trip of a read-back document reported loss"

# Optional (CI sets VERIFY_READERS=1): read the first stick back with the independent readers
# (Kaitai from crate-digger's spec, rekordcrate, pyrekordbox) and compare it with the document it
# was written from, field by field. Setup and what is checked: scripts/verify_rekordbox_usb.py.
if [ -n "${VERIFY_READERS:-}" ]; then
  scripts/verify-rekordbox-usb.sh --stick "$tmp/stick1" --doc "$tmp/a.oa.json" || fail "independent readers disagree with the document"
fi

[ "$status" -eq 0 ] && echo "rekordbox-usb smoke OK"
exit "$status"
