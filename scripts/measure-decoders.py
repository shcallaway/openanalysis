#!/usr/bin/env python3
"""Measure where each decoder puts the clicks of vectors/*, and render the per-format table.

  scripts/measure-decoders.py symphonia ffmpeg          # sandbox / CI style run
  OA_MAC_SSH='ssh -i key user@mac' scripts/measure-decoders.py coreaudio

Results are merged into vectors/measurements.json (only the decoders named are updated), then
vectors/RESULTS.md (decoders) and
tools/openanalysis-convert/timing/RESULTS.md (per-app sections) are regenerated from it.
Offsets are measured click position minus the spec
position in vectors/expected.json, in samples (and ms at the file's sample rate); a positive
offset means the decoder output puts the click later than gapless-v1 says.

Decoders:
  symphonia   target/debug/oa-vectors measure (symphonia 0.5.x, gapless on, a pure-Rust decoder)
  ffmpeg      ffmpeg -i f -f wav -acodec pcm_s16le (default gapless behaviour)
  coreaudio   afconvert -> 16-bit WAV, and AVAudioFile (AVFoundation) -> WAV, run over SSH on a
              Mac in a temp dir that is deleted afterwards. OA_MAC_SSH is the ssh command prefix
              including user@host; nothing else is touched on the Mac.
Stdlib only. The click detector is a port of detect_clicks() in tools/openanalysis-vectors.
"""

import json
import os
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import wave
from collections.abc import Callable
from pathlib import Path
from typing import Any

Measurement = dict[str, Any]
Vector = dict[str, Any]

ROOT = Path(__file__).resolve().parent.parent
VEC = ROOT / "vectors"
APPS = ROOT / "tools" / "openanalysis-convert" / "timing"
BIN = ROOT / "target" / "debug" / "oa-vectors"

MAX_CLICKS = 16
CLICK_THRESHOLD = 0.1
CLICK_RADIUS = 400
CLAIM_RADIUS = 4000
PCM16_BYTES = 2
WAV_HEADER_BYTES = 44
SPREAD_LIMIT = 2
ERROR_LIMIT = 200
CELL_ERROR_LIMIT = 60
FOUND_PREFIX = "oa-vectors."


def tool(name: str) -> str:
    """Absolute path of an executable on PATH."""
    found = shutil.which(name)
    if found is None:
        raise FileNotFoundError(name)
    return found


def detect_clicks(x: list[float]) -> list[float]:
    peak = max((abs(v) for v in x), default=0.0)
    if peak == 0:
        return []
    claimed = bytearray(len(x))
    ax = [abs(v) for v in x]
    out: list[float] = []
    while len(out) < MAX_CLICKS:
        best, bi = 0.0, -1
        for i, v in enumerate(ax):
            if not claimed[i] and v > best:
                best, bi = v, i
        if bi < 0 or best < CLICK_THRESHOLD * peak:
            break
        lo, hi = max(bi - CLICK_RADIUS, 0), min(bi + CLICK_RADIUS, len(x) - 1)
        num = den = 0.0
        for i in range(lo, hi + 1):
            e = x[i] * x[i]
            num += e * i
            den += e
        out.append(round(num / den, 1))
        for i in range(
            max(bi - CLAIM_RADIUS, 0), min(bi + CLAIM_RADIUS, len(x) - 1) + 1
        ):
            claimed[i] = 1
    return sorted(out)


def measure_wav(decoder: str, name: str, path: Path) -> Measurement:
    with wave.open(str(path), "rb") as w:
        ch, rate, n = w.getnchannels(), w.getframerate(), w.getnframes()
        if w.getsampwidth() != PCM16_BYTES:
            return {"decoder": decoder, "file": name, "error": "not 16-bit PCM"}
        raw = w.readframes(n)
    vals = struct.unpack(f"<{len(raw) // PCM16_BYTES}h", raw)
    mono = [sum(vals[i * ch : (i + 1) * ch]) / ch / 32768.0 for i in range(n)]
    return {
        "decoder": decoder,
        "file": name,
        "sample_rate": rate,
        "length_samples": n,
        "clicks": detect_clicks(mono),
    }


def expected() -> list[Vector]:
    doc: dict[str, Any] = json.loads((VEC / "expected.json").read_text())
    return doc["vectors"]


