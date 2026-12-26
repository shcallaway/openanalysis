#!/usr/bin/env bash
# Smoke test of the analyzer's tag reading: tagged copies of the timing vectors (MP3 with
# ID3v2.4, MP3 with ID3v1 only, FLAC with Vorbis comments, M4A with MP4 atoms) go through
# `openanalysis-analyze`. Checks the spec `metadata` and identity fields, that lists stay lists,
# that a rerun and a fresh copy give the same bytes, that existing metadata is never
# overwritten, that the stamp names the tag-filled fields, and that the audio files are untouched.
set -euo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
analyze() { cargo run -q -p openanalysis-analyze -- "$@"; }
oa() { cargo run -q -p openanalysis-cli -- "$@"; }
export SOURCE_DATE_EPOCH=1700000000

folder="$work/folder"
python3 scripts/make-tagged-fixtures.py vectors "$folder"
audio_hashes() { (cd "$1" && find . -type f \( -name '*.mp3' -o -name '*.flac' -o -name '*.m4a' \) | sort | xargs sha256sum); }
audio_hashes "$folder" > "$work/audio.before"

analyze "$folder" --report "$work/report1.json"
oa validate --quiet "$folder"/*.oa.json

python3 - "$folder" <<'PY'
import json, sys
folder = sys.argv[1]
def track(name):
    return json.load(open(f"{folder}/{name}.oa.json"))["tracks"][0]

full = {
    "title": "Tagged Title",
    "artists": ["Artist One", "Artist, Two"],
    "remixers": ["Remixer One"],
    "album": "The Album",
    "album_artist": "Various",
    "genres": ["House", "Techno"],
    "label": "Some Label",
    "year": 2024,
    "release_date": "2024-06-07",
    "track_number": 3,
    "track_total": 12,
    "disc_number": 1,
    "disc_total": 2,
    "comment": "A comment",
    "bpm": 128.0,
}
ids = {"isrc": "GBAJY2400001", "musicbrainz_recording_id": "5b11f4ce-a62d-471e-81fc-a69a8278c7da"}
for name, rating in (("tagged.mp3", 4), ("tagged.flac", 4), ("tagged.m4a", None)):
    t = track(name)
    want = dict(full)
    if rating:
        want["rating"] = rating
    assert t["metadata"] == want, (name, t["metadata"], want)
    for k, v in ids.items():
        assert t["identity"][k] == v, (name, k, t["identity"])
    stamp = t["ext"]["com.sherwoodcallaway.openanalysis-analyze"]
    assert set(stamp["tags"]) == set(want) | set(ids), (name, stamp)
    assert "metadata" not in {k for k in t["analysis"]}, name

v1 = track("tagged-v1.mp3")["metadata"]
assert v1["title"] == "V1 Title" and v1["artists"] == ["V1 Artist"] and v1["album"] == "V1 Album", v1
assert v1["year"] == 2001 and "release_date" not in v1 and v1["track_number"] == 7, v1
assert v1["genres"] == ["Electronic"] and v1["comment"] == "V1 comment", v1
assert "rating" not in v1 and "bpm" not in v1, v1
print("tags: mp3, flac, m4a and id3v1 fill the spec fields")
PY

# A second run changes nothing; a fresh copy gives the same bytes.
cp -r "$folder" "$work/after-first"
analyze "$folder" --report "$work/report2.json"
diff -r "$work/after-first" "$folder"
fresh="$work/fresh"
mkdir "$fresh"
cp "$folder"/tagged* "$fresh/"
find "$fresh" -name '*.oa.json' -delete -o -name '*.oa.waveform' -delete
analyze "$fresh" --report "$work/report3.json"
for f in $(cd "$folder" && ls ./*.oa.json ./*.oa.waveform); do cmp "$folder/$f" "$fresh/$f"; done

# Existing metadata is never overwritten; empty fields are filled; a user's list stays whole.
python3 - "$folder/tagged.mp3.oa.json" <<'PY'
import json, sys
p = sys.argv[1]
d = json.load(open(p))
t = d["tracks"][0]
t["metadata"] = {"title": "Kept title", "artists": ["Mine"], "year": 1999, "track_number": 1}
del t["identity"]["isrc"]
t["ext"]["com.sherwoodcallaway.openanalysis-analyze"].pop("tags")
json.dump(d, open(p, "w"), indent=2)
PY
analyze "$folder/tagged.mp3" --force
python3 - "$folder/tagged.mp3.oa.json" <<'PY'
import json, sys
t = json.load(open(sys.argv[1]))["tracks"][0]
m = t["metadata"]
assert m["title"] == "Kept title" and m["artists"] == ["Mine"], m
assert m["year"] == 1999 and "release_date" not in m, m
assert m["track_number"] == 1 and m["track_total"] == 12, m
assert m["album"] == "The Album" and m["genres"] == ["House", "Techno"], m
assert t["identity"]["isrc"] == "GBAJY2400001"
tags = t["ext"]["com.sherwoodcallaway.openanalysis-analyze"]["tags"]
assert "title" not in tags and "album" in tags and "isrc" in tags and "year" not in tags, tags
PY
oa validate --quiet "$folder/tagged.mp3.oa.json"

# A file with no tags gets no metadata object and no tags stamp.
mkdir "$work/plain"
cp vectors/click-44k.wav "$work/plain/"
analyze "$work/plain"
python3 - "$work/plain/click-44k.wav.oa.json" <<'PY'
import json, sys
t = json.load(open(sys.argv[1]))["tracks"][0]
assert "metadata" not in t, t.get("metadata")
assert "tags" not in t["ext"]["com.sherwoodcallaway.openanalysis-analyze"]
PY

# The audio never changed.
audio_hashes "$folder" > "$work/audio.after"
cmp "$work/audio.before" "$work/audio.after"
echo "analyze tags smoke: ok"
