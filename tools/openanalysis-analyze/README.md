# openanalysis-analyze

Listens to audio files and writes [OpenAnalysis](https://github.com/shcallaway/openanalysis) documents: **tempo and beat grid, a preview waveform, a detail waveform file**, an optional experimental key, a Chromaprint fingerprint, and what the file's own tags say (title, artists, genres and so on, read only). One program, one job: audio in, OpenAnalysis files out.

It is an ecosystem tool, not part of the format. The spec, the reference library and the `openanalysis` program never analyse audio. Anyone can write another analyzer; every block this one writes says it came from `openanalysis-analyze` and which version.

## Use

```sh
openanalysis-analyze ~/Music/new-crate          # a sidecar next to each file: song.mp3.oa.json
openanalysis-analyze song.flac                  # one file
openanalysis-analyze ~/Music --library ~/music.oa.json   # one library file instead (read-only folders)
```

Reads MP3, FLAC, WAV, AIFF and MP4/M4A (AAC, ALAC). Audio files are only ever read. Sidecar mode also writes the detail waveform (OpenAnalysis 1.1: 4-band peak values, 150 points per second) as `<audio file name>.oa.waveform` next to the audio, referenced from the sidecar with its sha256 and the audio's `audio_sha256`; `--library` mode writes none.

| Option | |
| --- | --- |
| `--library FILE` | write one library file instead of a sidecar per audio file |
| `--report FILE` | per-file report as JSON: path, status (`written`, `unchanged`, `skipped`, `failed`) and the reason |
| `--jobs N` | worker threads (default: one per core) |
| `--key` | EXPERIMENTAL: also detect the musical key. Off by default: it agrees with Rekordbox on only a quarter of tracks (see QUALITY.md) |
| `--force` | analyse again even files already analysed by this version |

Exit code 0: nothing failed. 2: some files failed (decode errors are listed in the report). 1: bad arguments.

## What you can rely on

- **Incremental and resumable.** A file whose audio hash is the same as in its existing document, analysed by this version, is not decoded again. An interrupted run picks up where it stopped (library mode keeps a `.partial` file next to the library). Sidecars are written atomically.
- **File tags fill empty metadata.** The file's own tags (ID3v1/v2, Vorbis comments, MP4 atoms) are read, never written, into the spec's `metadata` fields, `identity.isrc` and `identity.musicbrainz_recording_id`: title, `artists[]`, `remixers[]`, album, album artist, `genres[]`, label, year and release date (a full date fills both), track and disc number and total (`3/12` fills both), comment, rating (1 to 5, unrated is absent) and the tag's BPM. Lists stay lists and are never split on commas. Anything without a spec field is dropped, not stored in `ext`. Only empty fields are filled; a value already in the document is never replaced. The spec has no per-field source on `metadata`, so the field names filled from tags are listed under `tags` in the analyzer's `ext` entry. Tags are read when a file is analysed; after re-tagging a file, run with `--force`.
- **Merge, never clobber.** An existing document keeps its track `id`, metadata, cues, `ext` and every analysis block that was not written by this program (a user's key, a locked grid, another app's tempo). Missing blocks are filled; blocks this program wrote earlier are refreshed. A track that did not change keeps its `updated`. An existing document that is not valid is reported and left alone.
- **Deterministic.** The output depends on the audio and the program's version only: same audio, same bytes, on any machine and any number of threads. Timestamps in `source.at` come from the clock; set `SOURCE_DATE_EPOCH` to pin them.
- **Spec timeline.** Times are on the spec's `gapless-v1` timeline: the decoder's start delay is removed and a length the file signals (MP4 edit list, `iTunSMPB`, LAME header) is honoured, so positions agree with what Rekordbox, Serato and Hypnosis read.
- **Ids.** A new track gets an id minted once (a UUID derived from its relative path and audio hash) and keeps it for good; renames and re-runs never change it.
- **Honest.** A tempo or grid is only written when the audio supports one; a file with no beat gets no grid, and a file with no tonal content gets no key. Keys are off unless you pass `--key`, and then they are experimental; a key written earlier stays when you run without it. Measured quality (against what, on which files) is in [QUALITY.md](QUALITY.md): on 2,270 tracks it agrees with Rekordbox's tempo (within 0.1 BPM) on 71% and on the beat grid's bar start on 74%, better than the Hypnosis analysis it was extracted from (67% and 71%). About a quarter of tracks differ from Rekordbox only by half or double time. Agreement with Rekordbox is not ground truth, and MP3 grid timing is unmeasured.

## As a library

`openanalysis_analyze::analyze_file` runs every detector over one decode and returns the measurements; `batch::run` is what the program calls. The crate also exposes the decoder and the start-offset table so an app's player and its analysis hear the same samples.

## Licence

Apache-2.0. Tempo and pitch detection are this crate's own code (a harmonic-sum tempo scorer, an FFT-based YIN); no GPL code is used.
