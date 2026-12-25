# Proposal: detail waveforms in the format (spec 1.1)

Status: **proposed, not decided.** This note explains the 1.1 draft in `spec/SPEC.md` section 10a. It is informative; the spec text is normative.

## Summary

Store the scrolling ("detail") waveform as part of OpenAnalysis, the same way grids and cues are stored: as analysis output that something else produced. The format still computes nothing. Concretely:

- **What:** 150 points per second, four values per point (`all`, `low`, `mid`, `high`), each the peak amplitude in that band on a linear 0-255 scale.
- **Where:** a small binary file next to the document (`Drop.mp3.oa.waveform` beside `Drop.mp3.oa.json`), exactly `points × 4` bytes, no header. The track points at it with a relative `path`, its `sha256`, and the `audio_sha256` of the audio it was made from.
- **Compatibility:** optional, additive, minor version 1.1. A 1.0 reader ignores the block. The 1024-bin overview of 1.0 (section 10) is unchanged and stays inline.

## Why

A USB stick for CDJs needs waveforms, and the format had no place to carry one, so the stick writer had to either compute waveforms from audio (analysis inside a translation tool) or receive app-specific bytes from the caller. With a stored detail waveform, an app analyses once, writes the result into its OpenAnalysis files, and every converter translates it like any other block. 1.0 left detail waveforms out because "every app regenerates them"; the revive trigger was a reader with no audio analysis, and a stick writer is exactly that.

## 1. Representation

### What each app stores

| App | Stored waveform | Shape | Notes |
| --- | --- | --- | --- |
| Rekordbox (ANLZ files on USB and in its library) | PWAV, PWV2 (in `.DAT`) | 400 and 100 columns per track | 5-bit height + 3-bit whiteness; 4-bit height |
| | PWV3 (`.EXT`) | 150 per second | 5-bit height + 3-bit whiteness |
| | PWV4 (`.EXT`) | 1200 columns × 6 bytes | colour preview; byte meaning partly unknown |
| | PWV5 (`.EXT`) | 150 per second × 2 bytes | 3-bit red, green, blue + 5-bit height |
| | PWV6 (`.2EX`) | 1200 columns × 3 bytes | 3-band preview: mid, high, low heights |
| | PWV7 (`.2EX`) | 150 per second × 3 bytes | 3-band detail: mid, high, low heights, non-linear scale |
| Serato | `Serato Overview` tag inside the audio file | 240 columns × 16 bytes | overview only, meaning partly undocumented; no detail waveform is stored, Serato draws it from audio |
| Traktor | its own cache folder, not `collection.nml` | undocumented | Traktor rebuilds it from audio |
| VirtualDJ | its own cache folder, not `database.xml` | undocumented | VirtualDJ rebuilds it from audio |
| Mixxx | compressed protobuf files in its analysis folder, listed in the `track_analysis` table | 441 per second per channel (stereo); summary 1920 points | four signals `all`, `low`, `mid`, `high`, unsigned bytes, peak per band, 4th-order Bessel filters at 600 Hz and 4 kHz |

Sources: Deep Symmetry's ANLZ analysis (crate-digger `anlz.adoc`), Mixxx `src/proto/waveform.proto`, `src/analyzer/analyzerwaveform.*`, `src/library/dao/analysisdao.cpp`, and the serato-tags notes.

### Chosen: 150 points per second, `all`/`low`/`mid`/`high`, peak, linear u8, mono

