# Architecture

OpenAnalysis is a protocol in an ecosystem, like OpenTelemetry. This repository holds three of the four layers; they are kept strictly apart so that any of them can later move to its own repository with a plain `git mv` or `git subtree split`.

| # | Layer | OpenTelemetry analogue | Where | May depend on |
| --- | --- | --- | --- | --- |
| 1 | **Protocol** | specification, semantic conventions, proto | `spec/`, `schema/`, `vectors/`, `examples/` | nothing |
| 2 | **Reference library** | the SDK/API | `crates/openanalysis` | the protocol files (schemas are embedded at build time) |
| 3 | **Ecosystem tools** | the Collector and contrib exporters | `tools/` (`openanalysis-convert`, `openanalysis-analyze`, `openanalysis-cli`, `openanalysis-vectors`) | the reference library |
| 4 | **Apps** | vendors and backends | other repositories (Hypnosis and any other DJ app) | the reference library and tools, as released |

## What each layer is

1. **Protocol.** The specification, the JSON Schemas, the timing vectors and the conformance examples. It defines the format and the rules every implementation must agree on. It never names a specific DJ app's behaviour as a requirement.
2. **Reference library.** The code any implementation needs to be conformant, and nothing more: parse and write documents, `validate` (schema plus the spec's own semantic rules), `hash` (the spec's tag-proof `audio_sha256`), and the spec's rules for grids and combining.
3. **Ecosystem tools.** Code that translates between OpenAnalysis and something else, or analyses documents without changing the format: the app adapters (Rekordbox XML and Rekordbox USB, Traktor, Serato, VirtualDJ, Mixxx), `convert`, the loss report, the analyzer (`openanalysis-analyze`, audio in, documents out), and any future diff or lint-style tool. Per-app timing checklists live with the adapters (`tools/openanalysis-convert/timing/`); the analyzer's measured quality lives in `tools/openanalysis-analyze/QUALITY.md`.
4. **Apps.** Anything with memory, a schedule, a UI, judgment or write access to a live library. Not in this repository.

## Rules

- Tools depend on the reference library, never the reverse. `scripts/check-layers.sh` runs in CI and fails if the `openanalysis` crate depends (including as a dev-dependency) on any other workspace crate, or if a tool sits under `crates/`, or if `spec/`, `schema/` or `vectors/` mention Hypnosis or DJC (case-insensitive). It also fails if a guarded crate depends on an audio decoder or on the analyze tool, or if the analyze tool depends on any workspace crate other than the reference library.
- The spec never names a DJ app's behaviour as a requirement. App mappings are documented with the adapters.
- App data goes in `ext` under the app's own reverse-DNS key (for example `com.sherwoodcallaway.hypnosis`). It never becomes a core field because one app has it.
- Published names stay as they are: the crates `openanalysis`, `openanalysis-convert`, `openanalysis-analyze`, `openanalysis-cli`, `openanalysis-vectors`, the `openanalysis` binary and the `openanalysis-analyze` binary. The `openanalysis` binary is one program; `--help` groups `validate` and `hash` (reference library) apart from `convert` (tools). The analyzer is its own program so the one most people install stays small and decoder-free.

## Does it enter the protocol? The test for any new capability

1. Is it required for two implementations to agree on what a document means? It is protocol (spec text) and, if code is needed to check it, the reference library. Nothing else qualifies.
2. Does it translate between OpenAnalysis and something else, or analyse documents without changing the format? It is an ecosystem tool.
3. Does it need memory, a schedule, a UI, judgment, or write access to live files? It is an app.
4. Already built in an app? It stays there unless a second app needs it. Then move only the pure part to the tools layer, never into the protocol.

When in doubt, it does not go in the protocol.

## Non-goals

- Analysis lives only in the analyze tool (`tools/openanalysis-analyze`, program `openanalysis-analyze`). The spec, the reference library, the converters and the `openanalysis` program never analyze audio; `scripts/check-layers.sh` fails if a guarded crate depends on an audio decoder or on the analyze tool. The analyzer writes only plain spec fields, stamps every block with its own name and version, and is one convenience: anyone can write another analyzer.

## Publishing

Three crates are published to crates.io, at one shared version: `openanalysis` (reference library), `openanalysis-convert` and `openanalysis-analyze` (ecosystem tools). `openanalysis-cli` ships as prebuilt binaries and brew (together with the `openanalysis-analyze` binary); `openanalysis-vectors` is internal. The release workflow publishes on a `v*` tag.

## Splitting later

- Tools: `git subtree split --prefix=tools` (the tools move together; they reference the reference crate by relative path, which becomes a version or git dependency).
- Protocol: `spec/`, `schema/`, `vectors/`, `examples/` and the reference crate move together; the crate embeds the schemas with `include_str!`. The schema files live in `crates/openanalysis/schema/` (one copy, so the crate package contains them); `schema/` at the root is a symlink to it.
- Revisit the split when a second reference library appears (another language), outside contributors start sending adapter PRs, or the adapters' release pace starts forcing protocol releases.
