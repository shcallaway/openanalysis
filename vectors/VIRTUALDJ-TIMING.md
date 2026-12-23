# VirtualDJ timing session (about 10 minutes)

This measures where VirtualDJ puts time 0 for each kind of audio file, so that cues and grids converted between VirtualDJ and OpenAnalysis land on the same moment of the music. Until it has been run, `openanalysis-convert` assumes VirtualDJ's clock is the `gapless-v1` clock for every file (see "VirtualDJ" in `vectors/RESULTS.md`). The home-use edition of VirtualDJ is free and is enough for this.

The test files are 2-second clicks: silence with four short clicks. They are in `vectors/` of the repo. You add 15 songs to VirtualDJ's database, put one cue on the first click of each, and copy `database.xml` out. Nothing else is needed.

## 1. Use a scratch VirtualDJ library

Run VirtualDJ with a library you can throw away (a new user account, or a copy of the `VirtualDJ` folder you restore afterwards). The session adds 15 songs to the database and the converter only reads a copy of the file; it never writes into VirtualDJ's folder.

## 2. Turn off Quantize

Quantize snaps cues to the beat grid, which would hide the offset being measured. In the deck's **CUE** section, switch the Quantize button off (it must not be lit).

## 3. Import and analyse

1. Copy the 15 `click-*` files (not `click-48k.opus`) from `vectors/` to a folder, for example `~/Music/openanalysis-click-vectors`.
2. In VirtualDJ's browser, open that folder, select all 15 files and drag them onto a deck one at a time, or right-click > **Add to database**.
3. Let VirtualDJ analyse each song (right-click > **Analyze** if it did not run by itself). A waveform and a BPM show when it is done.

## 4. Put one cue on the first click of each file

For each of the 15 songs, load it on a deck, then:

1. Zoom the waveform in as far as it goes. The first click is a short spike near the start (0.05 s in; in `click-tempo-change.flac` it is the first spike at 0.25 s).
2. Move the playhead onto the middle of the spike. At full zoom the spike is a few pixels wide; the middle is within 1 ms.
3. Press hot cue pad 1 (or the **CUE** + set-cue key) to set a cue there. Don't name or colour it.

Only the first click, one cue per file. Don't edit the grids.

| File | What it is |
|---|---|
| `click-44k.wav`, `click-44k.flac`, `click-44k.aiff` | no trimming |
| `click-lame-header.mp3`, `click-lame-mixedcase.mp3`, `click-lame-badcrc.mp3`, `click-lavc.mp3` | MP3 with a LAME/Xing header |
| `click-no-header.mp3`, `click-xing-no-lame.mp3`, `click-itunsmpb.mp3` | MP3 with no usable header |
| `click-aac-editlist.m4a`, `click-aac-itunsmpb.m4a`, `click-aac-editlist-itunsmpb.m4a`, `click-aac-apple.m4a` | AAC in M4A |
| `click-tempo-change.flac` | a click on every beat; first spike only |

## 5. Save and copy the database

Quit VirtualDJ so it writes the database. Copy `database.xml` (macOS: `~/Library/Application Support/VirtualDJ/database.xml`; Windows: `Documents\VirtualDJ\database.xml`) to a file the converter can read, for example `~/Music/virtualdj-clicks.xml`. Remove the 15 songs from the library afterwards.

## 6. Read the result

```sh
openanalysis convert ~/Music/virtualdj-clicks.xml --from virtualdj -o clicks.oa.json
```

The `clicks.oa.json` document has one cue per click file. The cue's `time` minus the known first click (0.05 s, or 0.25 s for `click-tempo-change.flac`; `vectors/expected.json` lists them) is VirtualDJ's offset for that file. If every file lands within 1 ms of zero, VirtualDJ's clock is `gapless-v1` and the section in `vectors/RESULTS.md` can say MEASURED. A file that is off by about 12 ms (529 samples), 25 ms or 23 ms (1024 samples) shows which header case VirtualDJ treats differently; `to_gapless` in `crates/openanalysis-convert/src/virtualdj.rs` then needs that offset for that case.
