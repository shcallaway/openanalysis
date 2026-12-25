# openanalysis-waveform

Audio decoding and Pioneer waveform data for the [OpenAnalysis](https://github.com/shcallaway/openanalysis) converters.

- `decode`: reads an audio file (MP3, FLAC, WAV, AIFF, MP4/AAC/ALAC) into mono `f32` samples, or streams it in chunks.
- `compute_waveforms`: the five waveform variants a Rekordbox USB stick needs (`PWAV`, `PWV2`, `PWV3`, `PWV4`, `PWV5`). Deterministic.

An ecosystem tool: it is not part of the protocol or the reference library. Apache-2.0.
