# Timing vectors

Short click files that pin down where each decoder puts a known sample on the `gapless-v1` timeline (spec section 4).

Each vector is 2.0 s of silence with four click bursts (Hann-windowed 2 kHz sine, 129 samples, centred on the click) at 0.05, 0.5, 1.0 and 1.5 s. `expected.json` gives, per file, the click positions in sample frames on the spec timeline (`spec_click_samples`), the position in the source before encoding (`source_click_samples`), the spec length where the spec fixes one, and a tolerance (0-2 samples for lossless, 48 for lossy, under the PRD's 1 ms = 44 samples bar).

| File | What it tests |
| --- | --- |
| `click-44k.wav`, `click-44k.flac` | no trimming |
| `click-lame-header.mp3` | MP3 with Xing/LAME tag (encoder delay 576) |
| `click-no-header.mp3` | same encoder, tag switched off: nothing signals the 576 delay |
| `click-aac-editlist.m4a` | AAC-LC (ffmpeg), edit list, priming 1024 |
| `click-aac-itunsmpb.m4a` | same stream, edit list removed, `iTunSMPB` atom only |
| `click-aac-apple.m4a` | AAC-LC from Apple's encoder (afconvert, macOS 26.2): `iTunSMPB` only, priming 2112 |
| `click-48k.opus` | Opus, pre-skip 312, 48 kHz |

For the headerless MP3 the spec says to remove only the 529 decoder-delay samples, so the click is expected at source + 576 (the unsignalled encoder delay stays).

## Tools

- `scripts/measure-decoders.py symphonia ffmpeg` and `OA_MAC_SSH='ssh ... user@mac' scripts/measure-decoders.py coreaudio` measure each decoder, merge into `measurements.json` and regenerate `RESULTS.md` (the table). CoreAudio is measured with `afconvert` and with `AVAudioFile`, in a temp directory on the Mac that is deleted afterwards.
- `cargo run -p openanalysis-vectors -- check vectors` (CI) decodes every vector with symphonia 0.5.5, gapless on, the way DJC decodes, and compares with `expected.json`. Known symphonia deviations are recorded in `symphonia-known.json`; CI fails if a number changes in either direction, so an upgrade or a fix updates the record on purpose. It ends with a count line, for example `vectors: 8 files, 3 match the spec, 4 recorded symphonia deviations, 1 unsupported by symphonia, 0 failed`.
- `generate.py` rebuilds the files (needs ffmpeg, lame, flac, opusenc).

## Results (measured Dec 22 2026)

Offset = where the decoder puts the click minus the spec position; positive = later. Detector precision is under 1 sample on lossless and about 0.3 on lossy. Full table with length offsets: `RESULTS.md`.

| Vector | symphonia 0.5.5 | ffmpeg 8.0.1 | CoreAudio (afconvert and AVAudioFile agree) |
| --- | --- | --- | --- |
| WAV, FLAC | 0 | 0 | 0 |
| MP3, LAME header | 0 | 0 | 0 |
| MP3, no header | +529 smp (+12.0 ms) | +529 smp (+12.0 ms) | 0 |
| AAC, edit list (priming 1024) | +1024 smp (+23.2 ms) | 0 | 0 |
| AAC, iTunSMPB only (priming 1024) | +1024 smp (+23.2 ms) | 0 | 0 |
| AAC, Apple, iTunSMPB only (priming 2112) | +2112 smp (+47.9 ms) | 0 | 0 |
| Opus | no decoder | 0 | 0 |

Length (frames decoded minus spec length): symphonia leaves the end padding in on every AAC file (+1912, +2936); ffmpeg removes the start priming but leaves the end padding (+888, +824); CoreAudio is exact (0).

## Proposal for the P4 spec review (not normative; SPEC.md is unchanged)

**MP3 without a header.** Keep "remove only the 529 decoder-delay samples", and say why and what readers must do: CoreAudio matches it, while symphonia and ffmpeg output the raw decode, so a reader on those decoders MUST subtract 529 samples to land on the spec timeline. Suggested wording: "With no LAME or Xing tag, remove only the 529 decoder-delay samples. The encoder delay is not signalled and is not removed. A decoder that does not remove the 529 samples (symphonia, ffmpeg) is off by 529 samples (12 ms at 44.1 kHz), and a reader using one MUST compensate." The other option, defining the headerless case as "trim nothing", matches two decoders but not the platform one, and would shift every cue made against CoreAudio.

**AAC and ALAC in MP4.** The current text is confirmed by CoreAudio on both signalling methods. Suggested additions: (1) the priming is encoder-specific (1024 from ffmpeg, 2112 from Apple), so it is always read from the file, never assumed; (2) "if neither an edit list nor `iTunSMPB` is present, remove nothing"; (3) `duration` is the edit-list length, or the `iTunSMPB` valid-sample count, so readers must not take it from a decoder's output length (ffmpeg and symphonia keep the end padding); (4) edit list wins when both are present (untested here; add a vector with both before the review closes).

**Opus.** The pre-skip rule is confirmed by ffmpeg and CoreAudio. symphonia 0.5 cannot decode Opus, so DJC cannot read Opus files at all today.

## Boundary-offset table for DJC (P2)

DJC's clock is symphonia 0.5.5, gapless on. At the document boundary: `spec_time = djc_time - offset / sample_rate`, and the reverse when reading; clamp at 0.

| File class | offset (samples, at the file's sample rate) |
| --- | --- |
| WAV, FLAC, AIFF (AIFF not in the vectors; no codec delay) | 0 |
| MP3 with LAME/Xing tag | 0 |
| MP3 without tag | 529 (12.0 ms at 44.1 kHz) |
| M4A with an edit list | the priming the edit list removes (first `elst` entry's `media_time`, converted to the file's sample rate) |
| M4A without an edit list, with `iTunSMPB` | the priming field of `iTunSMPB` (2nd value, hex) |
| M4A with neither | 0 |
| Opus | not decodable in DJC |

The AAC offset depends on the file, so the adapter has to parse the edit list or `iTunSMPB` itself; symphonia 0.5.5 does not expose either.
