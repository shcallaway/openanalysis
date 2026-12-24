# Serato timing session (about 10 minutes, later)

Not done yet: skipped for now (Dec 23). When someone does it, this measures where Serato puts time 0 for each kind of audio file, so cues and grids converted between Serato and OpenAnalysis land on the same moment of the music. It needs Serato DJ Lite (free) or Pro.

The test files are 2-second clicks in `vectors/`: silence with four short clicks. Use copies; Serato writes into the files it analyses.

## Steps

1. Copy `vectors/click-*` (not `click-48k.opus`) to a scratch folder, for example `~/Music/openanalysis-serato-clicks/`.
2. Open Serato, add that folder as a source, select all the files and let Serato analyse them (right-click, Analyze Files).
3. For each file below: load it on a deck, zoom the waveform in as far as it goes, move the playhead onto the middle of the first click (0.05 s in; the first spike at 0.25 s in `click-tempo-change.flac`), and set **hot cue 1** there. Don't name or colour it, and don't edit grids.
4. Close Serato. It writes the cue into each file's tags; nothing needs exporting.
5. Record each file's cue position (the cue is in `Serato Markers2`; `openanalysis convert <scratch folder's _Serato_> --from serato -o clicks.oa.json` shows it, with the current assumed offsets applied). The measured offset is the cue time Serato stored minus the spec's first click in `expected.json`.
6. Replace the table in `tools/openanalysis-convert/timing/RESULTS.md` (section Serato) and `offset_ms` in `tools/openanalysis-convert/src/serato/mod.rs`, and delete the scratch folder.

## Files

| File | What it is |
|---|---|
| `click-44k.flac`, `click-44k.aiff`, `click-tempo-change.flac` | no trimming |
| `click-lame-header.mp3`, `click-lame-mixedcase.mp3`, `click-lame-badcrc.mp3`, `click-lavc.mp3` | MP3 with a LAME/Xing header |
| `click-no-header.mp3`, `click-xing-no-lame.mp3`, `click-itunsmpb.mp3` | MP3 with no usable header |
| `click-aac-editlist.m4a`, `click-aac-itunsmpb.m4a`, `click-aac-editlist-itunsmpb.m4a`, `click-aac-apple.m4a` | AAC in M4A |
| `click-44k.wav` | WAV: Serato data in WAV is not written by the converter, so this only shows whether Serato stores cues for it |

Also check on one of the MP3s whether Serato re-analyses a converted copy on first load and moves its grid (that decides whether the writer must also write `Serato Analysis`).
