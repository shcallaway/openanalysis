//! Timing-vector tool.
//!
//! * `oa-vectors check [vectors-dir]`: decode every vector with symphonia (gapless on, the way
//!   Hypnosis does) and compare the click positions with `expected.json`. A vector with a
//!   `grid_document` also has that sidecar's grid expanded (`openanalysis::grid::beats`) and
//!   compared beat by beat with the clicks. Prints one count line.
//! * `oa-vectors measure <audio-file>`: symphonia measurement as JSON.
//! * `oa-vectors measure-wav <wav-file>`: the same click detector on a 16-bit PCM WAV produced
//!   by another decoder (ffmpeg, afconvert), so every decoder column uses one detector.
//! * `oa-vectors decode <audio-file> <out.wav>`: symphonia decode (Hypnosis's clock) as a mono
//!   16-bit WAV, for comparing real files against another decoder.

use serde_json::{json, Value};
use std::path::Path;
use std::process::ExitCode;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Decoded audio: mono mix plus the frame count.
struct Pcm {
    mono: Vec<f32>,
    sample_rate: u32,
}

fn decode_symphonia(path: &Path) -> Result<Pcm, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("open: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("probe: {e}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no decodable track")?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| format!("decoder: {e}"))?;
    let mut mono = Vec::new();
    let mut rate = params.sample_rate.unwrap_or(0);
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => break,
            Err(e) => return Err(format!("packet: {e}")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = *buf.spec();
                rate = spec.rate;
                let ch = spec.channels.count().max(1);
                let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
                sb.copy_interleaved_ref(buf);
                for frame in sb.samples().chunks(ch) {
                    mono.push(frame.iter().sum::<f32>() / ch as f32);
                }
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(format!("decode: {e}")),
        }
    }
    Ok(Pcm {
        mono,
        sample_rate: rate,
    })
}

/// Minimal 16-bit PCM WAV reader (RIFF chunks; WAVE_FORMAT_PCM or EXTENSIBLE).
fn read_wav(path: &Path) -> Result<Pcm, String> {
    let b = std::fs::read(path).map_err(|e| format!("read: {e}"))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let (mut channels, mut rate, mut bits) = (0usize, 0u32, 0u16);
    let mut i = 12;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let size = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = i + 8;
        if id == b"fmt " {
            channels = u16::from_le_bytes(b[body + 2..body + 4].try_into().unwrap()) as usize;
            rate = u32::from_le_bytes(b[body + 4..body + 8].try_into().unwrap());
            bits = u16::from_le_bytes(b[body + 14..body + 16].try_into().unwrap());
        } else if id == b"data" {
            if bits != 16 || channels == 0 {
                return Err(format!("unsupported WAV ({bits} bit, {channels} ch)"));
            }
            let end = (body + size).min(b.len());
            let mono = b[body..end]
                .chunks_exact(2 * channels)
                .map(|f| {
                    (0..channels)
                        .map(|c| i16::from_le_bytes([f[2 * c], f[2 * c + 1]]) as f32 / 32768.0)
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            return Ok(Pcm {
                mono,
                sample_rate: rate,
            });
        }
        i = body + size + (size & 1);
    }
    Err("no data chunk".into())
}

/// Click detector: repeatedly take the loudest unclaimed sample, then the energy centroid
/// within +-400 samples. Bursts are symmetric, so the centroid is the click centre.
fn detect_clicks(x: &[f32]) -> Vec<f64> {
    let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    if peak == 0.0 {
        return vec![];
    }
    let mut claimed = vec![false; x.len()];
    let mut out = Vec::new();
    while out.len() < 16 {
        let Some((idx, v)) = x
            .iter()
            .enumerate()
            .filter(|(i, _)| !claimed[*i])
            .map(|(i, v)| (i, v.abs()))
            .max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            break;
        };
        if v < 0.1 * peak {
            break;
        }
        let lo = idx.saturating_sub(400);
        let hi = (idx + 400).min(x.len() - 1);
        let (mut num, mut den) = (0f64, 0f64);
        for (i, s) in x.iter().enumerate().take(hi + 1).skip(lo) {
            let e = (*s as f64) * (*s as f64);
            num += e * i as f64;
            den += e;
        }
        out.push(num / den);
        let clo = idx.saturating_sub(4000);
        let chi = (idx + 4000).min(x.len() - 1);
        claimed[clo..=chi].fill(true);
    }
    out.sort_by(|a, b| a.total_cmp(b));
    out
}

fn measurement(decoder: &str, file: &Path, pcm: &Pcm) -> Value {
    let clicks: Vec<f64> = detect_clicks(&pcm.mono)
        .into_iter()
        .map(|c| (c * 10.0).round() / 10.0)
        .collect();
    json!({
        "decoder": decoder,
        "file": file.file_name().and_then(|f| f.to_str()).unwrap_or(""),
        "sample_rate": pcm.sample_rate,
        "length_samples": pcm.mono.len(),
        "clicks": clicks,
    })
}

