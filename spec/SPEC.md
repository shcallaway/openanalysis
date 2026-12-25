# OpenAnalysis specification 1.1.0

> An open format for DJ track analysis: beat grids, cues, key and more.

Status: 1.1.0. Adds the detail waveform (section 10a). Licence: CC BY 4.0.

The key words MUST, MUST NOT, REQUIRED, SHOULD, SHOULD NOT, RECOMMENDED, MAY and OPTIONAL are to be interpreted as described in RFC 2119 and RFC 8174 when, and only when, they appear in capitals.

The JSON Schemas in `schema/` are the machine-readable definition of the structure. Where this text and a schema disagree about structure, the schema wins and this text is in error. Rules the schema cannot express are in section 15 and are normative.

## 1. Document and container

1. An OpenAnalysis document is a JSON text (RFC 8259) restricted by I-JSON (RFC 7493): UTF-8, no duplicate object keys, numbers within IEEE 754 double precision.
2. A document is an object with:
   - `format` (REQUIRED): the string `"openanalysis"`.
   - `version` (REQUIRED): `"MAJOR.MINOR"` of this specification, for example `"1.0"`. See `VERSIONING.md`.
   - `tracks` (REQUIRED): array of track objects (section 3); it MAY be empty in the library layout.
   - `generator`: `{name, version}` of the tool that wrote the document.
   - `created`: RFC 3339 timestamp of when this document was written.
   - `tags`: registry of `{name, color, ext}` for tags used in `metadata.tags`. Names are unique and are the key that `metadata.tags` refers to; renaming a tag rewrites its references. An app's own tag id goes in the tag's `ext`.
   - `collections`: the collection tree (section 12).
   - `ext`: extension blocks (section 13).
   - `$schema`: a string; ignored by readers.
3. There are two layouts of the one document type:
   - **Sidecar:** exactly one track and no `collections`, stored next to the audio file as `<audio file name>.oa.json` (for example `Drop.mp3.oa.json`). Schema: `schema/track.schema.json`.
   - **Library:** any number of tracks and an optional collection tree, in any file whose name ends in `.oa.json`. Writers MAY gzip it (`.oa.json.gz`). Schema: `schema/library.schema.json`.
4. Every layout validates against `schema/document.schema.json`.
5. **Combining documents.** Readers key tracks by `id`. When two documents carry the same `id`, the track with the later `updated` timestamp wins as a whole. A track without `updated` loses against one that has it. A **stub track** (only `id`, `identity` and optionally `ext`) never replaces a fuller track with the same `id`, whatever its timestamps. This is a file-level default for readers with no better information; an app that keeps its own finer-grained history (for example per-field sync) MAY merge more finely.
6. **Library file over sidecars.** A library file MAY list a track as a stub so that its collections can reference it while the track's data lives in its sidecar. Readers combine the two by `id` (rule 5).
7. **Formatting.** Writers SHOULD pretty-print with a 2-space indent and the key order used in the examples so that diffs stay small. To hash a document, hash its RFC 8785 canonical form, never the raw bytes.
8. **Size.** About 2 KB per track without a waveform and about 6 KB with an overview (section 10). A detail waveform (section 10a) lives in its own file, so it adds only about 300 bytes to the document; the file itself is 600 bytes per second of audio (about 140 KB for a four-minute track).

## 2. Value types

- **Seconds:** a JSON number, 0 or greater, on the track's timeline (section 4).
- **Timestamp:** RFC 3339 date-time string. A writer that knows only the date writes `T00:00:00Z`.
- **UUID:** lowercase, hyphenated (RFC 9562). Writers SHOULD use version 7.
- **SHA-256:** 64 lowercase hexadecimal characters.
- **Colour:** sRGB as lowercase `#rrggbb` (CSS Color 4 hex). Core data has no palette indexes; a vendor palette index goes in `ext`. Readers snap colours to their own palette, for example by nearest colour.

## 3. Track

A track object has `id` and `identity` (REQUIRED) and optionally `updated`, `audio`, `metadata`, `analysis`, `cues` and `ext`.

`updated` is when the track's data last changed: any value in the track object, `ext` included. It is not when the file was written. A writer that writes a track again without changing it MUST keep its `updated` value, so that re-exporting is byte-stable and combining (section 1, item 5) keeps working.

If `analysis` or `cues` is present, `audio` MUST be present, because every position needs a named timeline.

### 3.1 `id`

