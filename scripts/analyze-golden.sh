#!/usr/bin/env bash
# The analyzer's output must not depend on the platform. This analyses the timing vectors and
# the synthetic loop, and prints one digest per file over what was measured (audio facts, grid,
# tempo, key, waveform, fingerprint; not timestamps, versions or ids). CI runs it on Linux and
# macOS and compares with scripts/analyze-golden.txt. After an intended change to the analysis
# (which also bumps the crate version), refresh the file with `scripts/analyze-golden.sh --update`.
set -euo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/in"
cp vectors/click-* "$work/in/"
rm -f "$work"/in/*.oa.json "$work"/in/*.opus
python3 scripts/make-analyzer-fixture.py "$work/in/loop128.wav"
cargo run -q --release -p openanalysis-analyze -- --key "$work/in" --library "$work/library.oa.json" 2>/dev/null
python3 - "$work/library.oa.json" > "$work/golden.txt" <<'PY'
import hashlib, json, sys
tracks = json.load(open(sys.argv[1]))["tracks"]
for t in sorted(tracks, key=lambda t: t["identity"]["path_hints"][0]):
    a = t.get("analysis", {})
    def bare(block):
        return None if block is None else {k: v for k, v in block.items() if k != "source"}
    measured = {
        "audio": t["audio"],
        "grid": bare(a.get("grid")),
        "tempo": bare(a.get("tempo")),
        "key": bare(a.get("key")),
        "waveform": bare(a.get("waveform")),
        "chromaprint": t["identity"].get("chromaprint"),
    }
    digest = hashlib.sha256(json.dumps(measured, sort_keys=True).encode()).hexdigest()
    print(digest, t["identity"]["path_hints"][0])
PY
# The stored detail waveforms (sidecar mode only), byte for byte.
cargo run -q --release -p openanalysis-analyze -- "$work/in" 2>/dev/null
(cd "$work/in" && sha256sum -- *.oa.waveform) >> "$work/golden.txt"
if [ "${1:-}" = "--update" ]; then
  cp "$work/golden.txt" scripts/analyze-golden.txt
  echo "updated scripts/analyze-golden.txt"
else
  diff "$work/golden.txt" scripts/analyze-golden.txt && echo "analyze golden: ok"
fi
