#!/usr/bin/env bash
# Enforces the layering in ARCHITECTURE.md: the reference library (crate `openanalysis`)
# must not depend, directly or through other crates, on any ecosystem tool, and no tool
# may live under crates/. Also fails if the protocol layer (spec/, schema/, vectors/) names an app
# (Hypnosis or DJC). Fails with the offending path.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo metadata --format-version 1 --locked > "${TMPDIR:-/tmp}/oa-layers-meta.json"
python3 - "${TMPDIR:-/tmp}/oa-layers-meta.json" <<'PY'
import json, sys

meta = json.load(open(sys.argv[1]))
pkgs = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
root = next(i for i, p in pkgs.items() if p["name"] == "openanalysis")
members = set(meta["workspace_members"])

seen, stack, bad = set(), [(root, [pkgs[root]["name"]])], []
while stack:
    cur, path = stack.pop()
    if cur in seen:
        continue
    seen.add(cur)
    for dep in nodes[cur]["deps"]:
        did = dep["pkg"]
        # Any workspace crate other than the reference crate is a tool.
        if did in members and did != root:
            bad.append(" -> ".join(path + [pkgs[did]["name"]]))
        stack.append((did, path + [pkgs[did]["name"]]))

misplaced = [
    f'{pkgs[m]["name"]} ({pkgs[m]["manifest_path"]})'
    for m in members
    if ("/crates/" in pkgs[m]["manifest_path"]) != (m == root)
]
if bad:
    print("layering violation: the reference crate depends on a tool:", *bad, sep="\n  ")
if misplaced:
    print("layout violation: crates/ holds only the reference crate, tools live in tools/:", *misplaced, sep="\n  ")
if bad or misplaced:
    sys.exit(1)
print("layers ok: openanalysis depends on no tool; crates/ holds only the reference crate")
PY

# The protocol layer never names an app. App mappings live with the adapters in tools/.
if hits=$(grep -rniE 'hypnosis|djc' spec schema vectors); then
  echo "protocol layer names an app (move it to tools/ or reword):" >&2
  echo "$hits" >&2
  exit 1
fi
echo "protocol layer ok: spec/, schema/ and vectors/ name no app"
