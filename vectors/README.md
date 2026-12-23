# Timing vectors

Short click files that pin down where each decoder puts a known sample on the `gapless-v1` timeline (spec section 4).

Each vector is 2.0 s of silence with four click bursts (Hann-windowed 2 kHz sine, 129 samples, centred on the click) at 0.05, 0.5, 1.0 and 1.5 s. `expected.json` gives, per file, the click positions in sample frames on the spec timeline (`spec_click_samples`), the position in the source before encoding (`source_click_samples`), the spec length where the spec fixes one, and a tolerance (0-2 samples for lossless, 48 for lossy, under the PRD's 1 ms = 44 samples bar).

| File | What it tests |
| --- | --- |
| `click-44k.wav`, `click-44k.flac`, `click-44k.aiff` | no trimming |
| `click-lame-header.mp3` | MP3 with Xing/LAME tag (encoder delay 576) |
| `click-no-header.mp3` | same encoder, tag switched off: nothing signals the 576 delay |
| `click-xing-no-lame.mp3` | VBR MP3 whose Xing frame has no LAME extension (blanked): counts as no header |
| `click-lame-mixedcase.mp3` | LAME extension with encoder string `Lame3.101` and a valid tag CRC (as re-tagged files carry `Lame3.100`): trusted |
| `click-lame-badcrc.mp3` | LAME extension with a failing tag CRC but the `LAME` string: trusted |
| `click-lavc.mp3` | ffmpeg's MP3 muxer (encoder string `Lavc`) |
| `click-itunsmpb.mp3` | headerless stream with an iTunes-style `iTunSMPB` ID3v2 comment (priming 576) |
| `click-aac-editlist.m4a` | AAC-LC (ffmpeg), edit list, priming 1024 |
| `click-aac-itunsmpb.m4a` | same stream, edit list removed, `iTunSMPB` atom only |
| `click-aac-editlist-itunsmpb.m4a` | same stream, edit list (1024) kept plus an `iTunSMPB` claiming 2112: the edit list wins |
| `click-aac-apple.m4a` | AAC-LC from Apple's encoder (afconvert, macOS 26.2): `iTunSMPB` only, priming 2112 |
| `click-48k.opus` | Opus, pre-skip 312, 48 kHz |
| `click-tempo-change.flac` + `.oa.json` | a click on every beat of a two-marker grid (120 BPM for 6 beats, then 150 BPM in 3/4): the sidecar's grid, expanded by `openanalysis::grid::beats`, must land on every click |

For the headerless MP3 (and the Xing frame without the extension) the spec removes only the 529 decoder-delay samples, so the click is expected at source + 576 (the unsignalled encoder delay stays). `python3 vectors/generate.py [names...]` rewrites only the named files (all files with no names); `expected.json` is always rewritten.

## Tools

- `scripts/measure-decoders.py symphonia ffmpeg` and `OA_MAC_SSH='ssh ... user@mac' scripts/measure-decoders.py coreaudio` measure each decoder, merge into `measurements.json` and regenerate `RESULTS.md` (the table). CoreAudio is measured with `afconvert` and with `AVAudioFile`, in a temp directory on the Mac that is deleted afterwards.
- `cargo run -p openanalysis-vectors -- check vectors` (CI) decodes every vector with symphonia 0.5.5, gapless on, the way Hypnosis decodes, and compares with `expected.json`. Known symphonia deviations are recorded in `symphonia-known.json`; CI fails if a number changes in either direction, so an upgrade or a fix updates the record on purpose. It ends with a count line, for example `vectors: 16 files, 6 match the spec, 9 recorded symphonia deviations, 1 unsupported by symphonia, 0 failed`. The `GRID` line reports the tempo-change sidecar expanded onto its clicks.
- `generate.py` rebuilds the files (needs ffmpeg, lame, flac, opusenc).

## Results (measured Dec 22-23 2026)

Offset = where the decoder puts the click minus the spec position; positive = later. Detector precision is under 1 sample on lossless and about 0.3 on lossy. Full table with length offsets: `RESULTS.md`.

| Vector | symphonia 0.5.5 | ffmpeg 8.0.1 | CoreAudio (afconvert and AVAudioFile agree) |
| --- | --- | --- | --- |
| WAV, FLAC, AIFF, tempo-change FLAC | 0 | 0 | 0 |
| MP3, LAME header; MP3, `Lavc` | 0 | 0 | 0 |
| MP3, no header; MP3, Xing without LAME extension | +529 smp (+12.0 ms) | +529 | 0 |
| MP3, `Lame` string with valid CRC | +1105 smp (+25.1 ms) | +1105 | 0 |
| MP3, `LAME` string with failing CRC | +1105 | 0 | 0 |
| MP3, `iTunSMPB` in ID3 | +1105 | +1105 | 0 |
| AAC, edit list (priming 1024) | +1024 smp (+23.2 ms) | 0 | 0 |
| AAC, iTunSMPB only (priming 1024) | +1024 | 0 | 0 |
| AAC, edit list 1024 + iTunSMPB claiming 2112 | +1024 | -1088 (follows iTunSMPB) | 0 |
| AAC, Apple, iTunSMPB only (priming 2112) | +2112 smp (+47.9 ms) | 0 | 0 |
| Opus | no decoder | 0 | 0 |

Length (frames decoded minus spec length): symphonia leaves the end padding in on every AAC file (+1912, +2936); ffmpeg removes the start priming but leaves the end padding (+888, +824); CoreAudio is exact (0).

**Real files (P4 machine check, Dec 23, his library on a copy, 82 files):** symphonia minus CoreAudio, by cross-correlation at each seeded cue. Every M4A (9 Apple `iTunSMPB` 2112, one edit list 1600, one edit list 0) and every LAME MP3, FLAC and AIFF file was exactly at the offset this table predicts. Three classes were not: re-tagged MP3s whose LAME string reads `Lame3.100` (CoreAudio trusts them, symphonia does not: +1105), iTunes MP3s with an ID3 `iTunSMPB` (priming 528: +1057), and two files from one unidentified encoder with no tag where CoreAudio removed 673 samples more than the 529 (+1202 against both symphonia and ffmpeg; not explained, left open). On one more file symphonia dropped four undecodable leading frames (4,608 samples), which no signalling can predict.

## Decided in the P4 review

The spec text (section 4) now carries these rules; CoreAudio is the reference decoder because it matched every vector.

- **MP3:** trusted LAME extension (string `LAME`/`Lavf`/`Lavc`, or a valid tag CRC) → delay + 529; else ID3 `iTunSMPB` → priming + 529; else 529 only. A reader on symphonia or ffmpeg MUST compensate.
- **MP4:** priming read from the file; edit list wins over `iTunSMPB`; neither → nothing removed. `duration` from the signalled length, never the decoded length.
- **Opus:** pre-skip, confirmed by ffmpeg and CoreAudio; symphonia 0.5 cannot decode Opus.

## Boundary-offset table for Hypnosis

Hypnosis's clock is symphonia 0.5.5, gapless on. At the document boundary: `spec_time = hypnosis_time - offset / sample_rate`, and the reverse when reading; clamp at 0.

| File class | offset (samples, at the file's sample rate) |
| --- | --- |
| WAV, FLAC, AIFF | 0 |
| MP3 with a LAME extension symphonia trusts (`LAME` with a passing CRC, `Lavf`, `Lavc`) | 0 |
| MP3 with a LAME extension only the spec trusts (`Lame3.100` with a valid CRC, or `LAME` with a failing CRC) | the extension's encoder delay + 529 |
| MP3 with no trusted extension but an ID3 `iTunSMPB` | its priming + 529 |
| MP3 with neither | 529 (12.0 ms at 44.1 kHz) |
| M4A with an edit list | the edit list's first `media_time` |
| M4A without an edit list, with `iTunSMPB` | the priming field of `iTunSMPB` (2nd value, hex) |
| M4A with neither | 0 |
| Opus | not decodable in Hypnosis |

The AAC and iTunes-MP3 offsets depend on the file, so the adapter parses the edit list, `iTunSMPB` and the LAME extension itself; symphonia 0.5.5 exposes none of them.
