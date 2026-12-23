# Changelog

## Unreleased

- `openanalysis convert`: Traktor NML (`--from/--to traktor-nml`), and app to app in one command (`--from rekordbox-xml --to traktor-nml`). A variable-tempo grid Traktor cannot hold is listed per track. Traktor's timing offsets are unmeasured until `vectors/TRAKTOR-TIMING.md` has been run.
- `openanalysis convert`: Rekordbox XML to and from OpenAnalysis, with `--ids-from` and a measured loss report (new crate `openanalysis-convert`). Rekordbox's timing offsets are unmeasured until `vectors/REKORDBOX-TIMING.md` has been run.

## v1.0.0 — 2026-12-23

- First tagged release of the validator and library crates (`openanalysis`, `openanalysis-cli`), matching specification 1.0.0. The specification has its own history in [spec/CHANGELOG.md](spec/CHANGELOG.md). Tool and crate changes will be listed here from the first tagged release.
