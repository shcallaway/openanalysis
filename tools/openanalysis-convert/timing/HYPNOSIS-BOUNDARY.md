# Boundary offsets for a symphonia-clocked app (Hypnosis)

Moved from `vectors/README.md`: this is one app's mapping, not protocol.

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
