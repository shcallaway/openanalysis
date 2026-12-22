# Changelog

All notable changes to the specification. Format: [Keep a Changelog](https://keepachangelog.com/), versioning: see `VERSIONING.md`.

## 1.0.0

Renamed from opentrackid/opentrack before release: the format is now openanalysis (abbreviation `oa`), sidecar and library files use the `.oa.json` extension (was `.otid.json`, then `.ot.json`), and the crate and CLI are `openanalysis`. Schema `$id`s use the placeholder host `openanalysis.dev`, provisional until a domain is chosen (nothing bought). The spec version stays 1.0.0 because nothing was published.

First version. Defines the document (sidecar and library layouts), track identity and the `audio_sha256` stream hash, the `gapless-v1` timeline, beat grid, cues and loops, key, energy, phrases, optional waveform overview, metadata, collections, provenance (`source`), reverse-DNS `ext` blocks, versioning rules and the validation rules beyond the schema. Ships with JSON Schemas (2020-12), a conformance corpus in `examples/` and a Rust reference validator.
