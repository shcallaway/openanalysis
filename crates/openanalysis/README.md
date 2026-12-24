# openanalysis

Reference library for [OpenAnalysis](https://github.com/shcallaway/openanalysis), an open format for DJ track analysis (beat grids, cues, loops, keys). It parses and writes documents, validates them (JSON Schema plus the spec's own rules), computes the `audio_sha256` track hash and implements the spec's grid rules.

```sh
cargo add openanalysis
```

The embedded JSON Schemas (`schema/`) are CC BY 4.0; the code is Apache-2.0. App converters are in the separate [`openanalysis-convert`](https://crates.io/crates/openanalysis-convert) crate. See the [repository](https://github.com/shcallaway/openanalysis) for the specification.
