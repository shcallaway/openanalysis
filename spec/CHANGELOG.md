# Changelog

All notable changes to the specification. Format: [Keep a Changelog](https://keepachangelog.com/), versioning: see `VERSIONING.md`.

## 1.0.0

### Pre-release review (Dec 23 2026)

Gaps found while moving DJC onto the format, fixed before release. The version stays 1.0.0 because nothing was published; no field was removed or renamed.

- **Timeline (section 4), measured against 16 timing vectors** with symphonia, ffmpeg and CoreAudio (`vectors/RESULTS.md`; CoreAudio matches every vector):
  - MP3: the LAME extension is trusted when its encoder string begins with `LAME`, `Lavf` or `Lavc`, or its tag CRC is valid (re-tagged `Lame3.100` files). New: an ID3v2 `iTunSMPB` comment (iTunes MP3s) gives the priming when there is no trusted extension. Without either, only the 529 decoder-delay samples are removed (unchanged), and a Xing frame without the extension counts as no header. Metadata frames produce no samples; frames that fail to decode keep their length.
  - MP4: the priming is read from the file, never assumed; the edit list wins over `iTunSMPB`; with neither, nothing is removed.
  - New: `duration` comes from the file's signalled length, never a decoder's output length. Positions never go below 0: writers clamp cues and move grid markers forward by whole beats. A reader or writer on a decoder that differs from `gapless-v1` MUST convert.
- **Wanted tracks (sections 1, 3.2):** a track with no `audio`, `analysis` or `cues` (a wishlist entry with no file yet) may have an empty `identity`; the hash is required once a track has `audio`, `analysis` or `cues`. Wanted tracks never replace a track with `audio` and the same `id`. Backward compatible: every document that was valid still is. Corpus: still 8 valid examples (the library example now lists a wanted track) and 20 invalid (new `audio-without-hash`).
- **Identity (section 3):** `audio_sha256` for MP4 is the first audio track's samples in sample-table order (was "`mdat` payloads"), fragmented MP4 is not covered; MP3 starts at the first valid frame header after ID3v2 padding; AIFF hashes everything after the `SSND` header. `file_sha256` must be current or omitted. `id` is matched first; a UUID derived once from a hash and stored is a valid `id`; a hash matching several tracks is ambiguous. `chromaprint` is the compressed `fpcalc` string.
- **Tracks and combining (sections 1, 3):** `updated` means the data changed, not the file was written, and is kept on unchanged re-writes. Stub tracks in a library file never replace fuller tracks; combining is a file-level default that apps with finer history may refine.
- **Grid (section 5):** grids are equal when they produce the same beats; writers should anchor a single-marker grid on the first downbeat at or after 0; display BPM is defined over `[0, duration]` with ties to the earliest segment. Reference `grid::beats` and `grid::display_bpm` in the crate, and a tempo-change vector checked against a click on every beat.
- **New optional fields:** `analysis.tempo` `{bpm, source}` for a tempo without a grid; `metadata.track_total` and `disc_total`; `ext` on tag registry entries.
- **Clarified:** `"N"` key versus no key; a cue with a `role` may have a `slot`; no default cue colour; nothing covers the time before the first phrase; `date_added` is a timestamp (midnight UTC when only the date is known); full dates go in `release_date`; leading zeros in track numbers are formatting; `source` travels unchanged with a block through every tool.
- **Validator:** unique tag names, `track_number`/`disc_number` within their totals, `year` equal to the year of `release_date`, a warning for tags missing from the registry. Corpus: 8 valid and 19 invalid examples.

### First version

Renamed from opentrackid/opentrack before release: the format is now openanalysis (abbreviation `oa`), sidecar and library files use the `.oa.json` extension (was `.otid.json`, then `.ot.json`), and the crate and CLI are `openanalysis`. The canonical domain is `openanalysis.dev`, and schema `$id`s use it. The spec version stays 1.0.0 because nothing was published.

First version. Defines the document (sidecar and library layouts), track identity and the `audio_sha256` stream hash, the `gapless-v1` timeline, beat grid, cues and loops, key, energy, phrases, optional waveform overview, metadata, collections, provenance (`source`), reverse-DNS `ext` blocks, versioning rules and the validation rules beyond the schema. Ships with JSON Schemas (2020-12), a conformance corpus in `examples/` and a Rust reference validator.
