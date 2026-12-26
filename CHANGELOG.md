# Changelog

## v1.3.0 — 2026-12-25 (yanked: openanalysis-waveform; use 2.0.0)

- **Rekordbox USB adapter:** `openanalysis convert --to rekordbox-usb <dir>` writes an OpenAnalysis document and its audio as the `PIONEER/` layout a CDJ or XDJ reads (`export.pdb`, `exportExt.pdb`, `ANLZ0000.DAT/.EXT` per track, playlists and folders, copied audio), and `--from rekordbox-usb <dir>` reads a stick, made by this adapter or by Rekordbox, back into a document (metadata, key, tempo, beat grids, hot and memory cues, loops, phrases, playlists). The writer only writes to a new or empty folder, never touches the source audio, and is deterministic. The code moved here from Hypnosis's `rbexport`, so Hypnosis now depends on the published crates. Translation only: nothing is detected. Phrases are written as PSSI sections (unverified on hardware). Timing offsets are the Rekordbox XML ones (unmeasured).
- **New crate `openanalysis-waveform`** (published, same version): audio decoding and the five Pioneer waveform variants, called by the USB adapter. An ecosystem tool, not part of the protocol or the reference library.
- The tamper seal the stick writer leaves is now `PIONEER/openanalysis-manifest.json` (it was `hypnosis-manifest.json`); the old names are still read.
- No change to the specification.

## v3.4.0 — 2026-12-26

