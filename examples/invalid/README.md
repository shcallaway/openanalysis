# Invalid examples

Every file here MUST fail `openanalysis validate`. Each is the `Drop.mp3.oa.json` example with one deliberate defect, except the two `waveform-detail-*` files, which are the `vectors/click-44k.flac.oa.json` vector with one.

| File | Why it is invalid |
| --- | --- |
| `grid-not-monotonic.oa.json` | grid marker times must strictly increase (semantic) |
| `grid-last-marker-has-beats-to-next.oa.json` | the final grid marker must carry bpm, not beats_to_next (semantic) |
| `cue-beyond-duration.oa.json` | a cue lies after audio.duration (semantic) |
| `loop-end-before-start.oa.json` | loop end must be greater than time (semantic) |
| `duplicate-hot-cue-slot.oa.json` | hot cue slots must be unique within a track (semantic) |
| `waveform-length-mismatch.oa.json` | decoded waveform data must be bins x 3 bytes (semantic) |
| `playlist-unknown-track.oa.json` | a playlist references a track id not in the document (semantic) |
| `missing-identity.oa.json` | identity is required (schema) |
| `bad-hash.oa.json` | audio_sha256 must be 64 lowercase hex characters (schema) |
| `bad-color.oa.json` | colours are lowercase #rrggbb (schema) |
| `unknown-core-field.oa.json` | unknown fields are rejected in core objects at their own version (schema) |
| `unknown-major-version.oa.json` | readers must refuse an unknown major version (schema) |
| `cues-without-timeline.oa.json` | positions need audio.timeline, so cues without audio are invalid (schema) |
| `bad-extension-key.oa.json` | ext keys must be reverse-DNS names (schema) |
| `bad-hash.oa.json.gz` | the `bad-hash` document, gzipped: readers decompress first (detected by magic bytes), then reject it (schema) |
| `duplicate-tag-name.oa.json` | tag registry names must be unique (semantic) |
| `track-number-over-total.oa.json` | track_number must not exceed track_total (semantic) |
| `year-differs-from-release-date.oa.json` | year must equal the year of release_date (semantic) |
| `tempo-out-of-range.oa.json` | analysis.tempo.bpm must be between 20 and 999 (schema) |
| `waveform-detail-points-mismatch.oa.json` | waveform_detail.points must be ceil(duration x rate) (semantic) |
| `waveform-detail-version-1-0.oa.json` | waveform_detail needs a 1.1 document (semantic) |
