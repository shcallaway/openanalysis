#!/usr/bin/env bash
# Conformance smoke run: every file in examples/ must validate, every file in
# examples/invalid/ must be rejected. Prints explicit counts so the CI log is proof.
# Usage: scripts/smoke.sh [path/to/openanalysis]
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
bin="${1:-target/debug/openanalysis}"
status=0

echo "== valid examples (must pass) =="
valid_total=0
valid_ok=0
for f in examples/*.oa.json examples/*.oa.json.gz; do
  valid_total=$((valid_total + 1))
  if "$bin" validate "$f"; then
    valid_ok=$((valid_ok + 1))
  else
    echo "FAIL: valid example rejected: $f" >&2
    status=1
  fi
done

echo
echo "== invalid examples (must fail) =="
invalid_total=0
invalid_rejected=0
for f in examples/invalid/*.oa.json examples/invalid/*.oa.json.gz; do
  invalid_total=$((invalid_total + 1))
  if out=$("$bin" validate "$f"); then
    echo "UNEXPECTED PASS $f" >&2
    status=1
  else
    invalid_rejected=$((invalid_rejected + 1))
    echo "rejected $f"
    echo "$out" | sed -n '2,3p'
  fi
done

echo
echo "valid: $valid_ok/$valid_total accepted, invalid: $invalid_rejected/$invalid_total rejected"
if [ "$valid_total" -eq 0 ] || [ "$invalid_total" -eq 0 ]; then
  echo "FAIL: no examples found" >&2
  status=1
fi
if [ "$status" -eq 0 ]; then echo "smoke: all good"; else echo "smoke: FAILED"; fi
exit "$status"
