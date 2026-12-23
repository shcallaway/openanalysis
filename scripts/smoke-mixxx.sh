#!/usr/bin/env bash
# Mixxx adapter smoke run, on a hand-written library (examples/mixxx/library.sql, loaded with
# Python's sqlite3, so no Mixxx and no real library is involved):
#   Mixxx -> OpenAnalysis -> Mixxx -> OpenAnalysis -> Mixxx, which must lose nothing and
#   reach a fixed point (same document, same bytes), and
#   Rekordbox XML -> Mixxx -> OpenAnalysis -> Rekordbox XML, which must run and validate.
# Also: the input library is never modified and an existing output is never overwritten.
# Usage: scripts/smoke-mixxx.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
fail() { echo "FAIL: $*" >&2; status=1; }

sed "s#@ROOT@#$PWD#" examples/mixxx/library.sql > "$tmp/library.sql"
python3 - "$tmp" <<'PY' || { echo "FAIL: building the fixture" >&2; exit 1; }
import sqlite3, sys
con = sqlite3.connect(sys.argv[1] + "/mixxxdb.sqlite")
con.executescript(open(sys.argv[1] + "/library.sql").read())
con.commit()
PY
before="$(sha256sum "$tmp/mixxxdb.sqlite" | cut -d' ' -f1)"

"$bin" convert "$tmp/mixxxdb.sqlite" --from mixxx -o "$tmp/a.oa.json" 2> "$tmp/read.log" || fail "read"
cat "$tmp/read.log"
grep -q "read: 5 of 6 tracks, 1 skipped" "$tmp/read.log" || fail "expected 5 of 6 tracks, 1 skipped"
"$bin" validate "$tmp/a.oa.json" || fail "a.oa.json does not validate"
[ "$(sha256sum "$tmp/mixxxdb.sqlite" | cut -d' ' -f1)" = "$before" ] || fail "reading changed the input"
for f in "$tmp"/*-journal "$tmp"/*-wal "$tmp"/*-shm; do
  [ -e "$f" ] && fail "reading left $f next to the input"
done

"$bin" convert "$tmp/a.oa.json" --to mixxx -o "$tmp/b.sqlite" 2> "$tmp/write.log" || fail "write"
cat "$tmp/write.log"
grep -q "^loss: none" "$tmp/write.log" || fail "write reported loss"

"$bin" convert "$tmp/b.sqlite" --from mixxx --ids-from "$tmp/a.oa.json" -o "$tmp/c.oa.json" 2> /dev/null || fail "second read"
"$bin" validate "$tmp/c.oa.json" || fail "c.oa.json does not validate"
cmp "$tmp/a.oa.json" "$tmp/c.oa.json" || fail "second conversion with --ids-from changed the document"
"$bin" convert "$tmp/c.oa.json" --to mixxx -o "$tmp/b2.sqlite" 2> /dev/null || fail "second write"
cmp "$tmp/b.sqlite" "$tmp/b2.sqlite" || fail "second write changed the library"

# A Mixxx library is only written to a new file.
if "$bin" convert "$tmp/c.oa.json" --to mixxx -o "$tmp/b.sqlite" 2> /dev/null; then fail "overwrote an existing file"; fi
[ "$(sha256sum "$tmp/b.sqlite" | cut -d' ' -f1)" = "$(sha256sum "$tmp/b2.sqlite" | cut -d' ' -f1)" ] || fail "the existing file changed"

# The written file is a complete schema-39 library.
python3 - "$tmp/b.sqlite" <<'PY' || fail "written library does not look like Mixxx's schema"
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
tables = {r[0] for r in con.execute("select name from sqlite_master where type = 'table'")}
need = {"library", "track_locations", "cues", "Playlists", "PlaylistTracks", "crates", "crate_tracks",
        "settings", "directories", "LibraryHashes", "track_analysis"}
assert need <= tables, need - tables
v = con.execute("select value from settings where name = 'mixxx.schema.version'").fetchone()[0]
assert v == "39", v
PY

# Another app's library through Mixxx and back.
sed "s#@ROOT@#$PWD#" examples/rekordbox/library.xml > "$tmp/library.xml"
"$bin" convert "$tmp/library.xml" --from rekordbox-xml -o "$tmp/r.oa.json" 2> /dev/null || fail "rekordbox read"
"$bin" convert "$tmp/r.oa.json" --to mixxx -o "$tmp/r.sqlite" 2> "$tmp/leg1.log" || fail "rekordbox to mixxx"
cat "$tmp/leg1.log"
"$bin" convert "$tmp/r.sqlite" --from mixxx -o "$tmp/r2.oa.json" 2> /dev/null || fail "mixxx read"
"$bin" validate "$tmp/r2.oa.json" || fail "r2.oa.json does not validate"
"$bin" convert "$tmp/r2.oa.json" --to rekordbox-xml -o "$tmp/r2.xml" 2> /dev/null || fail "rekordbox write"

# Unreadable input exits 1 and writes nothing.
echo "not a database" > "$tmp/junk.sqlite"
if "$bin" convert "$tmp/junk.sqlite" --from mixxx -o "$tmp/x.oa.json" 2> /dev/null; then fail "junk input exited 0"; fi
[ ! -e "$tmp/x.oa.json" ] || fail "a failed run wrote its output"

if [ "$status" -eq 0 ]; then echo "smoke-mixxx: all good"; else echo "smoke-mixxx: FAILED"; fi
exit "$status"
