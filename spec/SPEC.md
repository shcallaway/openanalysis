# opentrackid specification 1.0.0

> An open format for DJ track analysis: beat grids, cues, key and more.

Status: 1.0.0 (private until publication is decided). Licence: CC BY 4.0.

The key words MUST, MUST NOT, REQUIRED, SHOULD, SHOULD NOT, RECOMMENDED, MAY and OPTIONAL are to be interpreted as described in RFC 2119 and RFC 8174 when, and only when, they appear in capitals.

The JSON Schemas in `schema/` are the machine-readable definition of the structure. Where this text and a schema disagree about structure, the schema wins and this text is in error. Rules the schema cannot express are in section 15 and are normative.

## 1. Document and container

1. An opentrackid document is a JSON text (RFC 8259) restricted by I-JSON (RFC 7493): UTF-8, no duplicate object keys, numbers within IEEE 754 double precision.
2. A document is an object with:
   - `format` (REQUIRED): the string `"opentrackid"`.
   - `version` (REQUIRED): `"MAJOR.MINOR"` of this specification, for example `"1.0"`. See `VERSIONING.md`.
   - `tracks` (REQUIRED): array of track objects (section 3); it MAY be empty in the library layout.
   - `generator`: `{name, version}` of the tool that wrote the document.
   - `created`: RFC 3339 timestamp.
   - `tags`: registry of `{name, color}` for tags used in `metadata.tags`.
   - `collections`: the collection tree (section 12).
   - `ext`: extension blocks (section 13).
   - `$schema`: a string; ignored by readers.
3. There are two layouts of the one document type:
   - **Sidecar:** exactly one track and no `collections`, stored next to the audio file as `<audio file name>.otid.json` (for example `Drop.mp3.otid.json`). Schema: `schema/track.schema.json`.
   - **Library:** any number of tracks and an optional collection tree, in any file whose name ends in `.otid.json`. Writers MAY gzip it (`.otid.json.gz`). Schema: `schema/library.schema.json`.
4. Every layout validates against `schema/document.schema.json`.
5. **Combining documents.** Readers key tracks by `id`. When two documents carry the same `id`, the track with the later `updated` timestamp wins. A track without `updated` loses against one that has it.
6. **Formatting.** Writers SHOULD pretty-print with a 2-space indent and the key order used in the examples so that diffs stay small. To hash a document, hash its RFC 8785 canonical form, never the raw bytes.
7. **Size.** About 2 KB per track without a waveform and about 6 KB with one.

## 2. Value types

- **Seconds:** a JSON number, 0 or greater, on the track's timeline (section 4).
- **Timestamp:** RFC 3339 date-time string.
- **UUID:** lowercase, hyphenated (RFC 9562). Writers SHOULD use version 7.
- **SHA-256:** 64 lowercase hexadecimal characters.
- **Colour:** sRGB as lowercase `#rrggbb` (CSS Color 4 hex). Core data has no palette indexes; a vendor palette index goes in `ext`. Readers snap colours to their own palette, for example by nearest colour.

## 3. Track

A track object has `id` and `identity` (REQUIRED) and optionally `updated`, `audio`, `metadata`, `analysis`, `cues` and `ext`.

If `analysis` or `cues` is present, `audio` MUST be present, because every position needs a named timeline.

### 3.1 `id`

A UUID minted once by the first writer and never changed. It identifies the **library entry**, not the audio, so that collections can point at it and re-imports update instead of duplicating. A hash MUST NOT be used as the `id`, because a re-encode or tag fix would orphan every reference.

### 3.2 `identity`

