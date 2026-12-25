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

# Analysis lives only in the analyze tool (ARCHITECTURE.md, Non-goals): the guarded crates may
# not pull in an audio decoder or analyser, nor depend on the analyze tool. The list is explicit
# so the analyzer can decode without weakening the rule for these. openanalysis-vectors is not
# guarded: it is internal and unpublished and decodes only to measure where decoders place the
# timing-vector clicks. The analyzer may depend on the reference library only, never on the
# converters or the program crates.
DECODERS = {"symphonia", "rodio", "cpal", "minimp3", "minimp3_fixed", "lewton", "claxon", "hound",
            "ffmpeg-next", "ffmpeg-sys-next", "ffmpeg-sys", "ffmpeg", "rust-ffmpeg", "aubio", "aubio-rs",
            "aubio-sys", "essentia", "libloading_audio", "audiopus", "audiopus_sys", "mp3-decoder",
            "creek", "kira", "fundsp", "dasp", "rubato", "spectrum-analyzer", "rustfft", "realfft"}
GUARDED = {"openanalysis", "openanalysis-convert", "openanalysis-cli"}
decoders = []
for m in members:
    if pkgs[m]["name"] not in GUARDED:
        continue
    stack2, seen2 = [(m, [pkgs[m]["name"]])], set()
    while stack2:
        cur, path = stack2.pop()
        if cur in seen2:
            continue
        seen2.add(cur)
        for dep in nodes[cur]["deps"]:
            name = pkgs[dep["pkg"]]["name"]
            if name == "openanalysis-analyze":
                decoders.append(" -> ".join(path + [name]))
            if name in DECODERS or name.startswith("symphonia"):
                decoders.append(" -> ".join(path + [name]))
            stack2.append((dep["pkg"], path + [name]))
if decoders:
    print("analysis lives only in the analyze tool: a guarded crate depends on an audio decoder, an analyser or the analyze tool:", *sorted(set(decoders)), sep="\n  ")

# The analyze tool depends on the reference library only among the workspace's crates.
analyzer = next((m for m in members if pkgs[m]["name"] == "openanalysis-analyze"), None)
tool_deps = []
if analyzer:
    for dep in nodes[analyzer]["deps"]:
        did = dep["pkg"]
        if did in members and did != root:
            tool_deps.append(pkgs[did]["name"])
if tool_deps:
    print("the analyze tool may depend on the reference library only, not on:", *sorted(tool_deps), sep="\n  ")
if bad or misplaced or decoders or tool_deps:
    sys.exit(1)
print("layers ok: openanalysis depends on no tool; crates/ holds only the reference crate; no audio decoder or analyze tool in the guarded crates; the analyze tool depends on the reference library only")
PY

# The protocol layer never names an app. App mappings live with the adapters in tools/.
if hits=$(grep -rniE 'hypnosis|djc' spec schema vectors); then
  echo "protocol layer names an app (move it to tools/ or reword):" >&2
  echo "$hits" >&2
  exit 1
fi
echo "protocol layer ok: spec/, schema/ and vectors/ name no app"