/// Mono 16-bit PCM WAV writer (the `decode` output).
fn write_wav(path: &Path, pcm: &Pcm) -> std::io::Result<()> {
    let data = (pcm.mono.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&pcm.sample_rate.to_le_bytes());
    b.extend_from_slice(&(pcm.sample_rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in &pcm.mono {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        b.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, b)
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::from(2)
}

/// Expand the grid of the sidecar `doc` and compare each beat with the expected clicks.
fn grid_matches(dir: &Path, doc: &str, want: &[f64], rate: f64) -> Result<String, String> {
    let text = std::fs::read_to_string(dir.join(doc)).map_err(|e| e.to_string())?;
    let report = openanalysis::validate_str(&text, openanalysis::Layout::Sidecar);
    if !report.is_valid() {
        return Err(format!("document is not valid: {:?}", report.errors));
    }
    let d: openanalysis::Document = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let track = &d.tracks[0];
    let grid = track
        .analysis
        .as_ref()
        .and_then(|a| a.grid.as_ref())
        .ok_or("no grid")?;
    let end = track
        .audio
        .as_ref()
        .and_then(|a| a.duration)
        .ok_or("no duration")?;
    let beats = openanalysis::grid::beats(grid, end);
    if beats.len() != want.len() {
        return Err(format!("{} beats, {} clicks", beats.len(), want.len()));
    }
    for (b, w) in beats.iter().zip(want) {
        if (b.time * rate - w).abs() > 0.5 {
            return Err(format!("beat at {} s, click at sample {w}", b.time));
        }
    }
    let bars: Vec<u32> = beats.iter().map(|b| b.bar_beat).collect();
    let display = openanalysis::grid::display_bpm(grid, Some(end)).unwrap_or(0.0);
    Ok(format!(
        "{} beats on the clicks, bar positions {bars:?}, display BPM {display}",
        beats.len()
    ))
}

fn check(dir: &Path) -> ExitCode {
    let expected: Value = match std::fs::read_to_string(dir.join("expected.json"))
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => return fail(&format!("expected.json: {e}")),
    };
    // Recorded symphonia deviations from the spec; a change in either direction must fail CI so
    // the record (and the boundary-offset table) is updated on purpose.
    let known: Value = std::fs::read_to_string(dir.join("symphonia-known.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({"files": {}}));
    let vectors = expected["vectors"].as_array().cloned().unwrap_or_default();
    let (mut ok, mut known_n, mut unsupported, mut bad) = (0, 0, 0, 0);
    for v in &vectors {
        let name = v["file"].as_str().unwrap_or("?");
        let tol = v["tolerance_samples"].as_f64().unwrap_or(0.0);
        let want: Vec<f64> = v["spec_click_samples"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        let want_len = v["spec_length_samples"].as_f64();
        let kn = &known["files"][name];
        let pcm = match decode_symphonia(&dir.join(name)) {
            Ok(p) => p,
            Err(e) => {
                if kn["unsupported"].as_bool() == Some(true) {
                    unsupported += 1;
                    println!("UNSUPPORTED {name}: {e} (recorded)");
                } else {
                    bad += 1;
                    println!("FAIL        {name}: {e}");
                }
                continue;
            }
        };
        if let Some(doc) = v["grid_document"].as_str() {
            match grid_matches(dir, doc, &want, f64::from(pcm.sample_rate)) {
                Ok(msg) => println!("GRID        {name}: {msg}"),
                Err(e) => {
                    bad += 1;
                    println!("FAIL        {name}: grid in {doc}: {e}");
                    continue;
                }
            }
        }
        let got = detect_clicks(&pcm.mono);
        let fits = |shift: f64, len_shift: f64| {
            got.len() == want.len()
                && got
                    .iter()
                    .zip(&want)
                    .all(|(g, w)| (g - (w + shift)).abs() <= tol)
                && want_len.is_none_or(|l| (pcm.mono.len() as f64 - (l + len_shift)).abs() <= tol)
        };
        let d = kn["click_delta_samples"].as_f64().unwrap_or(0.0);
        let dl = kn["length_delta_samples"].as_f64().unwrap_or(0.0);
        let delta0 = got.first().zip(want.first()).map(|(g, w)| g - w);
        if fits(0.0, 0.0) && kn.is_null() {
            ok += 1;
            println!("MATCH       {name}: clicks within {tol} samples of the spec");
        } else if !kn.is_null() && fits(d, dl) {
            known_n += 1;
            println!("KNOWN       {name}: {d:+} samples vs spec, length {dl:+} (recorded)");
        } else {
            bad += 1;
            println!(
                "FAIL        {name}: first click {delta0:?} off spec, length {} (want {want_len:?})",
                pcm.mono.len()
            );
        }
    }
    println!(
        "vectors: {} files, {ok} match the spec, {known_n} recorded symphonia deviations, {unsupported} unsupported by symphonia, {bad} failed",
        vectors.len()
    );
    if bad == 0 && !vectors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Reads the Rekordbox click-vector export (`tools/openanalysis-convert/timing/REKORDBOX-TIMING.md`) through the
/// converter and checks that each memory cue lands within 1 ms of a known click on the
/// `gapless-v1` timeline. Also prints the residual per file: assumed offset plus residual
/// is the measured Rekordbox offset to record in `timing/RESULTS.md`.
fn rekordbox(xml: &Path, dir: &Path) -> ExitCode {
    use openanalysis_convert::{adapter, rekordbox::offset_samples, Ctx};
    let expected: Value = match std::fs::read_to_string(dir.join("expected.json"))
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => return fail(&format!("expected.json: {e}")),
    };
    let mut ctx = Ctx::new(Some(dir.to_path_buf()));
    let out = match adapter("rekordbox-xml").map(|a| a.read(xml, &mut ctx)) {
        Some(Ok(o)) => o,
        Some(Err(e)) => return fail(&e),
        None => return fail("no rekordbox-xml adapter"),
    };
    for s in &out.skipped {
        println!("note        {}: {}", s.what, s.why);
    }
    let (mut ok, mut bad) = (0, 0);
    for v in expected["vectors"].as_array().into_iter().flatten() {
        let name = v["file"].as_str().unwrap_or("?");
        if v["format"].as_str() == Some("ogg") {
            println!("SKIP        {name}: Rekordbox does not import Opus");
            continue;
        }
        let rate = v["sample_rate"].as_f64().unwrap_or(44100.0);
        let clicks: Vec<f64> = v["spec_click_samples"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        let track = out.doc.tracks.iter().find(|t| {
            t.identity
                .path_hints
                .iter()
                .flatten()
                .any(|p| Path::new(p).file_name().and_then(|f| f.to_str()) == Some(name))
        });
        let Some(track) = track else {
            bad += 1;
            println!("FAIL        {name}: not in the XML");
            continue;
        };
        let info = ctx.info(Path::new(&track.identity.path_hints.as_ref().unwrap()[0]));
        let assumed = info.as_ref().map_or(0, |i| offset_samples(i.case));
        let cues = track.cues.as_deref().unwrap_or(&[]);
        let mut worst: Option<f64> = None;
        for c in cues {
            let got = c.time * rate;
            if let Some(d) = clicks
                .iter()
                .map(|w| got - w)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))
            {
                worst = Some(worst.map_or(d, |w: f64| if d.abs() > w.abs() { d } else { w }));
            }
        }
        match worst {
            Some(d) if d.abs() <= rate / 1000.0 => {
                ok += 1;
                println!("MATCH       {name}: {:+.1} samples ({:+.2} ms) from the click; assumed offset {assumed}, measured {:.0}", d, d * 1000.0 / rate, assumed as f64 + d);
            }
            Some(d) => {
                bad += 1;
                println!("FAIL        {name}: {:+.1} samples ({:+.2} ms) from the click; assumed offset {assumed}, measured {:.0}", d, d * 1000.0 / rate, assumed as f64 + d);
            }
            None => {
                bad += 1;
                println!("FAIL        {name}: no cue in the XML");
            }
        }
    }
    println!("rekordbox clicks: {ok} within 1 ms, {bad} failed");
    if bad == 0 && ok > 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("rekordbox") if args.len() >= 2 => {
            rekordbox(Path::new(&args[1]), Path::new(args.get(2).map_or("vectors", String::as_str)))
        }
        Some("check") => check(Path::new(args.get(1).map_or("vectors", String::as_str))),
        Some("measure") if args.len() == 2 => {
            let p = Path::new(&args[1]);
            match decode_symphonia(p) {
                Ok(pcm) => {
                    println!("{}", measurement("symphonia", p, &pcm));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    println!(
                        "{}",
                        json!({"decoder": "symphonia", "file": p.file_name().and_then(|f| f.to_str()), "error": e})
                    );
                    ExitCode::SUCCESS
                }
            }
        }
        Some("measure-wav") if args.len() == 3 => {
            // measure-wav <decoder-name> <wav>
            let p = Path::new(&args[2]);
            match read_wav(p) {
                Ok(pcm) => {
                    println!("{}", measurement(&args[1], p, &pcm));
                    ExitCode::SUCCESS
                }
                Err(e) => fail(&e),
            }
        }
        Some("decode") if args.len() == 3 => {
            match decode_symphonia(Path::new(&args[1])) {
                Ok(pcm) => match write_wav(Path::new(&args[2]), &pcm) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => fail(&format!("write: {e}")),
                },
                Err(e) => fail(&e),
            }
        }
        _ => fail(
            "usage: oa-vectors check [dir] | rekordbox <xml> [dir] | measure <audio> | measure-wav <decoder> <wav> | decode <audio> <out.wav>",
        ),
    }
}
