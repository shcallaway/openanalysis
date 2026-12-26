# Golden fixture v2

Identical to [`../golden-v1`](../golden-v1/README.md) except **Sprint** was
appended to the `Warmup` playlist and the device re-exported. Nothing else
changed — same audio, same analysis, same cues.

## The diff (v1 → v2)

Adding one track to one playlist rewrote **285 of 225,280 bytes** in
`export.pdb`, confined to:

- **page 0** — 1 byte (file-header sequence/counter).
- **pages 15–18** — the playlist-entry rows.

Track rows, artist/album/genre/key tables, and the string heap are
byte-identical. `USBANLZ/**` (beatgrids, waveforms, cues) is **100%
identical** — a playlist edit touches no ANLZ data.

This isolates exactly where and how the PDB encodes playlist membership and
page allocation — the reference for the M0 → M1 writer.

See [../golden-v1/README.md](../golden-v1/README.md) for full provenance,
analysis settings, and prep details.
