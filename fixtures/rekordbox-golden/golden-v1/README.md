# Golden fixture v1

Classic Rekordbox **Device Library** export (`export.pdb` + ANLZ) of the
synthetic golden corpus: the reference that `scripts/verify-rekordbox-usb.sh`
diffs the stick writer's output against. See [../README.md](../README.md).

## Provenance

- **Source audio:** `scripts/make-golden-corpus.py` (22 tracks; generated on demand, never checked in).
- **Rekordbox version:** 7.2.14.0323 (rev.379d22bb6-…, macOS)
- **Export date:** 2026-07-26
- **Analysis settings:** Auto mode, high-precision, BPM range 70–180, Phrase ON.
  - Track 08 (Halfstep Ritual) BPM manually halved 175 → **87.50**.
  - Tracks 17 (Accelerant, ramp) and 18 (Loose Tape, wobble) re-analyzed with
    **Dynamic** grids; all others static.
- **Export target:** FAT32 USB, classic Device Library (a OneLibrary copy was
  also written by Rekordbox and intentionally excluded from this fixture).
- **RX3 verification:** _TODO — firmware version + pass/fail notes_

## Contents (pruned to what we parse)

- `PIONEER/rekordbox/export.pdb` — main DeviceSQL database (playlists, tracks,
  artist/album/genre/key tables).
- `PIONEER/rekordbox/exportExt.pdb` — extended tables (tags, CDJ-3000 data).
- `PIONEER/USBANLZ/**/ANLZ0000.{DAT,EXT,2EX}` — 22 tracks; beatgrid, waveforms,
  cues, phrase data.
- `PIONEER/Artwork/**` — extracted cover images.

Excluded from the snapshot: `exportLibrary.db*` (OneLibrary, encrypted),
`extracted/gcred.dat` (cloud credential), `MYSETTING*.DAT` / device settings,
macOS `._`/`.DS_Store` files.

## Prep applied (done by hand in Rekordbox)

- **Cues:** 01 hot cues A/B/C = Intro/Build/Drop (distinct colors) + 2 memory
  cues; 03 saved 8-beat loop + memory cue; 07 off-grid hot cue (quantize off);
  12 hot cue named サビ. All other tracks cue-less.
- **Playlists:** folder `Gig Prep` → `Warmup` (order: Fraction Theory, Glass
  Harbor, Größenwahn, Cinder Line) + `Peak Time` (Neon Corridor, Meridian
  Drift, Breakline Echo, Redshift Avenue, Accelerant); top-level `All Corpus`
  (all 22).

## v1 vs v2

`golden-v2` is identical except **Sprint** was appended to `Warmup`. Diffing
the two `.pdb`/playlist tables isolates exactly which bytes a one-track
playlist change touches — the page-allocation reference for the PDB writer.