- **150 per second** is Rekordbox's detail rate (one point per half-frame of 75 frames per second), the strictest target: CDJs scroll it. Writing PWV3/PWV5/PWV7 then needs no resampling. Mixxx's 441 per second is finer, but storing it would cost about 3× the bytes for a reader that draws at most a few hundred points per second on screen. `rate` is a field fixed to `150`, so a later minor can add a value without breaking anyone.
- **Four values.** Players draw height from the whole signal and colour from bands; Rekordbox's heights and Mixxx's `all` signal both need the unfiltered peak, which cannot be rebuilt exactly from three band peaks. So the full band is stored as a fourth band, `all`.
- **Peak, linear.** The 1.0 overview already defines its bands as peak absolute amplitude on a linear byte; the detail uses the same measure so there is one definition. Mixxx stores peaks; Rekordbox heights are linear pixel heights. Decibels and RMS are display choices a renderer can apply.
- **Band edges writer-defined** (informative 200 Hz / 2 kHz, as in 1.0). Apps disagree (Mixxx 600 Hz / 4 kHz) and the visual result is close; a field recording the edges was considered and cut, because no consumer would act on it.
- **Mono.** Only Mixxx draws channels separately; the peak is taken over all channels.

### How it converts down, and what comes out approximate

- **Rekordbox, write (rekordbox-usb):** PWV3, PWV5 and PWV7 come point for point from the stored detail (same rate). PWAV, PWV2, PWV4 and PWV6 are made by taking the maximum over the points in each column. **Approximate:** every section's values. Heights lose precision (5 or 4 bits), whiteness and PWV5 colour are a mapping from band levels that Rekordbox does not document, and PWV7's scale curve is not known exactly. Positions are exact on WAV, FLAC and AIFF. On MP3 and AAC, Rekordbox's time zero differs from `gapless-v1` (the same offset the adapter applies to cues, still UNMEASURED for some encoders), and a shift by a fraction of a point moves values by up to half a point (3.3 ms).
- **Rekordbox, read:** bands from PWV7, `all` from the PWV5 (or PWV3) height, scaled to 0-255, `source.method: "import"`. **Approximate** for the same reasons; the loss report says so, and an app importing it should not prefer it over its own analysis.
- **Mixxx, read and write:** read by taking the maximum over the Mixxx points inside each 1/150 s (peaks of peaks, so values are exact up to point boundaries) and the maximum over the two channels; write by repeating each point across 441 per second. **Approximate:** band edges differ, stereo is collapsed, the written waveform is blockier than Mixxx's own, and Mixxx may re-analyse anyway if it does not accept the stored analysis version.
- **Serato, Traktor, VirtualDJ:** nothing to read or write. Their interchange files have no waveform slot and they rebuild waveforms from audio. Converters list "waveform not carried" in the loss report.
- **Rekordbox XML:** no waveform slot either; same loss-report line.

## 2. Storage

Measured on the author's library (a read-only copy of the library app's database, Dec 24 2026): 2,709 analysed audio files, 177.3 hours, average 3 min 56 s.

