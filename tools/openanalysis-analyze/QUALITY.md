# Quality

Measured on 2,710 real tracks (2,575 MP3, the rest WAV, FLAC, AIFF and M4A) on an Apple-silicon
MacBook, scored against Rekordbox's own analysis in a collection export, and against the values
the Hypnosis app holds today (its aubio-based analyzer). Method: `scripts/measure-analyzer.py`.
Rekordbox is a reference, not ground truth: these numbers are agreement.

**Status: release bar MET.** The bar (Sherwood's decision, Dec 24, replacing the first plan's
absolute targets): no worse than the app's current analysis on every metric. The analyzer is
better on every metric. The first plan's absolute targets (the "Bar" column below, kept for
the record) are not reached by any tool measured against Rekordbox, the app included, and are
not the bar. Musical key is off by default (`--key`, experimental) because only a quarter of
its answers agree with Rekordbox.

## Speed and safety (measured)
- 2,710 files in 112 s and 117 s (two runs, release build, parallel). About 24 files per second.
- Two runs write byte-identical output. Audio hashes before and after are identical.
- 2,710 of 2,710 decodable files got a document; `openanalysis validate` passes. Grid on 99.6%,
  key on 100%, waveform on 100%, Chromaprint on 99.5%.

## Scores (tracks in his playlists with a constant Rekordbox grid; 2,270 tracks)
| Metric | First plan's target (not the bar) | Analyzer | Hypnosis today (the bar) |
|---|---|---|---|
| BPM within 0.1 of Rekordbox | 95% | 70.7% | 66.9% |
| BPM correct up to a musical ratio | 97% | 97.1% | 92.2% |
| Median beat offset <= 10 ms (lossless only) | 90% | 64.3% | 58.0% |
| Downbeat matches Rekordbox | 85% | 73.5% | 71.4% |
| Key exact | 60% | 25.0% | 14.4% |
| Key MIREX score | 0.70 | 0.349 | 0.215 |

Lossless only (120 tracks): BPM 62.5%, downbeat 60.7%, key 20.0%. MP3/AAC grid timing is
UNMEASURED: Rekordbox's median offset on MP3 is about 25 ms for both programs, an offset that
only the click-vector session (`timing/REKORDBOX-TIMING.md`) can explain.

## Why the bar is out of reach
- About a quarter of tracks differ from Rekordbox by half or double time. The app disagrees with
  Rekordbox on the same quarter. This is a choice of octave, not a measurement error.
- The app's own keys agree with Rekordbox on only 14% of tracks, so key agreement with Rekordbox
  is low for every analyzer.

## Tuning done (one pass, as decided)
The tempo hint (replacing aubio) prefers the octave dance music sits in. Centre 150 BPM and
width 0.45 octaves took BPM within 0.1 from 59.8% to 70.7% and downbeats from 71.7% to 73.5%.
Stronger priors gain more BPM but overfit this library.
