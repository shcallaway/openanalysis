#!/usr/bin/env bash
# XML safety smoke run: a track whose title and artist hold a control character that XML 1.0
# cannot carry (U+0001) and one that it can (U+009C, mojibake in real tags) is written to every
# XML adapter. Each file written must parse as XML, the U+0001 case must show in the loss
# report, and the U+009C text must survive a round trip unchanged.
# Usage: scripts/smoke-convert-xml-safe.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/rb.xml"
"$bin" convert "$tmp/rb.xml" --from rekordbox-xml -o "$tmp/a.oa.json" 2> /dev/null || fail "read fixture"
python3 - "$tmp/a.oa.json" "$tmp/bad.oa.json" <<'PY' || fail "make fixture"
import json, sys
d = json.load(open(sys.argv[1]))
m = d["tracks"][0]["metadata"]
m["title"] = "Bad\u0001Title R\u00c3\u009cF\u00c3\u009cS"
m["artists"] = ["Art\u0001ist"]
json.dump(d, open(sys.argv[2], "w"), ensure_ascii=True)
PY
"$bin" validate "$tmp/bad.oa.json" || fail "fixture does not validate"

for spec in "rekordbox-xml:rb-out.xml" "traktor-nml:out.nml" "virtualdj:vdj-out.xml"; do
  app="${spec%%:*}"; out="$tmp/${spec#*:}"
  "$bin" convert "$tmp/bad.oa.json" --to "$app" -o "$out" 2> "$tmp/$app.log" || fail "$app: write"
  python3 -c 'import sys, xml.dom.minidom as m; m.parse(sys.argv[1])' "$out" 2> /dev/null || fail "$app: output is not valid XML"
  grep -q "metadata.title" "$tmp/$app.log" || fail "$app: loss report does not list the title"
  "$bin" convert "$out" --from "$app" -o "$tmp/$app.oa.json" 2> "$tmp/$app.read.log" || fail "$app: read back"
  grep -q "control characters" "$tmp/$app.read.log" && fail "$app: reading our own file stripped characters"
  python3 - "$tmp/$app.oa.json" <<'PY' || fail "$app: U+009C text changed in the round trip"
import json, sys
t = json.load(open(sys.argv[1]))["tracks"][0]["metadata"]["title"]
assert t == "BadTitle R\u00c3\u009cF\u00c3\u009cS", t
PY
done

if [ "$status" -eq 0 ]; then echo "smoke-convert-xml-safe: all good"; else echo "smoke-convert-xml-safe: FAILED"; fi
exit "$status"
