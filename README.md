# OpenAnalysis

OpenAnalysis is an open JSON format for DJ track analysis (beat grids, cues, loops, key, phrases and crates), with a JSON Schema, a conformance corpus and a Rust validator. This repository holds the protocol, its reference library and, separately, tools built on it: see [ARCHITECTURE.md](ARCHITECTURE.md).

[![CI](https://github.com/shcallaway/openanalysis/actions/workflows/ci.yml/badge.svg)](https://github.com/shcallaway/openanalysis/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/shcallaway/openanalysis)](https://github.com/shcallaway/openanalysis/releases)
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


## The protocol

The protocol is `spec/`, `schema/`, `vectors/` and `examples/`: everything two implementations need to agree on what a document means. It names no app's behaviour as a requirement.

### How it works

| Layer | Path | What |
| --- | --- | --- |
| Protocol | `spec/SPEC.md` | The normative specification (RFC 2119 wording) |
| Protocol | `spec/VERSIONING.md`, `spec/CHANGELOG.md` | Compatibility rules and history |
| Protocol | `schema/` | JSON Schema 2020-12: `document`, `track` (sidecar layout) and `library` (library layout) |
| Protocol | `examples/` | Valid documents; `examples/invalid/` holds documents that MUST be rejected |
| Protocol | `vectors/` | Timing vectors: click files with known positions on the `gapless-v1` timeline |
| Reference library | `crates/openanalysis` | Rust library: serde types, schema check, semantic checks, round-trip check, `audio_sha256`, grid helpers |
| Tools | `tools/openanalysis-convert` | Library behind `convert`: the Rekordbox XML, Rekordbox USB, Traktor NML, Serato, VirtualDJ and Mixxx adapters, the loss report, id reuse |
| Tools | `tools/openanalysis-cli` | The one `openanalysis` binary: `validate` and `hash` (reference library), `convert` (tools) |
| Tools | `tools/openanalysis-vectors` | `oa-vectors`: measures decoders against the timing vectors |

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


### Limitations of the format and the reference library

- It defines and validates the format. It does not analyze audio: nothing here detects beats, keys or cues.
- `hash` covers MP3, FLAC, WAV, AIFF and MP4/M4A. Fragmented MP4 is not covered.
- The validator is Rust only. Other languages can use the JSON Schema in `schema/`, which cannot express every rule (marker order, cue ranges and crate references are checked by the validator).
- The spec has had no outside implementers yet, so expect clarifications and patch releases (see [spec/VERSIONING.md](spec/VERSIONING.md)).


## Reference library

The Rust crate `openanalysis` (`crates/openanalysis`) parses and writes documents, validates them (schema plus the spec's own rules), computes `audio_sha256` and implements the spec's grid rules. Nothing else. It depends on no tool.

### Install the `openanalysis` command

No account or token is required once the repository is public.

**Homebrew (macOS and Linux):**

```sh
brew tap shcallaway/openanalysis https://github.com/shcallaway/openanalysis
brew install openanalysis
```

**Prebuilt download:** pick the archive for your machine from the [latest release](https://github.com/shcallaway/openanalysis/releases/latest) (macOS arm64 and x86_64, Linux arm64 and x86_64 as static binaries, Windows x86_64), check it against the `SHA256SUMS` file on the release, unpack it and put `openanalysis` on your `PATH`. The macOS binaries are not signed, so a browser download is quarantined by Gatekeeper; clear it once with:

```sh
xattr -d com.apple.quarantine openanalysis
```

(Homebrew installs are not affected.)

**From source** (needs a Rust toolchain):

```sh
git clone https://github.com/shcallaway/openanalysis.git
cd openanalysis
cargo install --path tools/openanalysis-cli
```

`cargo build` alone leaves the validator at `target/debug/openanalysis`.

### Use from Rust

Both libraries are on crates.io, with no account or token needed:

```sh
cargo add openanalysis            # parse, write, validate, hash
cargo add openanalysis-convert    # the app adapters (Rekordbox, Traktor, VirtualDJ, Mixxx, Serato)
```

Docs: [docs.rs/openanalysis](https://docs.rs/openanalysis) and [docs.rs/openanalysis-convert](https://docs.rs/openanalysis-convert). The three crates share one version. A breaking change to either crate's Rust API is a major version bump.

### Validate and hash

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


## Tools

Tools translate or analyse OpenAnalysis documents; they do not define the format. They live in `tools/`, depend on the reference library and never the reverse (CI enforces it). The `openanalysis` binary is one program: `validate` and `hash` come from the reference library, `convert` from the tools.

### Supported apps

`openanalysis convert` reads and writes these app formats (details under [Convert](#convert)):

| App | Format | Read | Write |
|---|---|---|---|
| Rekordbox | XML export | yes | yes |
| Traktor | `collection.nml` | yes | yes |
| Serato | `_Serato_` folder and tags | yes | yes (copies only) |
| VirtualDJ | `database.xml`, `MyLists` | yes | yes |
| Mixxx | `mixxxdb.sqlite` | yes | yes (new file) |

### Convert

`openanalysis convert` turns an app's library file into an OpenAnalysis document and back. One adapter per app format: Rekordbox XML, Traktor NML, Serato, VirtualDJ and Mixxx so far. Two adapters chain in one command, so a library goes from one app to the other through OpenAnalysis without an intermediate file.

```sh
openanalysis convert rekordbox.xml --from rekordbox-xml -o library.oa.json
openanalysis convert library.oa.json --to rekordbox-xml -o rekordbox.xml
openanalysis convert rekordbox.xml --from rekordbox-xml --ids-from old.oa.json -o library.oa.json
openanalysis convert collection.nml --from traktor-nml -o library.oa.json
openanalysis convert rekordbox.xml --from rekordbox-xml --to traktor-nml -o collection.nml
openanalysis convert ~/Documents/VirtualDJ --from virtualdj -o library.oa.json
openanalysis convert library.oa.json --to virtualdj -o virtualdj-out
```

- `--from` is needed unless the input ends in `.oa.json`; `--to` unless `-o` does. Run it on the machine that holds the audio: the converter hashes each file, and a track whose file is missing is skipped and listed.
- `--ids-from` keeps the track and collection `id`s of an earlier document, matched by the app's own track id (Rekordbox `TrackID`; for Traktor, the file's `VOLUME` + `DIR` + `FILE` key; for VirtualDJ, the file path), then by audio hash. An ambiguous hash match is reported, not guessed.
- Every run prints a loss report on stderr. After a write, the converter reads the file back with the same adapter and lists every field that changed or disappeared, by path, with track counts.
- When the app's format holds less than the document (a variable-tempo grid in Traktor, cue colours, phrases), the report says so: tracks written only approximately are listed one by one, and everything else shows as a measured diff. Another app's own data (`ext`) is one line per app.
- It exits 1 when the input cannot be read or the output is not valid, and writes only the `-o` file.

```text
$ openanalysis convert examples/rekordbox/library.xml --from rekordbox-xml -o library.oa.json
read: 6 of 7 tracks, 1 skipped
skipped tracks: 1
  Missing - Not on this disk: audio file not found: /nonexistent/My Music/Café.mp3
```

**Rekordbox USB** (`--from rekordbox-usb`, `--to rekordbox-usb`) reads and writes the `PIONEER/` layout a CDJ or XDJ plays from: `export.pdb`, the `ANLZ` analysis files (beat grid, hot and memory cues, loops, waveforms, phrases), playlists and the audio. Reading takes a stick made by Rekordbox or by this adapter. Writing needs a new or empty folder (never write into a real stick directly: build the folder, then copy it), copies the audio, and writes exactly what the document holds; nothing is detected and no audio is decoded. Waveform sections are built from the track's stored detail waveform (spec 1.1) when its `audio_sha256` matches, or taken from the bytes a calling app supplies; with neither, the stick has no waveforms and the loss report says so. Reading a stick stores its PWV5 waveform as a detail waveform file next to the output document (heights 5 bits, colours 3 bits per band: as exact as the stick). The same document and audio always give the same bytes. A stick has eight hot cue pads and no fade or load cues; those are listed per track. Phrases are written as Rekordbox phrase sections (not verified on a deck). Timing uses the Rekordbox offsets, unmeasured. Go app to app in one command: `openanalysis convert rekordbox.xml --from rekordbox-xml --to rekordbox-usb -o stick-folder`.

**VirtualDJ** (`--from virtualdj`, `--to virtualdj`) reads `database.xml`: tags, key, the beat grid (`Scan Bpm` is seconds per beat, `Scan Phase` a beat position), hot cues and saved loops (`Poi`). VirtualDJ keeps playlists in separate `.vdjfolder` files under `MyLists/`, so pass the VirtualDJ folder (the one holding `database.xml`) as the input to read them, and an empty folder as the output to write them; a plain `database.xml` path reads and writes songs only. Everything it cannot map (automix points, remix points, extra anchors, unknown attributes) is kept in `ext` under `dev.openanalysis.virtualdj` and written back. Go app to app in one command: `openanalysis convert rekordbox.xml --from rekordbox-xml --to virtualdj -o virtualdj-out`. Write into a scratch folder, never into VirtualDJ's own folder.

Rekordbox's own exports are only the XML you get from File > Export Collection. `tools/openanalysis-convert/timing/REKORDBOX-TIMING.md` and `tools/openanalysis-convert/timing/VIRTUALDJ-TIMING.md` are the checklists for measuring each app's timing against the click vectors.

#### Mixxx

```sh
openanalysis convert mixxxdb.sqlite --from mixxx -o library.oa.json
openanalysis convert library.oa.json --to mixxx -o new-mixxxdb.sqlite
```

- Reading opens the library read-only and never writes next to it; convert a copy while Mixxx is closed. Writing always creates a new file in Mixxx's schema version 39 (Mixxx 2.4.0 and 2.5.x) and refuses to overwrite one. Nothing here opens a live library for writing.
- Mapped: tags, rating, colour, key, play count, BPM and beat grid (`BeatGrid` and `BeatMap`), the main cue, hot cues, loops, playlists and crates (a crate is a playlist marked as a crate in `ext`). Everything else in the `library` table, the cues Mixxx has but OpenAnalysis does not (Intro, Outro, Jump), and Auto DJ and history playlists go in `ext` under `dev.openanalysis.mixxx` and come back on a Mixxx to Mixxx round trip.
- Mixxx has no memory cues, fade points, folders or bars, and stores beat positions as whole sample frames, so those are reported as lost or changed when another app's library goes through it.
- Mixxx's frame numbers are decoder output frames. On macOS they match OpenAnalysis time exactly (measured, `tools/openanalysis-convert/timing/RESULTS.md`). On Windows and Linux Mixxx uses other decoders and positions on files with encoder delay or priming can differ (not measured).

Traktor's `collection.nml` is in `~/Documents/Native Instruments/Traktor <version>/`. Close Traktor before converting, write to a new file and import that, never over the live collection. `tools/openanalysis-convert/timing/TRAKTOR-TIMING.md` is the timing checklist.

#### Serato

Serato keeps cues, loops, grids and the track colour inside each audio file (in the tag area, which differs by file type), the track list in `_Serato_/database V2` and the crates in `_Serato_/Subcrates`.

```sh
openanalysis convert ~/Music/_Serato_ --from serato -o library.oa.json
openanalysis convert library.oa.json --to serato -o /Volumes/SERATO
openanalysis convert rekordbox.xml --from rekordbox-xml --to serato -o /Volumes/SERATO
```

- **Reading** takes the `_Serato_` folder (or the folder holding it) and never writes.
- **Writing never edits your audio files.** `-o` must be a new or empty folder or drive root. The tool copies each audio file there, adds Serato's data to the copy, and checks the copy before it counts: same `audio_sha256` as the original, every non-Serato tag item unchanged, the Serato data reads back as written. A copy that fails is deleted, listed, and the run exits 1. Crates and `database V2` are written last. Redo a run by erasing the output; there is no merge and no overwrite. The drive needs room for a second copy of the audio.
- MP3, AIFF, WAV, FLAC and M4A are written; Ogg tracks are skipped and listed. The tool touches only Serato's own items: it splices the Serato `GEOB` frames (MP3, AIFF, and WAV's `id3 ` chunk; `GEO` frames in an ID3v2.2 tag), Vorbis comments (FLAC) or `com.serato.dj` atoms (M4A) into the copy's existing tag at the byte level. Every other frame and atom is kept byte for byte and never parsed, the ID3 version stays as it was (an ID3v2.3 tag stays 2.3), and APE and ID3v1 trailers are untouched, so files whose tags other software rejects (a bad APE tag, a TDRC with a bad month, a truncated POPM) are written like any other. A file the tool still cannot splice (for example a compressed ID3v2.2 tag) fails the check and is listed with the reason.
- Grid positions and tempos are stored by Serato as 32-bit floats, so they come back rounded at the sixth digit; the loss report shows it.
- Serato has no memory cues, no bar positions and no phrases; a cue without a pad takes a free one (8 pads), more than 8 are dropped, and these show in the loss report. Crate order is not kept (Serato sorts them).


### Limitations of the tools

- Serato's timing offsets are not measured either (MP3 only, from Mixxx's numbers, UNMEASURED); Serato cue colours are written as stored, not snapped to Serato's palette; Serato's own re-analysis of a copy on first load is unchecked. `tools/openanalysis-convert/timing/SERATO-TIMING.md` is the checklist.
- The XML writers (Rekordbox, Traktor, VirtualDJ) drop characters XML 1.0 cannot hold (control characters below U+0020 except tab, line feed and carriage return); the loss report lists each value. The original stays in the source document.
- `convert` reads and writes Rekordbox XML, Traktor NML, Serato, VirtualDJ and Mixxx (`mixxxdb.sqlite`) only. It does not read Rekordbox's `master.db` or OneLibrary (encrypted), does not write USB sticks (`export.pdb`), and does not analyse audio. Rekordbox's and Traktor's timing offsets are not measured yet: until `tools/openanalysis-convert/timing/RESULTS.md` says otherwise, cue and grid positions can be off by up to a few tens of milliseconds on MP3s without a LAME header and on M4A files (Rekordbox), and on any MP3 or M4A (Traktor).
- Traktor NML holds one tempo and one grid anchor per track, no cue colours, no phrases, no time signature, and no year without a full release date. A variable-tempo grid from Rekordbox is written as one tempo from its first marker, and the report names each such track with how far off the beats end up; Traktor's grid anchor is a downbeat, so a marker that is not on beat 1 moves back to the bar's first beat (same beats, different marker); nothing is invented to fill the gap. Smart lists are skipped. The `MUSICAL_KEY` numbering and the MP3 offset come from community notes, not from a file Traktor wrote, and have not been checked in Traktor. The writer names the boot volume `Macintosh HD` unless the document carries another.
- VirtualDJ's timing is also unmeasured: `convert` assumes its positions are on the OpenAnalysis timeline for every container, which only a third party has checked.
- VirtualDJ holds one tempo and one beat position per song, with no downbeat: a grid with tempo changes or meter changes loses them on the way into VirtualDJ (the loss report lists it). A single tempo is written as seconds per beat with twelve decimals, so it comes back exactly, and the first beat is assumed to be beat 1 of the bar. It has no cue roles (load, fade in, fade out), no energy, no phrases and no sample rate. It reads `MyLists` only: smart folders, `Folders` and the sampler are skipped, and a playlist entry for a song that is not in `database.xml` is dropped. A Windows-style path (`C:\Music\a.mp3`) is skipped and listed on a machine that does not have the file at that path, and `idx`, `Scan` and `Num` values written for songs that did not come from VirtualDJ are copied from other readers' notes, not checked against a running VirtualDJ.
- Mixxx libraries made on Windows or Linux are read with macOS timing (see Convert). A written Mixxx library has `header_parsed` off, so Mixxx reads the tags and duration from each file on first load. Waveforms, cover art and Mixxx's other tables are not converted.
- `convert` omits `audio.duration`, because XML has only whole seconds. A track with a missing or unreadable audio file is skipped.


## Repository layout

See [ARCHITECTURE.md](ARCHITECTURE.md) for the four layers, what each may depend on, and the test for where a new capability belongs.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
scripts/smoke.sh
scripts/smoke-convert.sh
scripts/smoke-serato.sh
scripts/smoke-rekordbox-usb.sh
scripts/smoke-serato-damaged.sh
scripts/smoke-convert-traktor.sh
scripts/smoke-convert-virtualdj.sh
scripts/smoke-convert-xml-safe.sh
cargo run -q -p openanalysis-vectors -- check vectors
scripts/check-layers.sh
```

CI runs the same steps plus the shared lint check for the Python scripts. PRs welcome; open an issue first for big changes.

## Status

Experimental. The 1.0.0 spec follows [semantic versioning](spec/VERSIONING.md) but has had no outside implementers yet. See [spec/CHANGELOG.md](spec/CHANGELOG.md).

---

Built by [Sherwood Callaway](https://sherwoodcallaway.com). The specification, schemas and examples are [CC BY 4.0](LICENSE-CC-BY-4.0); the code is [Apache-2.0](LICENSE-APACHE). See [LICENSE](LICENSE).
