# openanalysis

An open format for DJ track analysis: beat grids, cues, key and more.

A DJ's most valuable work is the prep layered on audio files: beat grids (with tempo changes), hot and memory cues, loops, keys, phrases and crates. Every app keeps it in its own closed format. openanalysis is a small, documented JSON format for that data, with a JSON Schema, a conformance corpus and a Rust validator.

Status: spec 1.0.0, private repository, not published.

Not affiliated with OALabs' "OpenAnalysis" malware-research project. The canonical domain is `openanalysis.dev`; the schema `$id`s use it.

## What is in here

| Path | What |
| --- | --- |
| `spec/SPEC.md` | The normative specification (RFC 2119 wording) |
| `spec/VERSIONING.md`, `spec/CHANGELOG.md` | Compatibility rules and history |
| `schema/` | JSON Schema 2020-12: `document`, `track` (sidecar layout) and `library` (library layout) |
| `examples/` | Valid documents; `examples/invalid/` holds documents that MUST be rejected |
| `crates/openanalysis` | Rust library: serde types, schema check, semantic checks, round-trip check |
| `crates/openanalysis-cli` | The `openanalysis` command-line validator |

## The format in 30 seconds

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

## Quickstart

```sh
cargo build
target/debug/openanalysis validate examples/*.oa.json
scripts/smoke.sh        # valid examples must pass, invalid ones must fail
```

`openanalysis validate <file...>` exits 0 when every file is valid and 1 otherwise. It checks the JSON Schema, the rules the schema cannot express (marker order, cues and phrases within the duration, unique cue slots, waveform length, crate references) and that reading then writing the document keeps every value, `ext` blocks included.

`openanalysis hash <audio...>` prints `<audio_sha256>  <path>` for MP3, FLAC, WAV, AIFF and MP4/M4A: the SHA-256 of the audio payload only (spec section 3.2), unchanged by tag edits. The library function is `openanalysis::hash::audio_sha256(path)`. For MP4 it hashes the first audio track's samples, so non-audio data in `mdat` is ignored.

Use the library from Rust:

```rust
let report = openanalysis::validate_str(&text, openanalysis::Layout::Auto);
for e in &report.errors { eprintln!("{e}"); }
```

## Licence

The specification, schemas and examples are licensed CC BY 4.0 ([LICENSE-CC-BY-4.0](LICENSE-CC-BY-4.0)). The code is licensed Apache-2.0 ([LICENSE-APACHE](LICENSE-APACHE)). See [LICENSE](LICENSE).