| Option | Size for that library |
| --- | --- |
| Detail as chosen (4 bytes × 150 per second) | **383 MB** total, about 141 KB per track (95,726,737 points, counted from the app's existing 150-per-second waveform cache) |
| Same, three bands only | 287 MB |
| Same, every one of 3,456 library entries with its own copy (duplicates not shared) | 497 MB |
| Detail inline in the JSON as base64 | about 510 MB of JSON in one library file |
| The app's current cache of Rekordbox-packed waveforms (all five sections it writes) | 308 MB |
| 1.0 overview, inline | about 11 MB |

- **Chosen: one binary file per track, referenced from the track.** The JSON stays small (about 300 bytes per track for the reference) and byte-stable; the waveform file is fixed by its data and pinned by `sha256`.
- **Next to the audio.** `<audio file name>.oa.waveform` sits beside the sidecar, so an app that keeps sidecars next to its audio files gets the waveform in the same place. `path` is relative to the document, so a library file elsewhere can point at the same file with `../`, and an app that prefers a separate folder (even one keyed by hash) can use one.
- **No header.** Rate, point count and band order are in the JSON; a header would hold the same facts a second time, where they could disagree.
- **No compression in 1.1.** zlib on the closest existing data (Rekordbox-packed detail from the same library) gives 0.71 for one-byte points and 0.42 for two-byte points. But compressed bytes differ between zlib versions and levels, which would make `sha256` differ between two correct writers. If size matters later, a new `encoding` value (for example zstd at a fixed level) is a minor addition. For scale: the whole detail set is about 1% of the library's audio.

## 3. Identity and validity

- `audio_sha256` in the block names the audio the waveform was made from. It is valid only while it equals the track's current `identity.audio_sha256`; after a re-encode or replacement, readers ignore it and the validator warns. Tag edits do not change `audio_sha256`, so they do not invalidate the waveform.
- `sha256` pins the waveform file to the block; a swapped or truncated file is detected.
- The waveform follows the audio, not the library entry: two entries holding the same audio can share one file.
- A track without `audio_sha256` (containers section 3.2 does not cover) cannot carry a detail waveform in 1.1. Revisit when `audio_sha256` covers Ogg.

## 4. Versioning and validator rules

- Additive and optional: spec 1.1, schema `$id`s under `/schema/1.1/`. Every 1.0 document stays valid. A document with the block must say `"version": "1.1"`.
- 1.0 readers: the reference 1.0 validator reports the block as an unknown field from a newer minor (warning) and passes; readers ignore it; rewriting tools keep it, and if they move the document without the file, readers treat the waveform as absent.
- **Errors (section 15 rule 12):** version below 1.1; `points` more than 1 away from `ceil(duration × 150)`; a malformed `path`; a track with no `audio_sha256`.
- **Warnings (rules 13, 14):** a stale `audio_sha256`; a missing file, wrong length or wrong `sha256` when validating a file on disk. Warnings, not errors, because a document can travel without its waveform files and one bad cache file must not reject a whole library.
- Reference library: `WaveformDetail` in the model, the rules in `semantic.rs`, and `validate_file`, which the CLI uses so `openanalysis validate Drop.mp3.oa.json` also checks the waveform file.

## 5. Producers and consumers

- **Producers:** apps with an analyser (the author's library app first: it already computes peak and three bands per column, then packs them into Rekordbox sections; it would store the unpacked four bands instead and let the converter pack them), and adapters reading stored waveforms (rekordbox-usb read, Mixxx read).
- **Consumers:** the rekordbox-usb writer (all seven Rekordbox sections from the stored detail; with no detail it writes no waveform sections, as today), a Mixxx writer later, and any viewer.
- **The OpenAnalysis tools never compute a waveform from audio.** A waveform-computing crate in the tools layer becomes unnecessary once this lands: computing belongs to apps.
- **Adapters that gain read/write when this lands:** rekordbox-usb (read and write) and Mixxx (read and write of its analysis files, when asked). Rekordbox XML, Traktor, Serato and VirtualDJ gain nothing; their loss reports name the dropped waveform.

## Rejected alternatives

- **Inline base64 detail:** about 510 MB of JSON for this library; library files stop being small and diffable.
- **Rekordbox's packed sections as the stored form:** vendor-specific, 3-5-bit values, colours rather than band levels; other apps would have to decode Rekordbox's choices.
- **Mixxx's layout (441 per second, stereo, protobuf, zlib):** about 6× the bytes, needs protobuf, and its compressed bytes are not reproducible.
- **A self-describing header in the file:** duplicates the JSON's facts.
- **Variable rate:** every consumer would have to resample; one fixed rate keeps conversion to CDJs exact in time.
- **RMS or decibel values:** see Representation; the 1.0 overview's peak/linear choice keeps one definition.
- **Recording band edges in the document:** no consumer would act on it.
- **Tying the waveform to the library entry (`id`) instead of the audio:** duplicates could not share a file, and re-encodes would not be detected.

## Open decisions

1. Add detail waveforms to the format as 1.1 (this proposal), or keep them out.
2. Band values: peak (proposed; matches the 1.0 overview and Mixxx) or RMS (smoother look; what some analysers compute today).
3. Compression: none in 1.1 (proposed), or a fixed zstd encoding now.
4. Crate release: adding a field to the public `Analysis` struct breaks Rust callers that build it without `..Default::default()`. Proposed: publish the crates as a new major version when this lands; the spec stays 1.1.