A UUID minted once by the first writer and never changed. It identifies the **library entry**, not the audio, so that collections can point at it and re-imports update instead of duplicating. The `id` MUST NOT be re-derived from the audio or the file (a hash used as the `id`), because a re-encode or tag fix would orphan every reference. A UUID derived once from a hash (for example version 5) and then stored and kept is a minted `id`, not a hash.

Two library entries can hold the same audio (a duplicate file, or the same file with other tags), so the same `audio_sha256` can belong to several tracks. The `id` says which one a document means.

### 3.2 `identity`

At least one of `audio_sha256` and `file_sha256` MUST be present. Other fields: `size_bytes` (of the file when the document was written), `chromaprint`, `isrc`, `musicbrainz_recording_id`, and `path_hints[]` (hints only).

`chromaprint` is `{version, fingerprint, duration}` as `fpcalc` prints it and AcoustID accepts it: `fingerprint` is the compressed, URL-safe base64 string (not the raw integer array), `version` the Chromaprint algorithm number and `duration` whole seconds.

- `audio_sha256` is the SHA-256 of the audio stream only, so tag edits do not change it. Per container:
  - MP3: bytes from the first valid MPEG audio frame header after any ID3v2 tags (skipping padding between them) up to, not including, any trailing ID3v1, APEv2 or Lyrics3 tags. A Xing, Info or VBRI frame is the first frame and is included.
  - FLAC: bytes after the last metadata block.
  - WAV: the `data` chunk payload.
  - AIFF and AIFF-C: the `SSND` chunk payload after its 8-byte header (offset and block size), every remaining byte, whatever the `offset` field says.
  - MP4/M4A: the samples of the first audio track (`hdlr` type `soun`, in `trak` order), concatenated in sample-table order (`stsz`, `stsc`, `stco`/`co64`). Other tracks and any other bytes in `mdat` are not hashed. Fragmented MP4 (`moof`) is not covered: writers omit `audio_sha256` for it.
  - Other containers: writers MUST omit `audio_sha256` and rely on `file_sha256`.
- `file_sha256` is the SHA-256 of the whole file as it was when the document was written. A writer that rewrites a document after the file changed (its own tag edits included) MUST recompute `file_sha256` or omit it; a stale value would match nothing.

**Matching rules for readers,** in order:

1. Equal `id`: the same library entry. If the hashes also match, apply everything; if they differ, the file was re-encoded or replaced, so treat it like rule 3.
2. Equal `audio_sha256` or `file_sha256`: the same audio. Apply everything. If the hash matches more than one track in the reader's library, the match is ambiguous: readers MUST NOT pick one silently.
3. A Chromaprint match with durations within 1 s: the same recording, possibly another encoding. Readers MUST NOT apply time positions silently. They MAY apply them after an alignment check or with the user's confirmation.
4. Equal ISRC or MusicBrainz id: the same song, possibly another master. Apply metadata only.
5. `path_hints` are only for finding candidate files and are never sufficient on their own.

## 4. Timeline

Every position is a number of **seconds** on the timeline named by `audio.timeline`. This version defines one value, `gapless-v1`. Readers MUST NOT apply positions from a timeline they do not know.

`audio` has `timeline` (REQUIRED) and optionally `container` (`mp3`, `flac`, `wav`, `aiff`, `mp4`, `ogg`, `other`), `sample_rate`, `channels` and `duration` (seconds, on the same timeline).

**`gapless-v1`:** t = 0 is the first sample that a gapless decoder outputs after removing the codec priming (encoder delay and decoder delay) that the file signals. Trailing padding is not part of the timeline. Metadata frames (an MP3 Xing, Info or VBRI frame) produce no samples. A frame that fails to decode still occupies its full length on the timeline; a decoder that drops it moves every later position.

- **MP3.** The removed priming is the first that applies:
  1. A **trusted LAME extension** in the Xing/Info frame: its encoder delay plus the standard decoder delay of 529 samples; its padding field, less 529, is removed at the end. The extension (the 36 bytes after the Xing/Info fields) is trusted when its 9-byte encoder string begins with `LAME`, `Lavf` or `Lavc`, or when its tag CRC (CRC-16/ARC over the frame up to the CRC field) is valid. Re-taggers sometimes rewrite the string (for example `Lame3.100`) but keep a valid CRC.
  2. An **`iTunSMPB`** comment in the ID3v2 tag (as iTunes writes it): its priming value plus 529. Its valid-sample count is the length.
  3. Otherwise (no Xing/Info frame, a Xing frame without a trusted extension, or VBRI): **only the 529 decoder-delay samples.** The encoder delay is not signalled and is not removed.