- **Rekordbox USB writer, closing the gaps `scripts/verify-rekordbox-usb.sh` found** (checked against Rekordbox 7.2's own export, not yet on hardware):
  - The colour detail waveform (PWV5) is written in Rekordbox's bit layout (it was not), and read back the same way.
  - A track with a waveform now also gets the `.2EX` file CDJ-3000s read: the 3-band detail (PWV7, exact), the 3-band preview (PWV6), the colour preview (PWV4, fitted to Rekordbox's values) and PWVC. The reader prefers PWV7's bands.
  - New sections: PQT2 (the extended beat grid, with each beat's time below a millisecond; PQTZ times now round down like Rekordbox's) and PVB2 (the FLAC seek index, 400 frame positions found by reading frame headers, no decoding).
  - Cover art: the picture embedded in the audio is written as `PIONEER/Artwork/00001/a<n>.jpg` (80x80) and `a<n>_m.jpg` (240x240), with an artwork row for the track. PNG and JPEG covers are read; equal pictures on one album share a row.
  - The bitrate is written as Rekordbox writes it (MP3's first audio frame, the PCM rate for WAV and AIFF, 0 for FLAC and AAC) instead of 0. Reads the audio's own header with `lofty`; no new tags are written.
  - The Loose Tape "doubled BPM" in the #49 notes does not reproduce: the writer, the document and the read-back all give 122 to 126 BPM for that track.

## v3.3.0 — 2026-12-26

- **`openanalysis-analyze` reads the file's own tags** (ID3v1/v2 in MP3, WAV and AIFF; Vorbis comments in FLAC and Ogg; MP4 atoms in M4A) into the spec's existing `metadata` fields: title, artists, remixers, album, album artist, genres, label, year, release date, track and disc number and total, comment, rating (1 to 5; unrated stays absent) and the tag's BPM, plus `identity.isrc` and `identity.musicbrainz_recording_id`. Lists stay lists (repeated Vorbis fields, NUL-separated ID3 values, several MP4 `data` atoms); nothing is split on commas or joined. Values that have no spec field are dropped. Tags are only read, never written, and the audio is untouched. Tag values only fill fields that are empty: an existing document's metadata and ids are never overwritten, and a file with no usable tags gets no `metadata`. The spec has no per-field source on `metadata`, so the names of the fields filled from tags are listed in the analyzer's `ext` stamp (`tags`). Uses the `lofty` crate (MIT OR Apache-2.0). Library API: `openanalysis_analyze::tags::{read_tags, FileTags}` and `FileAnalysis::tags`. A file analysed by an older version is analysed again. No change to the specification.

## v3.2.0 — 2026-12-25

- **`openanalysis-analyze` writes the detail waveform** (spec 1.1, section 10a): in sidecar mode each track gets `<audio file name>.oa.waveform` next to the audio (4-band peak values, 150 points per second, uncompressed, on the `gapless-v1` timeline) and a `waveform_detail` block with the file's sha256 and the audio's `audio_sha256`; such a document declares version 1.1. Library mode writes none. The waveform code moved here from Hypnosis (`openanalysis_analyze::waveform::{compute_detail, on_spec_timeline, …}`), unchanged. A file analysed by an older version is analysed again.

## v3.1.0 — 2026-12-25

- **New: `openanalysis-analyze`** (crate and program, `tools/openanalysis-analyze`): listens to a file or a whole folder and writes OpenAnalysis documents (tempo, beat grid, preview waveform, fingerprint; key only with `--key`, experimental), a sidecar per file or one library file. Incremental, resumable, merges into existing documents without clobbering, deterministic. Extracted from Hypnosis's analysis code; the tempo and pitch detection no longer use aubio (GPL), so the crate is Apache-2.0. Ships in the same release archives and brew formula as `openanalysis`. The spec, the reference library and the `openanalysis` program still never analyse audio.
- `scripts/check-layers.sh` now also fails if a guarded crate depends on the analyze tool, or the analyze tool on anything but the reference library.

## v3.0.0 — 2026-12-25

- **Specification 1.1:** the detail waveform, `analysis.waveform_detail` (spec section 10a): 150 points per second, four bands (`all`, `low`, `mid`, `high`), peak amplitude on a linear byte scale, stored uncompressed as a binary file next to the document and tied to the audio by `audio_sha256`. Optional; every 1.0 document stays valid. Vector `click-44k.flac.oa.waveform`, produced by `vectors/waveform.py`, never by a crate that reads audio.
- **Breaking, `openanalysis`:** the public model structs and enums are `#[non_exhaustive]`, so a later additive spec field is not a breaking change. Build them with `Type::new(required fields)` (or `Default`) and set the optional fields on the result; `Collection::folder`, `Collection::playlist` and `with_ext` build collections, and `Collection::name` and `is_folder` read them. Matches on `Collection`, `CueKind` need a wildcard arm. `Identity` also implements `Default`.
- **`rekordbox-usb` writer uses stored waveforms:** when a track has a `waveform_detail` whose `audio_sha256` matches the track's audio and whose file is valid (found next to the document, right length, right `sha256`), the five Pioneer sections (PWAV, PWV2, PWV3, PWV4, PWV5) are built from it. This reshapes stored data and reads no audio. Bytes the caller supplies (`Ctx::waveform_override`, or `StickTrack::waveforms`) win. A track with neither, or with a stale or damaged stored waveform, gets none, and the loss report says which. Approximations: heights are 5 bits (PWV2 4 bits, PWV4 7 bits), PWV5 colours 3 bits per band, PWAV, PWV2 and PWV4 take the largest value over the points a column covers, whiteness comes from the band peaks. New `waveform` module and `Ctx::doc_dir`, `Ctx::waveform_dir`.
- **`rekordbox-usb` reader stores the stick's waveform:** PWV5 becomes a stored detail waveform (`<audio file name>.oa.waveform` next to the output document, version 1.1). It is as exact as the stick: 5-bit height, 3-bit colour per band (reading it back and writing it again gives the same sections). A stick with no PWV5 gives none; PWV6 and PWV7 are not read yet.
- `convert` to an `.oa.json` in another folder rewrites a stored waveform's `path` so it still reaches the same file.
- `Ctx` has new public fields, so the convert crate also takes a major version. CI smoke `scripts/smoke-rekordbox-usb-waveform.sh`.

## v2.0.0 — 2026-12-25

- **Removed `openanalysis-waveform`** (1.3.0 is yanked on crates.io). Analysis, including audio decoding and waveform computation, is out of scope for now; see ARCHITECTURE.md.
- **Breaking, `openanalysis-convert`:** the Rekordbox USB stick writer decodes and computes nothing. `AudioFacts`, `AudioCache` and the `export_stick_with_cache*` functions are gone; `StickTrack` gains `duration_secs`, `sample_rate` and `waveforms: Option<Waveforms>`, and `Waveforms` is plain data (the five Pioneer sections as bytes the caller computed). With `None`, the stick is written without waveform sections. `openanalysis convert --to rekordbox-usb` has no waveform data, so it writes none and lists every such track in the loss report; it also needs `audio.duration` in the document (the Rekordbox XML adapter records none, so a track without one is skipped and listed, since measuring it would mean decoding the audio); the stick reader does not set it either.
- `scripts/check-layers.sh` fails if a guarded crate (`openanalysis`, `openanalysis-convert`, `openanalysis-cli`) depends on an audio decoder.

## v1.2.0 — 2026-12-24

- **Published on crates.io:** the reference library [`openanalysis`](https://crates.io/crates/openanalysis) and the converters [`openanalysis-convert`](https://crates.io/crates/openanalysis-convert), so apps depend on a released version instead of vendoring source. Both share this version number; from here, a breaking change to either crate's Rust API is a major bump. The CLI and `openanalysis-vectors` are not published (the CLI ships as binaries and brew). The release workflow publishes both crates on a tag (keyless trusted publishing) and skips a version already published.
- The JSON Schemas now live in `crates/openanalysis/schema/` (one copy, shipped inside the crate); `schema/` at the repository root is a symlink to it. No change to the schemas or the specification.
- CI runs `cargo package` and a `cargo publish --dry-run` on every PR.
- Repository layout: the three tool crates (`openanalysis-convert`, `openanalysis-cli`, `openanalysis-vectors`) moved from `crates/` to `tools/`, and the per-app timing checklists from `vectors/` to `tools/openanalysis-convert/timing/`. Crate and binary names are unchanged. New `ARCHITECTURE.md` (protocol, reference library, tools, apps) and a CI check that the reference crate depends on no tool. `openanalysis --help` groups `validate` and `hash` apart from `convert`. No change to the specification.
- Prebuilt `openanalysis` binaries on every release (macOS arm64 and x86_64, Linux arm64 and x86_64 static, Windows x86_64) with SHA256 sums, built by `.github/workflows/release.yml` on a `v*` tag (or run by hand for an existing tag).
- Homebrew formula in `Formula/openanalysis.rb`: `brew tap shcallaway/openanalysis https://github.com/shcallaway/openanalysis && brew install openanalysis`. The release workflow opens the version bump on a branch.

## v1.1.0 — 2026-12-23

- `openanalysis convert`: Rekordbox XML to and from OpenAnalysis, with `--ids-from` and a measured loss report (new crate `openanalysis-convert`). Rekordbox's timing offsets are unmeasured until `vectors/REKORDBOX-TIMING.md` has been run.
- `openanalysis convert`: Traktor NML (`--from/--to traktor-nml`), and app to app in one command (`--from rekordbox-xml --to traktor-nml`). A variable-tempo grid Traktor cannot hold is listed per track. Traktor's timing offsets are unmeasured until `vectors/TRAKTOR-TIMING.md` has been run.
- `openanalysis convert --from mixxx` / `--to mixxx`: Mixxx `mixxxdb.sqlite` (schema 39, Mixxx 2.4 and 2.5) to and from OpenAnalysis. Writes only to a new file. Timing measured on macOS (CoreAudio); Windows and Linux unmeasured.
- `openanalysis convert --from/--to virtualdj`: VirtualDJ `database.xml` (and `MyLists` playlists when given the VirtualDJ folder) to and from OpenAnalysis, with `--ids-from` and the measured loss report. VirtualDJ's timing is unmeasured until `vectors/VIRTUALDJ-TIMING.md` has been run.
- `openanalysis convert --from/--to serato`: reads `_Serato_` (database, crates, cues, loops, grids) and writes verified copies of MP3, AIFF, WAV, FLAC and M4A files with Serato's data (spliced into the tag at the byte level: other frames, the ID3 version and APE/ID3v1 trailers stay as they were, so damaged tags are written too), never touching the originals. Timing is unmeasured until `vectors/SERATO-TIMING.md` has been run.

## v1.0.0 — 2026-12-23

- First tagged release of the validator and library crates (`openanalysis`, `openanalysis-cli`), matching specification 1.0.0. The specification has its own history in [spec/CHANGELOG.md](spec/CHANGELOG.md). Tool and crate changes will be listed here from the first tagged release.
