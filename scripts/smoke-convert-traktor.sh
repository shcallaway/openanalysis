#!/usr/bin/env bash
# Traktor smoke run: the hand-written collection in examples/traktor/ goes NML -> OpenAnalysis
# -> NML -> OpenAnalysis. Every output must validate, the loss report of the write must be
# empty, and converting again with --ids-from must give the same bytes. Then the app-to-app
# run: the Rekordbox fixture goes to Traktor and back through OpenAnalysis in single commands.
# Usage: scripts/smoke-convert-traktor.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

# The fixture's audio lives in vectors/; point its paths at this checkout. Traktor writes
# paths with "/:" between folders.
root="$(printf '%s' "$PWD" | sed 's#/#/:#g')"
sed "s#@ROOT@#$root#g" examples/traktor/collection.nml > "$tmp/collection.nml"
sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/library.xml"

"$bin" convert "$tmp/collection.nml" --from traktor-nml -o "$tmp/a.oa.json" 2> "$tmp/read.log" || fail "read"
cat "$tmp/read.log"
grep -q "read: 6 of 8 tracks, 2 skipped" "$tmp/read.log" || fail "expected 6 of 8 tracks, 2 skipped"
"$bin" validate "$tmp/a.oa.json" || fail "a.oa.json does not validate"
# The MP3 with an encoder header frame: its cue at 576.122 ms is 550 ms of audio (one frame, 26.1 ms, later).
grep -q '"time": 0.55,' "$tmp/a.oa.json" || fail "MP3 header-frame offset not applied"

"$bin" convert "$tmp/a.oa.json" --to traktor-nml -o "$tmp/b.nml" 2> "$tmp/write.log" || fail "write"
cat "$tmp/write.log"
grep -q "^loss: none" "$tmp/write.log" || fail "write reported loss"

"$bin" convert "$tmp/b.nml" --from traktor-nml --ids-from "$tmp/a.oa.json" -o "$tmp/c.oa.json" 2> /dev/null || fail "second read"
"$bin" validate "$tmp/c.oa.json" || fail "c.oa.json does not validate"
cmp "$tmp/a.oa.json" "$tmp/c.oa.json" || fail "second conversion with --ids-from changed the document"
"$bin" convert "$tmp/c.oa.json" --to traktor-nml -o "$tmp/b2.nml" 2> /dev/null || fail "second write"
cmp "$tmp/b.nml" "$tmp/b2.nml" || fail "second write changed the NML"

# App to app, one command each way. The Rekordbox fixture has a variable-tempo track that
# Traktor's single tempo cannot hold: the report must say so, and cues must still land.
"$bin" convert "$tmp/library.xml" --from rekordbox-xml --to traktor-nml -o "$tmp/rb.nml" 2> "$tmp/chain.log" || fail "rekordbox to traktor"
cat "$tmp/chain.log"
grep -q "^wrote 6 of 6 tracks" "$tmp/chain.log" || fail "expected 6 of 6 tracks written to Traktor"
grep -q "tracks written approximately: 1" "$tmp/chain.log" || fail "variable-tempo grid not reported"
grep -q "Meter Change: variable-tempo grid" "$tmp/chain.log" || fail "approximation not reported for the track"
"$bin" convert "$tmp/rb.nml" --from traktor-nml --to rekordbox-xml -o "$tmp/rb2.xml" 2> "$tmp/back.log" || fail "traktor to rekordbox"
cat "$tmp/back.log"
grep -q "^wrote 6 of 6 tracks" "$tmp/back.log" || fail "expected 6 of 6 tracks written back to Rekordbox"
"$bin" convert "$tmp/rb2.xml" --from rekordbox-xml -o "$tmp/rb.oa.json" 2> /dev/null || fail "read the Rekordbox file written from Traktor"
"$bin" validate "$tmp/rb.oa.json" || fail "rb.oa.json does not validate"

# Unreadable input and an unknown format exit 1, and nothing is written.
if "$bin" convert "$tmp/missing.nml" --from traktor-nml -o "$tmp/x.oa.json" 2> /dev/null; then fail "missing input exited 0"; fi
if "$bin" convert "$tmp/library.xml" --from traktor-nml -o "$tmp/y.oa.json" 2> /dev/null; then fail "a Rekordbox file read as NML exited 0"; fi
[ ! -e "$tmp/x.oa.json" ] && [ ! -e "$tmp/y.oa.json" ] || fail "a failed run wrote its output"

if [ "$status" -eq 0 ]; then echo "smoke-convert-traktor: all good"; else echo "smoke-convert-traktor: FAILED"; fi
exit "$status"
