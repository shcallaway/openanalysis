#!/usr/bin/env bash
# Stored detail waveforms on a Rekordbox USB stick. A hand-written waveform file (spec
# section 10a) is attached to one track of the hand-written Rekordbox XML library. The stick
# must carry waveform sections for that track only (derived from the stored file, nothing
# computed), the loss report must name the tracks without one, a stale waveform must be refused,
# and reading the stick back must give a valid stored waveform that equals the original on the
# stick's coarse steps (5-bit height, 7-bit bands from the .2EX file) and writes to the same stick again.
# Usage: scripts/smoke-rekordbox-usb-waveform.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/library.xml"
"$bin" convert "$tmp/library.xml" --from rekordbox-xml -o "$tmp/a.oa.json" 2> /dev/null || fail "read xml"

python3 - "$tmp" <<'PY' || fail "attach waveform"
import hashlib, json, math, sys
tmp = sys.argv[1]
d = json.load(open(f"{tmp}/a.oa.json"))
for t in d["tracks"]:
    t["audio"]["duration"] = 600.0
t = d["tracks"][0]
points = math.ceil(600 * 150)
data = bytearray()
for i in range(points):
    a = (i * 7) % 256
    data += bytes([a, (a * 3) % 256, (a * 5 + 40) % 256, (a * 11) % 256])
open(f"{tmp}/first.oa.waveform", "wb").write(data)
t["analysis"] = {**(t.get("analysis") or {}), "waveform_detail": {
    "rate": 150, "points": points, "bands": ["all", "low", "mid", "high"], "encoding": "u8",
    "path": "first.oa.waveform", "sha256": hashlib.sha256(data).hexdigest(),
    "audio_sha256": t["identity"]["audio_sha256"],
}}
d["version"] = "1.1"
json.dump(d, open(f"{tmp}/a.oa.json", "w"))
PY

"$bin" validate "$tmp/a.oa.json" || fail "a.oa.json (with the waveform file) does not validate"
"$bin" convert "$tmp/a.oa.json" --to rekordbox-usb -o "$tmp/stick1" 2> "$tmp/write.log" || fail "write stick"
cat "$tmp/write.log"
grep -q "packed from the stored detail waveform" "$tmp/write.log" || fail "loss report does not say the waveform was packed from the stored one"
grep -q "no waveform stored or supplied" "$tmp/write.log" || fail "loss report does not name the tracks without a waveform"
with=$(grep -rlE "PWV5" "$tmp/stick1/PIONEER/USBANLZ" | wc -l)
[ "$with" -eq 1 ] || fail "expected waveform sections in exactly one EXT file, got $with"
two=$(find "$tmp/stick1/PIONEER/USBANLZ" -name ANLZ0000.2EX | wc -l)
[ "$two" -eq 1 ] || fail "expected a .2EX file for exactly one track, got $two"
for s in PWV6 PWV7 PWVC; do grep -rl "$s" "$tmp/stick1/PIONEER/USBANLZ" --include=ANLZ0000.2EX > /dev/null || fail "no $s section"; done
for s in PWAV PWV2; do grep -rl "$s" "$tmp/stick1/PIONEER/USBANLZ" --include=ANLZ0000.DAT > /dev/null || fail "no $s section"; done
for s in PWV3 PWV4 PWV5; do grep -rl "$s" "$tmp/stick1/PIONEER/USBANLZ" --include=ANLZ0000.EXT > /dev/null || fail "no $s section"; done
"$bin" convert "$tmp/a.oa.json" --to rekordbox-usb -o "$tmp/stick2" 2> /dev/null || fail "second write"
diff -r "$tmp/stick1" "$tmp/stick2" > /dev/null || fail "two writes of the same document differ"

# A waveform made from other audio is not used.
python3 - "$tmp" <<'PY' || fail "make stale"
import json, sys
d = json.load(open(f"{sys.argv[1]}/a.oa.json"))
d["tracks"][0]["analysis"]["waveform_detail"]["audio_sha256"] = "0" * 64
json.dump(d, open(f"{sys.argv[1]}/stale.oa.json", "w"))
PY
cp "$tmp/first.oa.waveform" "$tmp/first.oa.waveform.keep"
"$bin" convert "$tmp/stale.oa.json" --to rekordbox-usb -o "$tmp/stick3" 2> "$tmp/stale.log" || fail "write stick from the stale document"
grep -q "stale audio_sha256" "$tmp/stale.log" || fail "a stale waveform was not reported"
if grep -rlE "PWV5" "$tmp/stick3/PIONEER/USBANLZ" > /dev/null; then fail "a stale waveform was written"; fi

# Read the stick back: a valid stored waveform, equal to the original on the stick's steps.
mkdir "$tmp/back"
"$bin" convert "$tmp/stick1" --from rekordbox-usb -o "$tmp/back/b.oa.json" 2> "$tmp/read.log" || fail "read stick"
"$bin" validate "$tmp/back/b.oa.json" || fail "read-back document (with its waveform file) does not validate"
python3 - "$tmp" <<'PY' || status=1
import json, sys
tmp = sys.argv[1]
b = json.load(open(f"{tmp}/back/b.oa.json"))
a = json.load(open(f"{tmp}/a.oa.json"))
with_wf = [t for t in b["tracks"] if (t.get("analysis") or {}).get("waveform_detail")]
if len(with_wf) != 1 or b["version"] != "1.1":
    print(f"FAIL: expected one track with a waveform and version 1.1, got {len(with_wf)} / {b['version']}", file=sys.stderr); sys.exit(1)
w = with_wf[0]["analysis"]["waveform_detail"]
got = open(f"{tmp}/back/{w['path']}", "rb").read()
orig = open(f"{tmp}/first.oa.waveform", "rb").read()
if len(got) != len(orig):
    print(f"FAIL: {len(orig)} bytes became {len(got)}", file=sys.stderr); sys.exit(1)
def step(v, bits_max):  # what the stick keeps: v quantised to bits_max steps, widened back
    return (((v * bits_max + 127) // 255) * 255 + bits_max // 2) // bits_max
bad = 0
for i in range(0, len(orig), 4):
    want = (step(orig[i], 31), step(orig[i+1], 127), step(orig[i+2], 127), step(orig[i+3], 127))
    if tuple(got[i:i+4]) != want:
        bad += 1
if bad:
    print(f"FAIL: {bad} points differ from the stick's quantisation of the original", file=sys.stderr); sys.exit(1)
PY
[ "$status" -eq 0 ] && echo "rekordbox-usb waveform smoke OK"
exit "$status"
