#!/usr/bin/env bash
# Smoke test of `openanalysis-analyze` on a small hand-made folder: the timing vectors plus a
# synthetic 128 BPM loop. Checks that every document validates, the loop's tempo, first
# downbeat and key come out right, a second run changes nothing (byte for byte), a fresh
# folder gives the same bytes, existing user data survives a re-analysis, library mode
# matches, and the audio files are untouched.
set -euo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
analyze() { cargo run -q -p openanalysis-analyze -- --key "$@"; }
analyze_nokey() { cargo run -q -p openanalysis-analyze -- "$@"; }
oa() { cargo run -q -p openanalysis-cli -- "$@"; }
export SOURCE_DATE_EPOCH=1700000000

folder="$work/folder"
mkdir -p "$folder/vectors"
cp vectors/click-44k.wav vectors/click-44k.flac vectors/click-44k.aiff \
  vectors/click-lame-header.mp3 vectors/click-no-header.mp3 vectors/click-aac-apple.m4a \
  "$folder/vectors/"
python3 scripts/make-analyzer-fixture.py "$folder/loop128.wav"
# An AppleDouble file carries an audio extension but is not audio: it must be ignored.
printf 'not audio' > "$folder/._loop128.wav"

audio_hashes() { (cd "$1" && find . -type f \( -name '*.wav' -o -name '*.flac' -o -name '*.aiff' -o -name '*.mp3' -o -name '*.m4a' \) | sort | xargs sha256sum); }
audio_hashes "$folder" > "$work/audio.before"

# 0. Without --key no key is written; asking for it later adds it and nothing else moves.
nk="$work/nokey"
mkdir -p "$nk"
cp "$folder/loop128.wav" "$nk/"
analyze_nokey "$nk"
python3 - "$nk" <<'PY'
import json, sys
t = json.load(open(sys.argv[1] + "/loop128.wav.oa.json"))["tracks"][0]
assert "key" not in t["analysis"], t["analysis"]
assert "grid" in t["analysis"]
PY
analyze "$nk"
python3 - "$nk" <<'PY'
import json, sys
t = json.load(open(sys.argv[1] + "/loop128.wav.oa.json"))["tracks"][0]
assert t["analysis"]["key"]["value"] == "A:minor", t["analysis"]
PY
analyze_nokey "$nk"
python3 - "$nk" <<'PY'
import json, sys
t = json.load(open(sys.argv[1] + "/loop128.wav.oa.json"))["tracks"][0]
assert t["analysis"]["key"]["value"] == "A:minor", "a key written earlier must stay"
PY

# 1. First run: every file gets a valid sidecar.
analyze "$folder" --report "$work/report1.json"
count=$(find "$folder" -name '*.oa.json' | wc -l)
[ "$count" -eq 7 ] || { echo "expected 7 sidecars, found $count" >&2; exit 1; }
find "$folder" -name '*.oa.json' -print0 | xargs -0 cargo run -q -p openanalysis-cli -- validate --quiet
python3 - "$folder" "$work/report1.json" <<'PY'
import json, sys
folder, report = sys.argv[1], sys.argv[2]
r = json.load(open(report))["files"]
assert [f["path"] for f in r] == sorted(f["path"] for f in r), "report not sorted"
assert all(f["status"] == "written" for f in r), r
t = json.load(open(f"{folder}/loop128.wav.oa.json"))["tracks"][0]
grid = t["analysis"]["grid"]
marker = grid["markers"][0]
assert abs(marker["bpm"] - 128.0) < 0.1, marker
assert abs(marker["time"] - 0.100) < 0.010, marker
assert grid["beats_per_bar"] == 4 and grid["source"]["app"] == "openanalysis-analyze", grid
assert t["analysis"]["key"]["value"] == "A:minor", t["analysis"]["key"]
assert t["audio"]["timeline"] == "gapless-v1" and abs(t["audio"]["duration"] - 24.0) < 1e-6
assert t["analysis"]["waveform"]["bins"] == 1024
import hashlib, math
wd = t["analysis"]["waveform_detail"]
assert wd["path"] == "loop128.wav.oa.waveform" and wd["rate"] == 150, wd
assert wd["points"] == math.ceil(24.0 * 150), wd
data = open(f"{folder}/{wd['path']}", "rb").read()
assert len(data) == wd["points"] * 4 and hashlib.sha256(data).hexdigest() == wd["sha256"], "waveform file"
assert wd["audio_sha256"] == t["identity"]["audio_sha256"]
assert json.load(open(f"{folder}/loop128.wav.oa.json"))["version"] == "1.1"
assert "created" not in json.load(open(f"{folder}/loop128.wav.oa.json"))
print("loop128: 128.0 BPM grid, first downbeat", marker["time"], "s, key A:minor")
PY