At least one of `audio_sha256` and `file_sha256` MUST be present. Other fields: `size_bytes`, `chromaprint` (`{version, fingerprint, duration}` in AcoustID's format), `isrc`, `musicbrainz_recording_id`, and `path_hints[]` (hints only).

- `audio_sha256` is the SHA-256 of the audio stream only, so tag edits do not change it. Per container:
  - MP3: bytes from the first MPEG frame after any ID3v2 tag up to, not including, any trailing ID3v1, APEv2 or Lyrics3 tag.
  - FLAC: bytes after the last metadata block.
  - WAV: the `data` chunk payload. AIFF: the `SSND` payload after its 8-byte header.
  - MP4/M4A: the `mdat` box payloads in file order.
  - Other containers: writers MUST omit `audio_sha256` and rely on `file_sha256`.
- `file_sha256` is the SHA-256 of the whole file as it was when the document was written.

**Matching rules for readers:**

1. Equal `audio_sha256` or `file_sha256`: the same audio. Apply everything.
2. A Chromaprint match with durations within 1 s: the same recording, possibly another encoding. Readers MUST NOT apply time positions silently. They MAY apply them after an alignment check or with the user's confirmation.
3. Equal ISRC or MusicBrainz id: the same song, possibly another master. Apply metadata only.
4. `path_hints` are only for finding candidate files and are never sufficient on their own.

## 4. Timeline

Every position is a number of **seconds** on the timeline named by `audio.timeline`. This version defines one value, `gapless-v1`. Readers MUST NOT apply positions from a timeline they do not know.

`audio` has `timeline` (REQUIRED) and optionally `container` (`mp3`, `flac`, `wav`, `aiff`, `mp4`, `ogg`, `other`), `sample_rate`, `channels` and `duration` (seconds, on the same timeline).

**`gapless-v1`:** t = 0 is the first sample that a gapless decoder outputs after removing the codec priming (encoder and decoder delay) that the file signals. Trailing padding is not counted in `duration`.

- MP3: remove the encoder delay from the LAME/Xing tag plus the standard decoder delay of 529 samples. With no LAME tag, remove only the 529 decoder-delay samples.
- AAC and ALAC in MP4: apply the edit list, or the `iTunSMPB` priming value when there is no edit list.
- Opus: apply the pre-skip from the header; `sample_rate` is 48000.
- FLAC, WAV, AIFF: no trimming.

Writers SHOULD round positions to 6 decimal places. Readers convert to sample frames as `round(t × sample_rate)`.

## 5. Beat grid: `analysis.grid`

`grid` = `{markers[], beats_per_bar, locked, source}`; `markers` is REQUIRED and has at least one entry.

- Each marker sits exactly on a beat. Marker `time` values MUST strictly increase.
- A non-final marker has `beats_to_next` (integer, 1 or more) and no `bpm`. Its segment's tempo is `60 × beats_to_next / (next.time − time)`.
- The final marker has `bpm` (greater than 0) and no `beats_to_next`.
- Before the first marker, readers extend the first segment's tempo backwards. After the last marker, readers use its `bpm`.
- `bar_beat` (integer, default 1) says which beat of its bar the marker is; 1 is the downbeat. A marker resets bar counting. `beats_per_bar` (default 4) is set on the grid, and a marker MAY override it to change meter from that point on.
- A constant-tempo track is one marker. A free-tempo track is a marker on every beat with `beats_to_next: 1`.
- `locked: true` means the user asked apps not to re-analyse the grid.
- Derived tempos MUST fall between 20 and 999 BPM.
- **Display BPM** is the tempo of the segment covering the most time. `metadata.bpm` is the file-tag value only and the grid wins over it.

## 6. Cues and loops: `cues[]`

Each entry is an object with `kind` `"cue"` or `"loop"`.

- `time` is REQUIRED. A loop also requires `end`, which MUST be greater than `time`.
- `slot`: an integer of 0 or more means a hot cue or hot loop on that pad (0 is the first pad). No slot means a memory cue or saved loop. Slots MUST be unique within a track (cues and loops share the pads). Apps with fewer pads remap; that is a reader concern.
- `role` (cues only): `"load"` (where the track is cued on load; at most one per track), `"fade_in"` or `"fade_out"`.
- `name`, `color`, `source` and `ext` are optional.
- Writers SHOULD sort by `time`, then `slot`.

## 7. Key: `analysis.key`

`value` is one of 24 canonical JAMS-style names, or `"N"` for no tonal centre. Writers MUST emit the canonical spelling in the table. Readers MUST accept any enharmonic spelling and the `maj`/`min` shorthand. One key per track.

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

`segments[]` = `{time, label}`, sorted with unique times. Each segment ends where the next starts; the last ends at `audio.duration`. Labels are lowercase (`^[a-z][a-z0-9_-]*$`) with an open vocabulary. Recommended: `intro`, `verse`, `chorus`, `bridge`, `build`, `drop`, `breakdown`, `outro`. Readers treat unknown labels as plain sections. Positions are times, not beat numbers, so phrases stay valid when the grid is re-edited.

## 10. Waveform overview: `analysis.waveform`

Optional. `{bins, bands, encoding, data, source}`.

- `bins`: RECOMMENDED 1024, evenly covering `[0, duration)`.
- `bands` MUST be `["low","mid","high"]`. Band edges are writer-defined (informative: about 200 Hz and 2 kHz).
- Each value is the peak absolute amplitude in that band and bin, as a linear byte, 0 to 255.
- `encoding` is `"base64-u8"`; `data` is the base64 (RFC 4648) of `bins × 3` bytes, interleaved bin by bin.
- It is a cache: readers MAY ignore it and regenerate.

## 11. Metadata: `metadata`

All optional: `title`, `artists[]`, `remixers[]`, `album`, `album_artist`, `genres[]`, `label`, `year`, `release_date` (RFC 3339 full-date), `track_number`, `disc_number`, `comment`, `rating` (1 to 5; absent means unrated, 0 is never used), `color`, `tags[]`, `date_added`, `play_count`, `bpm` (tag value only). Lists stay lists: writers MUST NOT join artists into one string.

## 12. Collections

`collections[]` is a tree of:

- `{type: "folder", id, name, children[]}`
- `{type: "playlist", id, name, tracks[]}`, where `tracks` is the ordered list of track ids (repeats allowed).

Every referenced track id MUST exist in the same document, and collection ids MUST be unique. Unordered crates are playlists whose order nobody uses; there is no separate type.

## 13. Provenance and extensions

**`source`** appears on every analysis block and optionally on cues: `{method, app, app_version, at}`. `method` is `"user"`, `"analyzer"`, `"tag"` (read from file tags) or `"import"` (copied from an app that did not say). A reader that re-analyses MUST NOT replace a `user` block or a `locked` grid without an explicit user action.

**`ext`** is allowed on the document, tracks, cues, loops and collections. Keys are reverse-DNS names of a domain the extension's owner controls (for example `com.example.myapp`); values are any JSON.

- A tool that rewrites a document MUST preserve `ext` entries it does not understand, value for value.
- On conflict, core data wins.
- A writer that changes a core block MAY drop its own `ext` entries that depend on that block.

## 14. Versioning

See `VERSIONING.md`. In short: readers MUST refuse an unknown major version; a newer minor only adds optional fields and enum values, which readers MUST ignore when unknown (and rewriting tools SHOULD keep).

## 15. Validation rules beyond the schema

A conforming validator checks all of these on top of the schema:

1. Grid: marker times strictly increase; every non-final marker has `beats_to_next` and the final marker has `bpm`; derived tempos are between 20 and 999 BPM.
2. Cues: loop `end` is greater than `time`; slots are unique; at most one `load` role.
3. Positions (grid markers, cues, loop ends, phrases) fall within `[0, audio.duration]` when `duration` is present.
4. Phrases: times strictly increase.
5. Waveform: the decoded byte length equals `bins × 3`.
6. Tracks: `id` values are unique within the document.
7. Collections: ids are unique; every playlist track reference resolves.
8. Layout: a sidecar has exactly one track and no collections.
9. Round trip: reading a document into a tool's model and writing it back MUST NOT lose or change any value, including every `ext` entry. The reference validator checks this for documents of a version it fully knows.

## 16. Reference implementation

`crates/opentrackid` (library) and `crates/opentrackid-cli` (`opentrackid validate <file...>`) implement this specification. `examples/` is the conformance corpus: every file in `examples/` MUST validate and every file in `examples/invalid/` MUST NOT.

## Appendix A. Borrowed standards

JSON (RFC 8259) and I-JSON (RFC 7493); JSON Schema 2020-12; RFC 2119 and 8174; SemVer; UUID (RFC 9562); RFC 3339; CSS Color 4 hex; base64 (RFC 4648); SHA-256; AcoustID Chromaprint; JAMS key notation; RFC 8785 canonical JSON.
