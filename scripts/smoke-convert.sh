#!/usr/bin/env bash
# Convert smoke run: the hand-written Rekordbox XML in examples/rekordbox/ goes XML ->
# OpenAnalysis -> XML -> OpenAnalysis. Every output must validate, the loss report of the
# write must be empty, and converting again with --ids-from must give the same bytes.
# Usage: scripts/smoke-convert.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

# The fixture's audio lives in vectors/; point its Location URLs at this checkout.
sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/library.xml"

"$bin" convert "$tmp/library.xml" --from rekordbox-xml -o "$tmp/a.oa.json" 2> "$tmp/read.log" || fail "read"
cat "$tmp/read.log"
grep -q "read: 6 of 7 tracks, 1 skipped" "$tmp/read.log" || fail "expected 6 of 7 tracks, 1 skipped"
"$bin" validate "$tmp/a.oa.json" || fail "a.oa.json does not validate"

"$bin" convert "$tmp/a.oa.json" --to rekordbox-xml -o "$tmp/b.xml" 2> "$tmp/write.log" || fail "write"
cat "$tmp/write.log"
grep -q "^loss: none" "$tmp/write.log" || fail "write reported loss"

"$bin" convert "$tmp/b.xml" --from rekordbox-xml --ids-from "$tmp/a.oa.json" -o "$tmp/c.oa.json" 2> "$tmp/again.log" || fail "second read"
"$bin" validate "$tmp/c.oa.json" || fail "c.oa.json does not validate"
cmp "$tmp/a.oa.json" "$tmp/c.oa.json" || fail "second conversion with --ids-from changed the document"

"$bin" convert "$tmp/c.oa.json" --to rekordbox-xml -o "$tmp/b2.xml" 2> /dev/null || fail "second write"
cmp "$tmp/b.xml" "$tmp/b2.xml" || fail "second write changed the XML"

# Unreadable input and an unknown format exit 1, and nothing is written.
if "$bin" convert "$tmp/missing.xml" --from rekordbox-xml -o "$tmp/x.oa.json" 2> /dev/null; then fail "missing input exited 0"; fi
if "$bin" convert "$tmp/library.xml" -o "$tmp/y.oa.json" 2> /dev/null; then fail "missing --from exited 0"; fi
[ ! -e "$tmp/x.oa.json" ] && [ ! -e "$tmp/y.oa.json" ] || fail "a failed run wrote its output"

if [ "$status" -eq 0 ]; then echo "smoke-convert: all good"; else echo "smoke-convert: FAILED"; fi
exit "$status"
