#!/usr/bin/env bash
# Conformance smoke run: every file in examples/ must validate, every file in
# examples/invalid/ must be rejected. Usage: scripts/smoke.sh [path/to/opentrackid]
set -uo pipefail
cd "$(dirname "$0")/.."
bin="${1:-target/debug/opentrackid}"
status=0

echo "== valid examples (must pass) =="
if ! "$bin" validate examples/*.otid.json; then
  echo "FAIL: a valid example was rejected" >&2
  status=1
fi

echo
echo "== invalid examples (must fail) =="
for f in examples/invalid/*.otid.json; do
  if out=$("$bin" validate "$f"); then
    echo "UNEXPECTED PASS $f" >&2
    status=1
  else
    echo "rejected $f"
    echo "$out" | sed -n '2,3p'
  fi
done

echo
if [ "$status" -eq 0 ]; then echo "smoke: all good"; else echo "smoke: FAILED"; fi
exit "$status"
