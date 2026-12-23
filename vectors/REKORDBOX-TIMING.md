# Rekordbox timing session (about 10 minutes)

This measures where Rekordbox puts time 0 for each kind of audio file, so that cues and grids converted between Rekordbox and OpenAnalysis land on the same moment of the music. You put one memory cue on the first click of each of 15 short test files and export the collection as XML. Nothing else is needed from you.

The test files are 2-second clicks: silence with four short clicks. They are in `vectors/` of the repo (`shcallaway/openanalysis`, private). Hermes has copied them to `~/Desktop/openanalysis-click-vectors/` on your MacBook Pro, so you don't need the repo.

You will add 15 tracks to your Rekordbox collection. Delete them at the end (step 7); the export in step 6 keeps them.

## 1. Turn off Quantize

Quantize snaps cues to the beat grid, which would hide the very offset we are measuring. In Performance mode it is the QUANTIZE button on the deck (it must not be lit). If you can't find it in your mode, switch to Performance mode for this session.

## 2. Import the files

1. Open Rekordbox 7.
2. In the left tree, open Explorer (or Folders), go to Desktop > `openanalysis-click-vectors`.
3. Select all the `click-*` files, right-click, **Import to Collection**. There should be 15 audio files (`click-48k.opus` is not importable; skip it).

## 3. Analyse

Select the 15 tracks, right-click, **Analyze Track**. Wait until the waveforms show.

## 4. Put one memory cue on the first click of each file

For each of the 15 tracks, load it on a deck, then:

1. Zoom the waveform in as far as it goes. The first click is a short spike near the start (0.05 s in; in `click-tempo-change.flac` it is the first spike at 0.25 s).
2. Move the playhead onto the middle of that spike. At full zoom the spike is a few pixels wide; the middle is within 1 ms.
3. Press **MEMORY** (Performance mode) or the memory-cue button (Export mode) to set a memory cue there. Don't name it or colour it.

Only the first click of each file, one cue per file. Don't edit the grids.

The files, in the order of the file list:

| File | What it is |
|---|---|
| `click-44k.wav`, `click-44k.flac`, `click-44k.aiff` | no trimming |
| `click-lame-header.mp3`, `click-lame-mixedcase.mp3`, `click-lame-badcrc.mp3`, `click-lavc.mp3` | MP3 with a LAME/Xing header |
| `click-no-header.mp3`, `click-xing-no-lame.mp3`, `click-itunsmpb.mp3` | MP3 with no usable header |
| `click-aac-editlist.m4a`, `click-aac-itunsmpb.m4a`, `click-aac-editlist-itunsmpb.m4a`, `click-aac-apple.m4a` | AAC in M4A |
| `click-tempo-change.flac` | a click on every beat; first spike only |

## 5. Check

You should now have 15 tracks with exactly one memory cue each. If a file did not import or analyse, skip it and say which.

## 6. Export

File > **Export Collection in xml format** and save it as `rekordbox-clicks.xml` on the Desktop. The export holds your whole collection, not just the 15 tracks; it stays on your Mac.

## 7. Clean up

Select the 15 click tracks in the collection and delete them (Remove from Collection; leave the files).

## What to send back

Nothing to copy. Tell Hermes "timing done" and the XML is picked up from `~/Desktop/rekordbox-clicks.xml`. Hermes then runs `cargo run -p openanalysis-vectors -- rekordbox rekordbox-clicks.xml vectors`, records the measured offsets in `vectors/RESULTS.md` and commits the XML as `vectors/rekordbox-clicks.xml`, which turns on the ±1 ms CI check.
