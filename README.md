# OpenAnalysis

OpenAnalysis is an open JSON format for DJ track analysis (beat grids, cues, loops, key, phrases and crates), with a JSON Schema, a conformance corpus and a Rust validator.

[![CI](https://github.com/shcallaway/openanalysis/actions/workflows/ci.yml/badge.svg)](https://github.com/shcallaway/openanalysis/actions/workflows/ci.yml)
[![License: Apache-2.0 and CC BY 4.0](https://img.shields.io/badge/license-Apache--2.0%20%2B%20CC%20BY%204.0-blue)](LICENSE)

```text
$ openanalysis validate examples/Drop.mp3.oa.json examples/library.oa.json
OK   examples/Drop.mp3.oa.json
OK   examples/library.oa.json

$ openanalysis validate examples/invalid/bad-color.oa.json
FAIL examples/invalid/bad-color.oa.json
  error: /tracks/0/metadata/color: "red" does not match "^#[0-9a-f]{6}$"
1 of 1 file(s) failed
```

```sh
git clone https://github.com/shcallaway/openanalysis.git && cd openanalysis && cargo run -q -p openanalysis-cli -- validate examples/*.oa.json
```

A DJ's most valuable work is the prep layered on audio files: beat grids (with tempo changes), hot and memory cues, loops, keys, phrases and crates. Every app keeps it in its own closed format. OpenAnalysis is a small, documented format for that data. Not affiliated with OALabs' "OpenAnalysis" malware-research project. The canonical domain is `openanalysis.dev`; the schema `$id`s use it.

## Install

You need a Rust toolchain. No account or token is required.

```sh
git clone https://github.com/shcallaway/openanalysis.git
cd openanalysis
cargo build
```

The validator is then at `target/debug/openanalysis`. `cargo install --path crates/openanalysis-cli` puts it on your `PATH`.

## Usage

```sh
openanalysis validate examples/*.oa.json
openanalysis hash vectors/click-44k.flac vectors/click-44k.wav
scripts/smoke.sh        # valid examples must pass, invalid ones must fail
```

`openanalysis validate <file...>` exits 0 when every file is valid and 1 otherwise. It checks the JSON Schema, the rules the schema cannot express (marker order, cues and phrases within the duration, unique cue slots, waveform length, crate references) and that reading then writing the document keeps every value, `ext` blocks included.

`openanalysis hash <audio...>` prints `<audio_sha256>  <path>` for MP3, FLAC, WAV, AIFF and MP4/M4A: the SHA-256 of the audio payload only (spec section 3.2), unchanged by tag edits.

```text
$ openanalysis hash vectors/click-44k.flac vectors/click-44k.wav
ba5d2df5b82b98adcc9a9895fadf35f499d32be90662523a1621d918f674cac6  vectors/click-44k.flac
5cd659eb92cf979534a2ac6ccea02353f5f670be3d940be70ca25de8c47bc7c9  vectors/click-44k.wav
```

The library function is `openanalysis::hash::audio_sha256(path)`. For MP4 it hashes the first audio track's samples, so non-audio data in `mdat` is ignored. To validate from Rust:

```rust
let report = openanalysis::validate_str(&text, openanalysis::Layout::Auto);
for e in &report.errors { eprintln!("{e}"); }
```

## How it works

| Path | What |
| --- | --- |
| `spec/SPEC.md` | The normative specification (RFC 2119 wording) |
| `spec/VERSIONING.md`, `spec/CHANGELOG.md` | Compatibility rules and history |
| `schema/` | JSON Schema 2020-12: `document`, `track` (sidecar layout) and `library` (library layout) |
| `examples/` | Valid documents; `examples/invalid/` holds documents that MUST be rejected |
| `crates/openanalysis` | Rust library: serde types, schema check, semantic checks, round-trip check |
| `crates/openanalysis-cli` | The `openanalysis` command-line validator |

- One document type, two layouts. A **sidecar** holds one track and sits next to the audio as `<audio file name>.oa.json` (for example `Drop.mp3.oa.json`). A **library** file holds many tracks plus the crate (folder and playlist) tree, in any `*.oa.json` file.
- Tracks are identified by a minted UUID, with `audio_sha256` (hash of the audio stream, so tag edits do not change it) as evidence.
- Every time position is in seconds on a named timeline (`gapless-v1`), so it maps to exactly one sample.
- Anything a user edited is marked `source.method: "user"`, so importers do not overwrite it. App-specific data goes in reverse-DNS `ext` blocks that every tool must preserve.

A trimmed sidecar:

```json
{
  "format": "openanalysis",
  "version": "1.0",
  "tracks": [{
    "id": "0193f6a2-7c1e-7b52-9a40-3d2f5e8c1a77",
    "identity": {"file_sha256": "5a0e7c1d2b3f4a5968778695a4b3c2d1e0f1a2b3c4d5e6f708192a3b4c5d6e7f"},
    "audio": {"timeline": "gapless-v1", "duration": 237.74},
    "analysis": {
      "grid": {"markers": [{"time": 0.512, "bpm": 128.0}], "source": {"method": "user"}},
      "key": {"value": "A:minor"}
    },
    "cues": [{"kind": "cue", "slot": 0, "time": 30.512, "name": "Build"}]
  }]
}
```

Full examples: [`examples/Drop.mp3.oa.json`](examples/Drop.mp3.oa.json) (tempo change, cues, loops, key, phrases, waveform) and [`examples/library.oa.json`](examples/library.oa.json) (crates).

Full examples: [`examples/Drop.mp3.oa.json`](examples/Drop.mp3.oa.json) (tempo change, cues, loops, key, phrases, waveform) and [`examples/library.oa.json`](examples/library.oa.json) (crates). The normative text is [spec/SPEC.md](spec/SPEC.md).

## Limitations

- It defines and validates the format. It does not analyze audio: nothing here detects beats, keys or cues.
- `hash` covers MP3, FLAC, WAV, AIFF and MP4/M4A. Fragmented MP4 is not covered.
- The validator is Rust only. Other languages can use the JSON Schema in `schema/`, which cannot express every rule (marker order, cue ranges and crate references are checked by the validator).
- The spec has not been published as a release yet, so details can still change without a version bump.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
scripts/smoke.sh
cargo run -q -p openanalysis-vectors -- check vectors
```

CI runs the same steps plus the shared lint check for the Python scripts. PRs welcome; open an issue first for big changes.

## Status

Experimental. The 1.0.0 spec is a pre-release: nothing has been published, so the format can still change without a version bump. See [spec/CHANGELOG.md](spec/CHANGELOG.md).

---

Built by [Sherwood Callaway](https://sherwoodcallaway.com). The specification, schemas and examples are [CC BY 4.0](LICENSE-CC-BY-4.0); the code is [Apache-2.0](LICENSE-APACHE). See [LICENSE](LICENSE).
