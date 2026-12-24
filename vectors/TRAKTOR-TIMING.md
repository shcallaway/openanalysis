# Traktor timing session (about 10 minutes)

This measures where Traktor puts time 0 for each kind of audio file, so that cues and grids converted between Traktor and OpenAnalysis land on the same moment of the music. You put one hot cue on the first click of each of 14 short test files and hand over `collection.nml`. Nothing else is needed.

Nobody on the project has Traktor installed, so this is for whoever has it. The converter never touches Traktor's library: it reads a copy.

The test files are 2-second clicks: silence with four short clicks. They are in `vectors/` of the repo (`shcallaway/openanalysis`). Copy the `click-*` files to a scratch folder first.

## 1. Turn off Quantize and Snap

Quantize and Snap move a cue onto the beat grid, which would hide the offset we are measuring. Turn both off in the deck's transport section and in Preferences > Transport.

## 2. Import the files

1. In Traktor's browser, open Track Collection, right-click Import Music Folders and add the scratch folder, or drag the files in.
2. There should be 14 audio files. `click-48k.opus` is not importable by Traktor; skip it.

## 3. Analyse

Select the 14 tracks, right-click, **Analyze (Async)**. Wait until the waveforms show.

## 4. Put one hot cue on the first click of each file

For each of the 14 tracks, load it on a deck, then:

1. Zoom the waveform in as far as it goes. The first click is a short spike near the start (0.05 s in; in `click-tempo-change.flac` it is the first spike at 0.25 s).
2. Move the playhead onto the middle of that spike. At full zoom the spike is a few pixels wide; the middle is within 1 ms.
3. Press hot cue 1 to set a cue there. Don't name or move it, and don't edit the grid.

| File | What it is |
|---|---|
| `click-44k.wav`, `click-44k.flac`, `click-44k.aiff` | no trimming |
| `click-lame-header.mp3`, `click-lame-mixedcase.mp3`, `click-lame-badcrc.mp3`, `click-lavc.mp3` | MP3 with a LAME/Xing header |
| `click-no-header.mp3`, `click-xing-no-lame.mp3`, `click-itunsmpb.mp3` | MP3 with no usable header |
| `click-aac-editlist.m4a`, `click-aac-itunsmpb.m4a`, `click-aac-editlist-itunsmpb.m4a`, `click-aac-apple.m4a` | AAC in M4A |
| `click-tempo-change.flac` | a click on every beat; first spike only |

## 5. Save

Quit Traktor (it writes `collection.nml` on exit). The file is `~/Documents/Native Instruments/Traktor <version>/collection.nml`. Copy it somewhere readable; do not edit the original.

## 6. Read the result

```sh
openanalysis convert collection.nml --from traktor-nml -o clicks.oa.json
```

For every click file the hot cue's `time` in `clicks.oa.json` should be 0.05 (0.25 for `click-tempo-change.flac`). The offset `openanalysis-convert` assumed is already subtracted, so each file's `time` minus 0.05 is the residual in seconds: round it to the nearest offset the header explains and put it in `vectors/RESULTS.md` (Traktor section) and `offset_samples` in `crates/openanalysis-convert/src/traktor.rs`. A cue placed by hand carries its own placement error of about a millisecond.

Then delete the 14 tracks from the collection.