def run_symphonia(vectors: list[Vector]) -> list[Measurement]:
    res: list[Measurement] = []
    for v in vectors:
        r = subprocess.run(
            [BIN, "measure", VEC / v["file"]],
            capture_output=True,
            text=True,
            check=False,
        )
        res.append(json.loads(r.stdout))
    return res


def run_ffmpeg(vectors: list[Vector]) -> list[Measurement]:
    res: list[Measurement] = []
    ffmpeg = tool("ffmpeg")
    with tempfile.TemporaryDirectory() as t:
        for v in vectors:
            out = Path(t) / "o.wav"
            r = subprocess.run(
                [
                    ffmpeg,
                    "-v",
                    "error",
                    "-y",
                    "-i",
                    VEC / v["file"],
                    "-f",
                    "wav",
                    "-acodec",
                    "pcm_s16le",
                    out,
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            res.append(
                measure_wav("ffmpeg", v["file"], out)
                if r.returncode == 0
                else {
                    "decoder": "ffmpeg",
                    "file": v["file"],
                    "error": r.stderr.strip()[:ERROR_LIMIT],
                }
            )
    return res


SWIFT = r"""
import AVFoundation
let a = CommandLine.arguments
let outDir = a[1]
for p in a.dropFirst(2) {
  let url = URL(fileURLWithPath: p)
  let name = url.lastPathComponent
  do {
    let f = try AVAudioFile(forReading: url, commonFormat: .pcmFormatInt16, interleaved: true)
    let o = try AVAudioFile(forWriting: URL(fileURLWithPath: outDir + "/avf-" + name + ".wav"),
      settings: [AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: f.processingFormat.sampleRate,
                 AVNumberOfChannelsKey: f.processingFormat.channelCount, AVLinearPCMBitDepthKey: 16,
                 AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false],
      commonFormat: .pcmFormatInt16, interleaved: true)
    let buf = AVAudioPCMBuffer(pcmFormat: f.processingFormat, frameCapacity: 4096)!
    while f.framePosition < f.length {
      try f.read(into: buf)
      if buf.frameLength == 0 { break }
      try o.write(from: buf)
    }
  } catch { print("ERR \(name): \(error)") }
}
"""


def coreaudio_measurement(
    v: Vector, tag: str, sub: str, label: str, t: Path, osver: str
) -> Measurement:
    name = v["file"]
    p = t / sub / ((name if sub == "af" else "avf-" + name) + ".wav")
    if p.exists() and p.stat().st_size > WAV_HEADER_BYTES:
        r = measure_wav(tag, name, p)
    else:
        err = ""
        ep = t / "af" / (name + ".err")
        if sub == "af" and ep.exists():
            lines = ep.read_text().strip().splitlines()[-1:] or [""]
            err = lines[0]
        r = {
            "decoder": tag,
            "file": name,
            "error": err or f"{label} produced no output",
        }
    r["macos"] = osver
    return r


def run_coreaudio(vectors: list[Vector]) -> list[Measurement]:
    ssh = shlex.split(os.environ["OA_MAC_SSH"])
    tar = tool("tar")

    def remote(cmd: str, *, text: bool = False) -> subprocess.CompletedProcess[Any]:
        return subprocess.run([*ssh, cmd], capture_output=True, check=False, text=text)

    d = remote("mktemp -d -t oa-vectors.XXXXXX", text=True).stdout.strip()
    if not Path(d).name.startswith(FOUND_PREFIX):
        raise RuntimeError(d)
    res: list[Measurement] = []
    try:
        names = [v["file"] for v in vectors]
        packed = subprocess.run(
            [tar, "-C", VEC, "-cf", "-", *names], capture_output=True, check=False
        ).stdout
        _ = subprocess.run([*ssh, f"cd {d} && tar -xf -"], input=packed, check=True)
        _ = subprocess.run(
            [*ssh, f"cat > {d}/avf.swift"], input=SWIFT.encode(), check=True
        )
        listing = " ".join(names)
        sh = (
            f"cd {d} && mkdir -p af avf && "
            + f'for f in {listing}; do afconvert -f WAVE -d LEI16 "$f" "af/$f.wav" 2>"af/$f.err"; done; '
            + f"swiftc -O avf.swift -o avfbin >/dev/null 2>swiftc.err; ./avfbin avf {listing} 2>&1 | head -20; "
            + "sw_vers -productVersion; tar -cf - af avf"
        )
        out = subprocess.run([*ssh, sh], capture_output=True, check=False).stdout
        # stdout = text lines, then the tar stream; split at the first tar header ('af/')
        cut = out.find(b"af/")
        text, tarb = out[:cut].decode(errors="replace"), out[cut:]
        osver = [ln for ln in text.splitlines() if ln[:1].isdigit()][-1:] or ["?"]
        with tempfile.TemporaryDirectory() as t:
            _ = subprocess.run([tar, "-C", t, "-xf", "-"], input=tarb, check=True)
            for v in vectors:
                for tag, sub, label in (
                    ("coreaudio-afconvert", "af", "afconvert"),
                    ("coreaudio-avfoundation", "avf", "AVAudioFile"),
                ):
                    res.append(
                        coreaudio_measurement(v, tag, sub, label, Path(t), osver[0])
                    )
    finally:
        _ = remote(f"rm -rf {d}")
    return res


RUNNERS: dict[str, Callable[[list[Vector]], list[Measurement]]] = {
    "symphonia": run_symphonia,
    "ffmpeg": run_ffmpeg,
    "coreaudio": run_coreaudio,
}
ORDER = ["symphonia", "ffmpeg", "coreaudio-afconvert", "coreaudio-avfoundation"]


def result_cell(m: Measurement | None, v: Vector) -> str:
    if not m:
        return "n/a"
    if "error" in m:
        return "unsupported: " + m["error"][:CELL_ERROR_LIMIT].replace("|", "/")
    rate = v["sample_rate"]
    diffs = [c - w for c, w in zip(m["clicks"], v["spec_click_samples"], strict=False)]
    if len(m["clicks"]) != len(v["spec_click_samples"]):
        return f"found {len(m['clicks'])} clicks"
    d0 = diffs[0]
    s = f"{round(d0):+d} smp ({round(d0) / rate * 1000:+.1f} ms)"
    if max(diffs) - min(diffs) > SPREAD_LIMIT:
        s += f", spread {max(diffs) - min(diffs):.0f}"
    if v["spec_length_samples"] is not None:
        s += f"; len {m['length_samples'] - v['spec_length_samples']:+d}"
    return s


REKORDBOX_SECTION = """
## Rekordbox

**UNMEASURED.** Rekordbox's offsets from `gapless-v1` have not been measured yet. Until the click-vector XML from `tools/openanalysis-convert/timing/REKORDBOX-TIMING.md` exists, `openanalysis-convert` uses the offsets Hypnosis applies for its symphonia decoder (Hypnosis `docs/openanalysis.md`), chosen from the file's header (`tools/openanalysis-convert/src/rekordbox.rs`, `offset_samples`):

| File header | Assumed Rekordbox offset (samples) |
|---|---|
| WAV, FLAC, AIFF, Ogg | 0 |
| MP3, Xing/Info frame with a trusted LAME extension | 0 |
| MP3, no Xing/Info frame or an untrusted extension | 529 |
| MP4 with an edit list | the first non-empty entry's `media_time` |
| MP4, no edit list, `iTunSMPB` | its priming field |
| MP4, neither | 0 |

Not covered by Hypnosis's table, so most likely to be wrong: MP3 with only an `iTunSMPB` (the spec removes priming + 529; the table says 529) and an MP3 whose extension is trusted only by its CRC. Once the XML is exported, `cargo run -p openanalysis-vectors -- rekordbox tools/openanalysis-convert/timing/rekordbox-clicks.xml vectors` prints the measured offset per file (assumed offset plus the residual); replace this section with that table. A cue placed by hand carries its own placement error, so round each measurement to the nearest offset the header explains.
"""

SERATO_SECTION = """
## Serato

**UNMEASURED.** Serato's offsets from `gapless-v1` have not been measured: the timing session in `tools/openanalysis-convert/timing/SERATO-TIMING.md` is skipped for now. `openanalysis-convert` uses Mixxx's `guessTimingOffsetMillis` where it applies (`tools/openanalysis-convert/src/serato/mod.rs`, `offset_ms`). Mixxx's numbers are relative to CoreAudio, whose clock equals `gapless-v1` on every vector above; Serato's position = spec position minus the offset.

| File | Assumed Serato offset (ms) | Status |
|---|---|---|
| MP3, Xing/Info frame with a trusted LAME extension | 12 | UNMEASURED; guessed to be Mixxx's case A |
| MP3, any other header | 60 | UNMEASURED; guessed to be Mixxx's cases C and D. Mixxx also has a 40 ms case B that the probe cannot tell apart |
| FLAC, AIFF, WAV, Ogg | 0 | UNMEASURED; Mixxx applies nothing |
| M4A (every header case) | 0 | UNMEASURED; Mixxx applies nothing |

The session decides the real numbers and whether `HeaderCase` needs a split for MP3 (Mixxx tells four cases apart, the probe two).
"""

TRAKTOR_SECTION = """
## Traktor

**UNMEASURED.** Traktor's offsets from `gapless-v1` have not been measured, and Traktor is closed, so there is no source to read them from. `openanalysis-convert` uses the one published measurement it could find: the dub project's notes (`docs/spec/LIBRARY-FORMATS.md`, "Traktor's MP3 timeline is one frame later"), checked there on 20 MP3s against hand-tapped beats (+1.4 ms residual). Chosen from the file's header (`tools/openanalysis-convert/src/traktor.rs`, `offset_samples`):

| File | Assumed Traktor offset (samples) |
|---|---|
| MP3 whose first frame is a Xing, Info or VBRI header | 1152 (one frame, 26.1 ms at 44.1 kHz) |
| MP3 with no header frame | 0 |
| WAV, FLAC, AIFF, Ogg | 0 (dub saw AIFF within 4 ms) |
| MP4/M4A | 0 (no evidence either way) |

Most likely to be wrong: MP3 with a header frame but no trusted LAME extension, and all MP4/M4A. `tools/openanalysis-convert/timing/TRAKTOR-TIMING.md` is the click checklist; replace this section with the measured table once it has been run.
"""

VIRTUALDJ_SECTION = """
## VirtualDJ

**UNMEASURED.** VirtualDJ's offsets from `gapless-v1` have not been measured with the click vectors. `openanalysis-convert` assumes none: a VirtualDJ position in seconds is a `gapless-v1` position for every container (`tools/openanalysis-convert/src/virtualdj.rs`, `to_gapless`). The only evidence is a third party's: Surco's measurements of VirtualDJ 8.5 on macOS (https://github.com/surco-app/surco, `docs/virtualdj-medidas.md`) found VirtualDJ's own analysis (`Scan Phase`, the automix `realStart` point) identical to within 0.11 ms across the same song as MP3, FLAC, WAV, AIFF and AAC/M4A, and its beat grid within 4.7 ms of Surco's in all five. That shows VirtualDJ treats the five containers alike; it does not show that its clock is `gapless-v1`, which is a claim about where time 0 sits in an MP3 or an AAC file. `tools/openanalysis-convert/timing/VIRTUALDJ-TIMING.md` is the checklist that settles it.
"""

MIXXX_SECTION = """
## Mixxx

Mixxx's frame `f` is the decoder's output sample `f`. On macOS it decodes MP3, AAC/M4A and the other formats through CoreAudio's `ExtAudioFile` (`soundsourcecoreaudio.cpp`; provider priority "Higher" for every type it supports) and starts its index range at `kAudioConverterPrimeInfo.leadingFrames`. `scripts/measure-extaudiofile.swift` reads each vector through `ExtAudioFile` the way Mixxx does and reports the first click, the file length and that prime info.

Measured on macOS 26 (Darwin 27.2): for every vector, `leadingFrames` is 0 and the first click is where `gapless-v1` puts it (`expected.json`), including the MP3 and M4A files with priming, with a LAME tag, without one and with only `iTunSMPB`. So the Mixxx adapter applies no offset on macOS.

| Vector | First click in `ExtAudioFile` frames | `gapless-v1` first click | Offset |
|---|---|---|---|
| `click-44k.flac`, `click-44k.wav` | 2156 | 2205 | 0 |
| `click-lame-header.mp3`, `click-lame-badcrc.mp3`, `click-lame-mixedcase.mp3`, `click-lavc.mp3`, `click-itunsmpb.mp3` | 2156 | 2205 | 0 |
| `click-no-header.mp3`, `click-xing-no-lame.mp3` | 2732 | 2781 | 0 |
| `click-aac-apple.m4a` | 2155 | 2205 | 0 |
| `click-aac-editlist.m4a`, `click-aac-itunsmpb.m4a`, `click-aac-editlist-itunsmpb.m4a` | 2156 | 2205 | 0 |
| `click-48k.opus` | 2355 | 2400 | 0 |

The first click here is the first frame above 0.1 in amplitude, which sits 45 to 50 frames before the nominal click position in every file alike (the click starts as a ramp), so the offset is read as the difference to the matching `expected.json` entry: 0 within one frame for every vector. Exact peak positions would need a finer threshold; the 529 and 1105 sample shifts the other decoders show above would be visible at this resolution.

**UNMEASURED:** Mixxx on Windows (Media Foundation) and Linux (libmad for MP3, FAAD2 for M4A). The adapter does not correct for them.
"""


def render(meas: list[Measurement], vectors: list[Vector]) -> str:
    by = {(m["decoder"], m["file"]): m for m in meas}
    decs = [d for d in ORDER if any(k[0] == d for k in by)]
    lines = [
        "# Timing results",
        "",
        "Generated by `scripts/measure-decoders.py` from `vectors/measurements.json`. Offset = measured click position "
        + "minus the `gapless-v1` position in `expected.json` (samples, and ms at the file's rate). "
        + "Positive = the decoder puts the click later than the spec. Length offset = decoded frames minus the spec length "
        + "(blank where the spec does not fix a length).",
        "",
    ]
    hdr = "| Vector | Spec first click | " + " | ".join(decs) + " |"
    lines += [hdr, "|" + "---|" * (len(decs) + 2)]
    for v in vectors:
        cells = [result_cell(by.get((d, v["file"])), v) for d in decs]
        lines.append(
            f"| `{v['file']}` | {v['spec_click_samples'][0]} | "
            + " | ".join(cells)
            + " |"
        )
    macs = sorted({str(m["macos"]) for m in meas if m.get("macos")})
    lines += [
        "",
        "Decoders: symphonia 0.5.5 (gapless on); ffmpeg "
        + os.environ.get("OA_FFMPEG_VERSION", "")
        + (f"; CoreAudio on macOS {', '.join(macs)}" if macs else "")
        + ".",
    ]
    return "\n".join(lines) + "\n"


def render_apps() -> str:
    """Per-app timing sections (tools layer); they hold no decoder measurements."""
    head = (
        "# Per-app timing results\n\n"
        "How each DJ app's positions relate to `gapless-v1`, as measured or assumed by `openanalysis-convert`. "
        "Generated by `scripts/measure-decoders.py`; the decoder measurements are in `vectors/RESULTS.md`.\n"
    )
    return head + "".join(
        "\n" + s.strip("\n") + "\n"
        for s in (
            REKORDBOX_SECTION,
            SERATO_SECTION,
            TRAKTOR_SECTION,
            VIRTUALDJ_SECTION,
            MIXXX_SECTION,
        )
    )


def main() -> None:
    want = sys.argv[1:] or ["symphonia", "ffmpeg"]
    vectors = expected()
    path = VEC / "measurements.json"
    old: list[Measurement] = json.loads(path.read_text()) if path.exists() else []
    new: list[Measurement] = []
    for w in want:
        new += RUNNERS[w](vectors)
    got = {m["decoder"] for m in new}
    meas = [m for m in old if m["decoder"] not in got] + new
    meas.sort(
        key=lambda m: (
            ORDER.index(m["decoder"]) if m["decoder"] in ORDER else len(ORDER) + 5,
            m["file"],
        )
    )
    _ = path.write_text(json.dumps(meas, indent=1) + "\n")
    md = render(meas, vectors)
    _ = (VEC / "RESULTS.md").write_text(md)
    _ = (APPS / "RESULTS.md").write_text(render_apps())
    _ = sys.stdout.write(md + "\n")


if __name__ == "__main__":
    main()
