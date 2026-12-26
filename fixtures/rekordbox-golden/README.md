# Rekordbox golden export, and checking the USB writer without hardware

`golden-v1` and `golden-v2` are real Rekordbox 7.2.14 exports (classic Device Library:
`export.pdb`, `exportExt.pdb`, ANLZ files, artwork) of a 22-track synthetic corpus, pruned of
credentials, device settings and OneLibrary. The corpus audio is generated, never checked in:
`scripts/make-golden-corpus.py` (kick, hat and bass at known tempos; needs `ffmpeg`), so there
is nothing to license. Provenance and the hand prep (cues, playlists) are in each folder's README.

## `scripts/verify-rekordbox-usb.sh`

Writes the golden library with this repository's stick writer (`openanalysis convert --to
rekordbox-usb`) and checks the result with software only. No USB stick, no CDJ, no XDJ-RX3, no
Rekordbox. It does not replace a pass on a real deck; it catches what does not need one.

```bash
cargo build -p openanalysis-cli
pip install -r scripts/verify-rekordbox-usb/requirements.txt   # pyrekordbox, kaitaistruct
scripts/verify-rekordbox-usb.sh --self-test        # verify, then break the export on purpose
scripts/verify-rekordbox-usb.sh --golden fixtures/rekordbox-golden/golden-v2
scripts/verify-rekordbox-usb.sh --stick DIR --doc FILE.oa.json   # any stick and its document
scripts/verify-rekordbox-usb.sh --update-known     # see "Known differences" below
```

It needs `cargo`, `python3`, `java` (compiles the Kaitai spec once into
`target/verify-rekordbox-usb/`), `ffmpeg` and `curl`. CI runs it on every pull request (job
`verify-rekordbox-usb`); `scripts/smoke-rekordbox-usb.sh` runs the read-back on its own stick when
`VERIFY_READERS=1`.

### How the corpus is made

The golden stick is read with the repository's own reader into an openanalysis document (tracks,
grids, cues, waveforms, playlists), the writer writes that document to a fresh stick, and the
fresh stick is verified. The document is the input; the golden is the reference. The two checks
below are independent of each other.

### 1. Independent read-back

Three readers that share no code with the writer parse the new stick, and every field is
compared with the document the writer was given:

| Reader | Reads |
|---|---|
| Kaitai Struct, compiled from crate-digger's `rekordbox_pdb.ksy` (pinned commit and hash) | `export.pdb`, `exportExt.pdb` |
| rekordcrate 0.3 (Rust, `scripts/verify-rekordbox-usb/`) | `export.pdb`, every ANLZ file |
| pyrekordbox 0.5 (Python) | every `.DAT`, `.EXT` and `.2EX` |

crate-digger's Java library is not run; its Kaitai spec is, which is the same parser definition.
Checked, in priority order:

1. File paths and folder layout: every track row's path is a file under `/Contents/`, byte for
   byte the audio that was exported, a legal FAT32 name, unique; every ANLZ file and artwork
   file a row names exists; no audio file on the stick is missing from the database.
2. Track metadata, including non-ASCII titles and the long-title case: title, artist, album,
   genre, key, year, track number, tempo, sample rate, file size, duration (within 1 s).
3. Playlists, folders and order.
4. Hot cues, memory cues and loops: slot, position (within 1 ms of the document plus the
   track's clock offset), loop end, name, colour.
5. Beat grids, static and dynamic: every beat's number, tempo and time, derived from the grid as
   the openanalysis spec defines it.
6. Waveforms: PWAV, PWV2, PWV3, PWV4, PWV5 present, with the right sizes and heights against the
   stored detail waveform, and PWV5 against PWV3 inside the same file.
7. Artwork: artwork rows resolve to files. `exportExt.pdb` (My Tags) must parse; the writer
   ships it empty, so there are no tags to compare.

Skipped on purpose: history and device settings.

"Clock offset": Rekordbox's clock runs a few milliseconds behind the document's for MP3 and MP4
files. The first beat sets the shift for a track and every cue, loop and beat must follow it.

Parse errors, missing files and mismatches fail the run.

### 2. Golden diff

The same readers parse the Rekordbox export (`golden-v1`) and the tool lists every structural
difference: table row counts, track fields, the playlist tree, ANLZ files and tags present, beat
grids, cues, waveform columns. `golden-v2` is the same library with one track appended to a
playlist; `--golden` diffs against it to cover a playlist change.

### Known differences

`scripts/verify-rekordbox-usb/known-differences.json` lists every difference and reader failure
that is accepted, each with a reason and an example. Anything not in the file fails the run; an
entry that no longer happens also fails, so the file shrinks as the writer improves. There is no
silent skip. To accept a new difference, run `--update-known`, then replace the `TODO` with the
reason. `WRITER GAP`, `WRITER DIFFERENCE` and `WRITER BUG` entries are things to fix in the
writer; "Accepted" entries are limits of the document format or of a reader.

Some waveforms are intentional approximations: Rekordbox computes the colour preview (PWV4),
the 3-band preview (PWV6) and the colour of each PWV5 point from the audio or from the three bands
with methods nobody has published, and the document holds only the 150-per-second bands. The
writer uses least-squares fits to this golden corpus (`waveform.rs`). PWV5 colours are not
compared by the diff (the document cannot carry them; heights are exact). PWV4 and PWV6 are
compared, and fail if the mean error against Rekordbox's file grows past a bound (12 and 5).

PQT2 (the extended grid) holds, per beat, the part of the beat's time below a millisecond;
the writer takes it from the document's grid, and the checksum and header repeat PQTZ. PVB2 (the
FLAC seek index; Rekordbox writes it only for FLAC) is checked against the FLAC file itself: each
of its 400 points must start the frame it names. The golden diff compares its samples and frame
sizes; byte offsets depend on the encoder that made the corpus audio.

### Broken exports (`--self-test`)

Copies of the good stick are damaged eleven ways and each must fail the run: `export.pdb`
truncated, two playlist entries swapped, a wrong BPM in a track row, a hot cue moved 5 ms, the
PWAV waveform zeroed, the `.2EX` PWV7 waveform zeroed, a FLAC seek index (PVB2) out of order, a cover image missing, one beat moved 5 ms, an ANLZ `.EXT`
missing, an audio file missing.

### Capturing a new golden

By hand, when the writer's output is meant to change to match a new Rekordbox: build the corpus
audio, prepare it as the folder READMEs describe in a separate Rekordbox library, export to a FAT32
stick, copy `PIONEER/` over `golden-vN` (without `exportLibrary.db*`, cloud credentials,
settings files and macOS `._` files), and run `--update-known`. Rekordbox is never driven by a
script, and never run against a real library for this.
