#!/usr/bin/env bash
# audio_sha256 smoke run over smoke/audio/ (tiny generated files, checked in):
#  1. every file's `openanalysis hash` output must equal smoke/audio/expected.sha256;
#  2. after rewriting the tags (scripts/retag.py) the audio hash must be unchanged while the
#     whole-file sha256 must have changed.
# Prints explicit counts so the CI log is proof. Usage: scripts/smoke-hash.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
dir=smoke/audio
status=0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "== audio_sha256 against expected hashes =="
files=$(cd "$dir" && ls | sed '/^expected.sha256$/d' | sort)
actual=$(cd "$dir" && $OLDPWD/$bin hash $files)
echo "$actual"
total=$(echo "$files" | wc -l | tr -d ' ')
if [ "$actual" = "$(cat "$dir/expected.sha256")" ]; then
  matched=$total
else
  matched=0
  echo "FAIL: hashes differ from $dir/expected.sha256" >&2
  diff <(echo "$actual") "$dir/expected.sha256" >&2
  status=1
fi

echo
echo "== tag rewrite: audio hash unchanged, file hash changed =="
stable=0
for f in $files; do
  python3 scripts/retag.py "$dir/$f" "$tmp/$f" || { echo "FAIL: retag $f" >&2; status=1; continue; }
  before=$("$bin" hash "$dir/$f" | cut -d' ' -f1)
  after=$("$bin" hash "$tmp/$f" | cut -d' ' -f1)
  fbefore=$(sha256sum "$dir/$f" | cut -d' ' -f1)
  fafter=$(sha256sum "$tmp/$f" | cut -d' ' -f1)
  if [ "$before" = "$after" ] && [ "$fbefore" != "$fafter" ]; then
    stable=$((stable + 1))
    echo "ok   $f audio ${before:0:12}.. unchanged; file ${fbefore:0:12}.. -> ${fafter:0:12}.."
  else
    echo "FAIL $f audio $before -> $after; file $fbefore -> $fafter" >&2
    status=1
  fi
done

echo
echo "== containers without an audio_sha256 (spec 3.2): an error, never a hash =="
# Ogg and DSF bytes contain MPEG frame header lookalikes, so they must be refused by name.
cp vectors/click-48k.opus "$tmp/click.opus"
printf 'DSD \034\0\0\0\0\0\0\0\377\373\220\144\377\373\220\144' > "$tmp/lookalike.dsf"
printf 'wvpk\0\0\0\0\377\373\220\144\377\373\220\144' > "$tmp/lookalike.wv"
for f in click.opus lookalike.dsf lookalike.wv; do
  if out=$("$bin" hash "$tmp/$f" 2>"$tmp/err"); then
    echo "FAIL $f got a hash: $out" >&2
    status=1
  elif grep -q 'unsupported container' "$tmp/err"; then
    echo "ok   $f refused: $(sed 's/.*: unsupported/unsupported/' "$tmp/err")"
  else
    echo "FAIL $f: $(cat "$tmp/err")" >&2
    status=1
  fi
done

echo
echo "hash: $matched/$total match expected, $stable/$total tag-proof (audio hash unchanged, file hash changed)"
if [ "$status" -eq 0 ]; then echo "smoke-hash: all good"; else echo "smoke-hash: FAILED"; fi
exit "$status"
