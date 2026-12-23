#!/usr/bin/env bash
# VirtualDJ convert smoke run: the hand-written folder in examples/virtualdj/ (database.xml
# plus MyLists/) goes VirtualDJ -> OpenAnalysis -> VirtualDJ -> OpenAnalysis. Every output
# must validate, the loss report of the write must be empty, converting again with --ids-from
# must give the same bytes, and every VirtualDJ file written must use CRLF line endings
# (VirtualDJ treats a database.xml with LF endings as corrupt). It also chains the Rekordbox
# fixture through OpenAnalysis into VirtualDJ and back.
# Usage: scripts/smoke-convert-virtualdj.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

# The fixture's audio lives in vectors/; point its paths at this checkout.
cp -r examples/virtualdj "$tmp/in"
find "$tmp/in" -type f \( -name database.xml -o -name '*.vdjfolder' \) -exec sed -i.bak "s#@ROOT@#$PWD#g" {} +
find "$tmp/in" -name '*.bak' -delete

"$bin" convert "$tmp/in" --from virtualdj -o "$tmp/a.oa.json" 2> "$tmp/read.log" || fail "read"
cat "$tmp/read.log"
grep -q "read: 6 of 8 tracks, 2 skipped" "$tmp/read.log" || fail "expected 6 of 8 tracks, 2 skipped"
"$bin" validate "$tmp/a.oa.json" || fail "a.oa.json does not validate"

"$bin" convert "$tmp/a.oa.json" --to virtualdj -o "$tmp/out" 2> "$tmp/write.log" || fail "write"
cat "$tmp/write.log"
grep -q "^loss: none" "$tmp/write.log" || fail "write reported loss"
[ -f "$tmp/out/MyLists/Sets.subfolders/Warm-up.vdjfolder" ] || fail "nested playlist not written"
for f in "$tmp/out/database.xml" "$tmp/out/MyLists/All.vdjfolder"; do
  total="$(wc -l < "$f" | tr -d ' ')"
  crlf="$(grep -c $'\r$' "$f")"
  [ "$total" = "$crlf" ] || fail "$f is not CRLF throughout ($crlf of $total lines)"
done

"$bin" convert "$tmp/out" --from virtualdj --ids-from "$tmp/a.oa.json" -o "$tmp/c.oa.json" 2> "$tmp/again.log" || fail "second read"
"$bin" validate "$tmp/c.oa.json" || fail "c.oa.json does not validate"
cmp "$tmp/a.oa.json" "$tmp/c.oa.json" || fail "second conversion with --ids-from changed the document"

"$bin" convert "$tmp/c.oa.json" --to virtualdj -o "$tmp/out2" 2> /dev/null || fail "second write"
diff -r "$tmp/out" "$tmp/out2" > /dev/null || fail "second write changed the files"

# A single database.xml file (no playlists) works too.
"$bin" convert "$tmp/a.oa.json" --to virtualdj -o "$tmp/db.xml" 2> "$tmp/file.log" || fail "write to a file"
"$bin" convert "$tmp/db.xml" --from virtualdj -o "$tmp/d.oa.json" 2> /dev/null || fail "read the written file"

# Chain: Rekordbox XML -> OpenAnalysis -> VirtualDJ -> OpenAnalysis.
sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/rb.xml"
"$bin" convert "$tmp/rb.xml" --from rekordbox-xml -o "$tmp/rb.oa.json" 2> /dev/null || fail "chain: rekordbox read"
"$bin" convert "$tmp/rb.oa.json" --to virtualdj -o "$tmp/rbout" 2> "$tmp/chain.log" || fail "chain: virtualdj write"
cat "$tmp/chain.log"
"$bin" convert "$tmp/rbout" --from virtualdj -o "$tmp/rb2.oa.json" 2> /dev/null || fail "chain: virtualdj read"
"$bin" validate "$tmp/rb2.oa.json" || fail "chain: rb2.oa.json does not validate"
"$bin" convert "$tmp/rb2.oa.json" --to rekordbox-xml -o "$tmp/rb2.xml" 2> /dev/null || fail "chain: rekordbox write"

# A write must not mix into an existing set of playlists.
if "$bin" convert "$tmp/a.oa.json" --to virtualdj -o "$tmp/out" 2> /dev/null; then fail "wrote into a folder that already has playlists"; fi

if [ "$status" -eq 0 ]; then echo "smoke-convert-virtualdj: all good"; else echo "smoke-convert-virtualdj: FAILED"; fi
exit "$status"
