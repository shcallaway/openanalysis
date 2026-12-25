# openanalysis-convert

Converters between DJ library formats (Rekordbox XML, Rekordbox USB, Traktor NML, VirtualDJ, Mixxx, Serato) and [OpenAnalysis](https://github.com/shcallaway/openanalysis) documents, one adapter per format, each with a measured loss report. Built on the [`openanalysis`](https://crates.io/crates/openanalysis) crate.

```sh
cargo add openanalysis openanalysis-convert
```

The same code powers the `openanalysis convert` command. See the [repository README](https://github.com/shcallaway/openanalysis#tools) for the supported formats and their limits.