- **AAC and ALAC in MP4.** The priming is encoder-specific (1024 samples from ffmpeg, 2112 from Apple's encoder) and is always read from the file, never assumed:
  1. With an **edit list** on the audio track: the `media_time` of its first non-empty entry is removed, and the entry's `segment_duration` (in the movie timescale) is the length. The edit list wins over `iTunSMPB` when both are present and disagree. Edit lists with more than one non-empty entry are not defined in this version.
  2. Else with **`iTunSMPB`**: its priming value is removed and its valid-sample count is the length.
  3. With neither: nothing is removed and the length is every decoded sample.
- **Opus:** apply the pre-skip from the header; `sample_rate` is 48000.
- **FLAC, WAV, AIFF** (and AIFF-C with uncompressed samples): no trimming.

**Decoders differ (informative, not a requirement).** Not every decoder outputs `gapless-v1`. The following is measured in `vectors/RESULTS.md` and is background only: CoreAudio (macOS 26.2) matched every vector; ffmpeg 8.0 does not remove the 529 samples on MP3 without a trusted LAME extension, ignores an MP3's `iTunSMPB`, and prefers `iTunSMPB` over an edit list; symphonia 0.5 (a pure-Rust decoder) trusts a LAME extension only when its string begins with `LAME`, `Lavf` or `Lavc` and (for `LAME`) its CRC passes, removes nothing otherwise, and applies neither an edit list nor `iTunSMPB`. Normative: a reader whose decoder differs from `gapless-v1` for a file MUST convert positions by the difference, read from the file's own signalling, before applying them, and a writer MUST convert before writing. For example, on an MP3 without a header symphonia and ffmpeg are 529 samples (12.0 ms at 44.1 kHz) late.

**`duration`** is the length of the timeline: the length the file signals (above), or, when it signals none, the decoded length after the start trimming. Readers and writers MUST NOT take it from a decoder's output length when the file signals a length: decoders that keep the end padding overshoot (by up to 2,936 samples on the AAC vectors).

**Before t = 0.** Times are never negative. A writer converting from a clock on which a position falls before 0 (inside the removed priming, so before any music) MUST clamp a cue or loop start to 0 and MUST move a grid marker forward by whole beats until it is at or after 0. The original value MAY be kept in `ext`.

Writers SHOULD round positions to 6 decimal places. Readers convert to sample frames as `round(t × sample_rate)`.

## 5. Beat grid: `analysis.grid`

`grid` = `{markers[], beats_per_bar, locked, source}`; `markers` is REQUIRED and has at least one entry.

- Each marker sits exactly on a beat. Marker `time` values MUST strictly increase.
- A non-final marker has `beats_to_next` (integer, 1 or more) and no `bpm`. Its segment's tempo is `60 × beats_to_next / (next.time − time)`.
- The final marker has `bpm` (greater than 0) and no `beats_to_next`.
- Before the first marker, readers extend the first segment's tempo backwards. After the last marker, readers use its `bpm`.
- `bar_beat` (integer, default 1) says which beat of its bar the marker is; 1 is the downbeat. A marker resets bar counting. `beats_per_bar` (default 4) is set on the grid, and a marker MAY override it to change meter from that point on.
- A constant-tempo track is one marker. A free-tempo track is a marker on every beat with `beats_to_next: 1`. A tempo change is a non-final marker whose `beats_to_next` reaches the next marker (`vectors/click-tempo-change.flac.oa.json` is a worked example, checked against a click on every beat).
- A grid is the beats it produces. Two grids that produce the same beat times and bar positions are equal, even if their first markers differ by whole beats. Writers SHOULD place a single-marker grid's marker on the first downbeat at or after t = 0 so that re-exports stay stable.
- `locked: true` means the user asked apps not to re-analyse the grid.
- Derived tempos MUST fall between 20 and 999 BPM.
- **Display BPM** is the tempo of the segment covering the most time within `[0, duration]`: the first segment reaches back to 0 and the final one runs to `duration` (with no `duration`, the final segment counts as zero length unless it is the only one). Ties go to the earliest segment. `grid::display_bpm` in the reference crate implements this, and `grid::beats` expands a grid into beats.

## 5a. Tempo without a grid: `analysis.tempo`

`tempo` = `{bpm, source}` is a track tempo known without beat positions: typed by the user, or detected or tagged with no anchor. `bpm` is between 20 and 999. Precedence for the track's tempo: the grid's display BPM, then `analysis.tempo`, then `metadata.bpm` (the file-tag value only).

## 6. Cues and loops: `cues[]`

Each entry is an object with `kind` `"cue"` or `"loop"`.

- `time` is REQUIRED. A loop also requires `end`, which MUST be greater than `time`.
- `slot`: an integer of 0 or more means a hot cue or hot loop on that pad (0 is the first pad). No slot means a memory cue or saved loop. Slots MUST be unique within a track (cues and loops share the pads). Apps with fewer pads remap; that is a reader concern.
- `role` (cues only): `"load"` (where the track is cued on load; at most one per track), `"fade_in"` or `"fade_out"`. A cue with a role MAY also have a `slot`: the pad and the role point are then the same cue.
- `name`, `color`, `source` and `ext` are optional. A cue without `color` shows in the reader's default colour; writers SHOULD omit a colour they did not get from the user or the source app rather than write their own default.
- Writers SHOULD sort by `time`, then `slot`.

## 7. Key: `analysis.key`

`value` is one of 24 canonical JAMS-style names, or `"N"` for no tonal centre. `"N"` is a result (the track was analysed and has no key, for example a drum track); no `key` block means unknown. Writers MUST emit the canonical spelling in the table. Readers MUST accept any enharmonic spelling and the `maj`/`min` shorthand. One key per track.

The Camelot and Open Key columns are display mappings only. "Camelot" is a Mixed In Key trademark and is never the canonical form.

```
1A  G#:minor  6m    1B  B:major   6d
2A  Eb:minor  7m    2B  F#:major  7d
3A  Bb:minor  8m    3B  Db:major  8d
4A  F:minor   9m    4B  Ab:major  9d
5A  C:minor   10m   5B  Eb:major  10d
6A  G:minor   11m   6B  Bb:major  11d
7A  D:minor   12m   7B  F:major   12d
8A  A:minor   1m    8B  C:major   1d
9A  E:minor   2m    9B  G:major   2d
10A B:minor   3m    10B D:major   3d
11A F#:minor  4m    11B A:major   4d
12A C#:minor  5m    12B E:major   5d
```

## 8. Energy: `analysis.energy`

`value` is a number from 0.0 to 1.0 on a scale the analyzer defines. Values are comparable only within one `source`. Apps that show 1 to 10 use `round(1 + 9 × value)`.

## 9. Phrases: `analysis.phrases`

`segments[]` = `{time, label}`, sorted with unique times. Each segment ends where the next starts; the last ends at `audio.duration`. Time before the first segment is not covered by any label: readers MUST NOT extend the first label backwards. A writer that knows the start is a section labels a segment at 0. Labels are lowercase (`^[a-z][a-z0-9_-]*$`) with an open vocabulary. Recommended: `intro`, `verse`, `chorus`, `bridge`, `build`, `drop`, `breakdown`, `outro`. Readers treat unknown labels as plain sections. Positions are times, not beat numbers, so phrases stay valid when the grid is re-edited.

## 10. Waveform overview: `analysis.waveform`

Optional. `{bins, bands, encoding, data, source}`.

- `bins`: RECOMMENDED 1024, evenly covering `[0, duration)`.
- `bands` MUST be `["low","mid","high"]`. Band edges are writer-defined (informative: about 200 Hz and 2 kHz).
- Each value is the peak absolute amplitude in that band and bin, as a linear byte, 0 to 255.
- `encoding` is `"base64-u8"`; `data` is the base64 (RFC 4648) of `bins × 3` bytes, interleaved bin by bin.
- It is a cache: readers MAY ignore it and regenerate.

## 10a. Detail waveform: `analysis.waveform_detail`

Optional; added in 1.1. The scrolling waveform a player draws around the playhead, at a fixed rate, stored in a separate binary file that the track points at. It is analysis output like a grid: whoever made it (an app's analyser, or an adapter copying an app's stored waveform) writes it, and readers that can analyse audio MAY ignore it and make their own. A document that contains it MUST declare version 1.1 or later.

`waveform_detail` = `{rate, points, bands, encoding, path, sha256, audio_sha256, source}`; all but `source` are REQUIRED.

- `rate` is the number of points per second of audio. It MUST be `150` in this version. Point `i` covers `[i / rate, (i + 1) / rate)` on the track's timeline (section 4); with `sample_rate` known, sample frame `n` belongs to point `floor(n × rate / sample_rate)`. The last point may be partial.
- `points` is the number of points: writers MUST write `ceil(duration × rate)` for the track's `audio.duration`.
- `bands` MUST be `["all","low","mid","high"]`. `all` is the unfiltered signal; `low`, `mid` and `high` are band-filtered. Band edges are writer-defined (informative, as in section 10: about 200 Hz and 2 kHz).
- **Value.** Each value is the peak absolute sample amplitude of that band within that point, taken over all audio channels, on a linear scale where 1.0 is full scale (for integer PCM, the sample divided by 2^(bits−1)): `min(255, round(min(1, peak) × 255))`. It is not RMS and not decibels. A point with no samples is 0.
- `encoding` MUST be `"u8"`: the file is exactly `points × 4` bytes, with no header and no compression, interleaved point by point in `bands` order (`all`, `low`, `mid`, `high` of point 0, then of point 1, and so on).
- `path` locates the file: a relative path with `/` separators, resolved against the directory that holds the document (for a gzipped document, the directory of the `.gz` file). It MUST NOT be absolute (no leading `/`, no drive letter), contain `\` or NUL, or have empty or `.` segments; `..` is allowed. It is UTF-8 text, not a URL: no percent-encoding. Writers SHOULD name the file `<audio file name>.oa.waveform` next to the audio file, so that it sits beside the sidecar (`Drop.mp3.oa.waveform` next to `Drop.mp3.oa.json`).
- `sha256` is the SHA-256 of the file. It, not `path`, says which bytes the block means.
- `audio_sha256` is the `identity.audio_sha256` of the audio the waveform was made from. The waveform is valid only while it equals the track's current `identity.audio_sha256`; after the audio changes, a reader MUST NOT use it. A track whose identity has no `audio_sha256` (other containers, section 3.2) cannot carry a detail waveform in this version.

Readers and tools:

- A reader that cannot read the file, or finds its length or SHA-256 wrong, MUST treat the track as having no detail waveform and keep the rest of the track.
- `path` is a locator, not data. A tool that writes the track into a document in another directory either keeps the file at the same relative position or rewrites `path` so that it reaches the same bytes (same `sha256`); that rewrite does not count as a change for `updated`. A tool that cannot keep the file reachable drops the block.
- In the library-over-sidecars arrangement (section 1, item 6) the block lives in the sidecar.
- Tools that convert to and from apps translate stored waveforms; they never compute one from audio.

Rationale (informative):

- **150 points per second** is the rate of Rekordbox's detail waveform (one point per half-frame of 75 frames per second), the strictest consumer: CDJs scroll it, so no resampling is needed. A finer rate would cost more bytes for no visible gain. `rate` is a field so a later minor version can add values.
- **Four values.** Heights come from the whole signal and colours from the bands, and the unfiltered peak cannot be rebuilt exactly from three band peaks, so `all` is stored.
- **Peak, linear.** The same measure as the overview (section 10), so there is one definition. RMS and decibels are display choices a renderer can apply.
- **No header, no compression.** Rate, count and band order are in the JSON; a header would repeat them. Compressed bytes differ between zlib versions and levels, so two correct writers would produce different `sha256`s. A later minor version can add an `encoding` value.
- **Next to the audio, and tied to the audio.** Two entries holding the same audio can share one file, and a re-encode is detected through `audio_sha256`. The file is not inline because a library of thousands of tracks would then grow by hundreds of megabytes of JSON.

## 11. Metadata: `metadata`

All optional: `title`, `artists[]`, `remixers[]`, `album`, `album_artist`, `genres[]`, `label`, `year`, `release_date` (RFC 3339 full-date), `track_number`, `track_total`, `disc_number`, `disc_total`, `comment`, `rating` (1 to 5; absent means unrated, 0 is never used), `color`, `tags[]`, `date_added` (timestamp), `play_count`, `bpm` (tag value only; see 5a). Lists stay lists: writers MUST NOT join artists into one string.

- A full date from a tag (for example `2024-06-07`) goes in `release_date`, and `year` then equals its year. A year and month alone keep only `year`.
- `3/12` is `track_number: 3, track_total: 12`. Leading zeros (`05`) are formatting, not data; an app that must reproduce the exact tag text keeps it in `ext`.

## 12. Collections

`collections[]` is a tree of:

- `{type: "folder", id, name, children[]}`
- `{type: "playlist", id, name, tracks[]}`, where `tracks` is the ordered list of track ids (repeats allowed).

Every referenced track id MUST exist in the same document, and collection ids MUST be unique. Unordered crates are playlists whose order nobody uses; there is no separate type.

## 13. Provenance and extensions

**`source`** appears on every analysis block and optionally on cues: `{method, app, app_version, at}`. `method` is `"user"`, `"analyzer"`, `"tag"` (read from file tags) or `"import"` (copied from an app that did not say where it came from). A reader that re-analyses MUST NOT replace a `user` block or a `locked` grid without an explicit user action.

- Provenance travels with the values. Reading an OpenAnalysis document is not an import in this sense: a block keeps its `source` through any number of tools. A tool that writes a block back unchanged MUST write its `source` unchanged (including its absence), and a tool that changes a block's values sets its own `source`.
- A reader that stores a block where its own model cannot record the origin (for example an analyzer grid held in a user-override slot) MUST still write the original `source` back, for example by keeping the document it read.

**`ext`** is allowed on the document, tracks, cues, loops and collections. Keys are reverse-DNS names of a domain the extension's owner controls (for example `com.example.myapp`); values are any JSON.

- A tool that rewrites a document MUST preserve `ext` entries it does not understand, value for value.
- On conflict, core data wins.
- A writer that changes a core block MAY drop its own `ext` entries that depend on that block.

## 14. Versioning

See `VERSIONING.md`. In short: readers MUST refuse an unknown major version; a newer minor only adds optional fields and enum values, which readers MUST ignore when unknown (and rewriting tools SHOULD keep).

## 15. Validation rules beyond the schema

A conforming validator checks all of these on top of the schema:

1. Grid: marker times strictly increase; every non-final marker has `beats_to_next` and the final marker has `bpm`; derived tempos are between 20 and 999 BPM. (`analysis.tempo.bpm` has the same range, in the schema.)
2. Cues: loop `end` is greater than `time`; slots are unique; at most one `load` role.
3. Positions (grid markers, cues, loop ends, phrases) fall within `[0, audio.duration]` when `duration` is present.
4. Phrases: times strictly increase.
5. Waveform: the decoded byte length equals `bins × 3`.
6. Tracks: `id` values are unique within the document.
7. Collections: ids are unique; every playlist track reference resolves.
8. Layout: a sidecar has exactly one track and no collections.
9. Tags: registry names are unique. A `metadata.tags` name missing from a document's registry is a warning.
10. Metadata: `track_number` is at most `track_total`, `disc_number` at most `disc_total`, and `year` equals the year of `release_date` when both are present.
11. Round trip: reading a document into a tool's model and writing it back MUST NOT lose or change any value, including every `ext` entry. The reference validator checks this for documents of a version it fully knows.
12. Detail waveform: the document's version is 1.1 or later; `points` is within 1 of `ceil(duration × rate)` when `audio.duration` is present (the tolerance absorbs floating-point rounding; writers still write the exact value); `path` has the form section 10a requires; the track's identity has an `audio_sha256`.
13. Detail waveform: an `audio_sha256` that differs from the track's `identity.audio_sha256` is a warning (a stale waveform that readers ignore), not an error.
14. Detail waveform file, when the validator reads the document from disk: the file exists, is `points × 4` bytes long and matches `sha256`. A missing or mismatched file is a warning, because a document can travel without its waveform files; readers then treat the waveform as absent.

## 16. Reference implementation

`crates/openanalysis` (library: types, validator, `validate_file` for rule 14, `hash::audio_sha256`, `grid::beats`, `grid::display_bpm`) implements this specification, and the `openanalysis validate` and `openanalysis hash` commands expose it. `vectors/` holds the timing vectors: short click files whose click positions on the `gapless-v1` timeline are known, with every decoder's measured difference, and `click-44k.flac.oa.json` with its `.oa.waveform` file, a worked detail waveform (section 10a). `examples/` is the conformance corpus: every file in `examples/` MUST validate and every file in `examples/invalid/` MUST NOT.

## Appendix A. Borrowed standards

JSON (RFC 8259) and I-JSON (RFC 7493); JSON Schema 2020-12; RFC 2119 and 8174; SemVer; UUID (RFC 9562); RFC 3339; CSS Color 4 hex; base64 (RFC 4648); SHA-256; AcoustID Chromaprint; JAMS key notation; RFC 8785 canonical JSON.