# 2. Second run: nothing to do, and not a byte changes.
cp -r "$folder" "$work/after-first"
analyze "$folder" --report "$work/report2.json"
python3 - "$work/report2.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))["files"]
assert all(f["status"] == "unchanged" for f in r), r
PY
diff -r "$work/after-first" "$folder"

# 3. A fresh copy of the same audio gives the same bytes (determinism, no hidden inputs).
fresh="$work/fresh"
mkdir -p "$fresh/vectors"
cp "$folder"/loop128.wav "$fresh/"
cp "$folder"/vectors/click-* "$fresh/vectors/"
find "$fresh" -name '*.oa.json' -delete
analyze "$fresh" --report "$work/report3.json"
for f in $(cd "$folder" && find . -name '*.oa.json' | sort); do cmp "$folder/$f" "$fresh/$f"; done
cmp "$work/report1.json" "$work/report3.json"

# 4. Existing data is merged, never clobbered: a user's cue, title, key and an extension
#    survive --force, and the track keeps its id.
python3 - "$folder/loop128.wav.oa.json" <<'PY'
import json, sys
p = sys.argv[1]
d = json.load(open(p))
t = d["tracks"][0]
t["metadata"] = {"title": "Kept title"}
t["cues"] = [{"kind": "cue", "time": 1.5, "slot": 0, "name": "Drop"}]
t["analysis"]["key"] = {"value": "C:major", "source": {"method": "user"}}
t["ext"]["com.example.app"] = {"note": "mine"}
json.dump(d, open(p, "w"), indent=2)
PY
id_before=$(python3 -c "import json,sys;print(json.load(open(sys.argv[1]))['tracks'][0]['id'])" "$folder/loop128.wav.oa.json")
analyze "$folder/loop128.wav" --force
python3 - "$folder/loop128.wav.oa.json" "$id_before" <<'PY'
import json, sys
t = json.load(open(sys.argv[1]))["tracks"][0]
assert t["id"] == sys.argv[2], "id changed"
assert t["metadata"]["title"] == "Kept title"
assert t["cues"][0]["name"] == "Drop"
assert t["analysis"]["key"] == {"value": "C:major", "source": {"method": "user"}}, t["analysis"]["key"]
assert t["ext"]["com.example.app"] == {"note": "mine"}
assert t["analysis"]["grid"]["source"]["app"] == "openanalysis-analyze"
PY
oa validate --quiet "$folder/loop128.wav.oa.json"

# 5. An invalid sidecar is reported and left alone.
printf '{"broken":' > "$folder/vectors/click-44k.wav.oa.json"
analyze "$folder" --report "$work/report5.json"
python3 - "$work/report5.json" <<'PY'
import json, sys
r = {f["path"]: f for f in json.load(open(sys.argv[1]))["files"]}
assert r["vectors/click-44k.wav"]["status"] == "skipped", r["vectors/click-44k.wav"]
PY
[ "$(cat "$folder/vectors/click-44k.wav.oa.json")" = '{"broken":' ]

# 6. Library mode: one valid file, rerun is unchanged and byte-identical.
analyze "$fresh" --library "$work/library.oa.json" --report "$work/lib-report1.json"
oa validate --quiet "$work/library.oa.json"
cp "$work/library.oa.json" "$work/library.first"
analyze "$fresh" --library "$work/library.oa.json" --report "$work/lib-report2.json"
cmp "$work/library.first" "$work/library.oa.json"
python3 - "$work/lib-report2.json" <<'PY'
import json, sys
assert all(f["status"] == "unchanged" for f in json.load(open(sys.argv[1]))["files"])
PY
[ ! -e "$work/library.oa.json.partial" ]

# 7. The audio never changed.
audio_hashes "$folder" > "$work/audio.after"
cmp "$work/audio.before" "$work/audio.after"
echo "analyze smoke: ok"
