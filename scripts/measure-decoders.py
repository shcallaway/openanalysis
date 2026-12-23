#!/usr/bin/env python3
"""Measure where each decoder puts the clicks of vectors/*, and render the per-format table.

  scripts/measure-decoders.py symphonia ffmpeg          # sandbox / CI style run
  OA_MAC_SSH='ssh -i key user@mac' scripts/measure-decoders.py coreaudio

Results are merged into vectors/measurements.json (only the decoders named are updated), then
vectors/RESULTS.md is regenerated from it. Offsets are measured click position minus the spec
position in vectors/expected.json, in samples (and ms at the file's sample rate); a positive
offset means the decoder output puts the click later than gapless-v1 says.

Decoders:
  symphonia   target/debug/oa-vectors measure (symphonia 0.5.x, gapless on, as DJC decodes)
  ffmpeg      ffmpeg -i f -f wav -acodec pcm_s16le (default gapless behaviour)
  coreaudio   afconvert -> 16-bit WAV, and AVAudioFile (AVFoundation) -> WAV, run over SSH on a
              Mac in a temp dir that is deleted afterwards. OA_MAC_SSH is the ssh command prefix
              including user@host; nothing else is touched on the Mac.
Stdlib only. The click detector is a port of detect_clicks() in crates/openanalysis-vectors.
"""

import json
import os
import shlex
import struct
import subprocess
import sys
import tempfile
import wave

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
VEC = os.path.join(ROOT, "vectors")
BIN = os.path.join(ROOT, "target", "debug", "oa-vectors")


def detect_clicks(x):
    peak = max((abs(v) for v in x), default=0.0)
    if peak == 0:
        return []
    claimed = bytearray(len(x))
    ax = [abs(v) for v in x]
    out = []
    while len(out) < 16:
        best, bi = 0.0, -1
        for i, v in enumerate(ax):
            if not claimed[i] and v > best:
                best, bi = v, i
        if bi < 0 or best < 0.1 * peak:
            break
        lo, hi = max(bi - 400, 0), min(bi + 400, len(x) - 1)
        num = den = 0.0
        for i in range(lo, hi + 1):
            e = x[i] * x[i]
            num += e * i
            den += e
        out.append(round(num / den, 1))
        for i in range(max(bi - 4000, 0), min(bi + 4000, len(x) - 1) + 1):
            claimed[i] = 1
    return sorted(out)


def measure_wav(decoder, name, path):
    with wave.open(path, "rb") as w:
        ch, rate, n = w.getnchannels(), w.getframerate(), w.getnframes()
        if w.getsampwidth() != 2:
            return {"decoder": decoder, "file": name, "error": "not 16-bit PCM"}
        raw = w.readframes(n)
    vals = struct.unpack("<%dh" % (len(raw) // 2), raw)
    mono = [sum(vals[i * ch : (i + 1) * ch]) / ch / 32768.0 for i in range(n)]
    return {
        "decoder": decoder,
        "file": name,
        "sample_rate": rate,
        "length_samples": n,
        "clicks": detect_clicks(mono),
    }


def expected():
    return json.load(open(os.path.join(VEC, "expected.json")))["vectors"]


def run_symphonia(vectors):
    res = []
    for v in vectors:
        r = subprocess.run(
            [BIN, "measure", os.path.join(VEC, v["file"])],
            capture_output=True,
            text=True,
        )
        res.append(json.loads(r.stdout))
    return res


def run_ffmpeg(vectors):
    res = []
    with tempfile.TemporaryDirectory() as t:
        for v in vectors:
            out = os.path.join(t, "o.wav")
            r = subprocess.run(
                [
                    "ffmpeg",
                    "-v",
                    "error",
                    "-y",
                    "-i",
                    os.path.join(VEC, v["file"]),
                    "-f",
                    "wav",
                    "-acodec",
                    "pcm_s16le",
                    out,
                ],
                capture_output=True,
                text=True,
            )
            res.append(
                measure_wav("ffmpeg", v["file"], out)
                if r.returncode == 0
                else {
                    "decoder": "ffmpeg",
                    "file": v["file"],
                    "error": r.stderr.strip()[:200],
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


def run_coreaudio(vectors):
    ssh = shlex.split(os.environ["OA_MAC_SSH"])

    def remote(cmd, **kw):
        return subprocess.run(ssh + [cmd], capture_output=True, **kw)

    d = remote("mktemp -d /tmp/oa-vectors.XXXXXX", text=True).stdout.strip()
    assert d.startswith("/tmp/oa-vectors."), d
    res = []
    try:
        names = [v["file"] for v in vectors]
        tar = subprocess.run(
            ["tar", "-C", VEC, "-cf", "-"] + names, capture_output=True
        ).stdout
        subprocess.run(ssh + [f"cd {d} && tar -xf -"], input=tar, check=True)
        subprocess.run(ssh + [f"cat > {d}/avf.swift"], input=SWIFT.encode(), check=True)
        sh = (
            "cd %s && mkdir -p af avf && " % d
            + 'for f in %s; do afconvert -f WAVE -d LEI16 "$f" "af/$f.wav" 2>"af/$f.err"; done; '
            % " ".join(names)
            + "swiftc -O avf.swift -o avfbin >/dev/null 2>swiftc.err; ./avfbin avf %s 2>&1 | head -20; "
            % " ".join(names)
            + "sw_vers -productVersion; tar -cf - af avf"
        )
        out = subprocess.run(ssh + [sh], capture_output=True).stdout
        # stdout = text lines, then the tar stream; split at the first tar header ('af/')
        cut = out.find(b"af/")
        text, tarb = out[:cut].decode(errors="replace"), out[cut:]
        osver = [l for l in text.splitlines() if l[:1].isdigit()][-1:] or ["?"]
        with tempfile.TemporaryDirectory() as t:
            subprocess.run(["tar", "-C", t, "-xf", "-"], input=tarb, check=True)
            for v in vectors:
                for tag, sub, label in (
                    ("coreaudio-afconvert", "af", "afconvert"),
                    ("coreaudio-avfoundation", "avf", "AVAudioFile"),
                ):
                    p = os.path.join(
                        t,
                        sub,
                        (v["file"] if sub == "af" else "avf-" + v["file"]) + ".wav",
                    )
                    if os.path.exists(p) and os.path.getsize(p) > 44:
                        r = measure_wav(tag, v["file"], p)
                    else:
                        err = ""
                        ep = os.path.join(t, "af", v["file"] + ".err")
                        if sub == "af" and os.path.exists(ep):
                            err = open(ep).read().strip().splitlines()[-1:] or [""]
                            err = err[0]
                        r = {
                            "decoder": tag,
                            "file": v["file"],
                            "error": err or f"{label} produced no output",
                        }
                    r["macos"] = osver[0]
                    res.append(r)
    finally:
        remote(f"rm -rf {d}")
    return res


RUNNERS = {"symphonia": run_symphonia, "ffmpeg": run_ffmpeg, "coreaudio": run_coreaudio}
ORDER = ["symphonia", "ffmpeg", "coreaudio-afconvert", "coreaudio-avfoundation"]


def render(meas, vectors):
    by = {(m["decoder"], m["file"]): m for m in meas}
    decs = [d for d in ORDER if any(k[0] == d for k in by)]
    lines = [
        "# Timing results",
        "",
        "Generated by `scripts/measure-decoders.py` from `vectors/measurements.json`. Offset = measured click position "
        "minus the `gapless-v1` position in `expected.json` (samples, and ms at the file's rate). "
        "Positive = the decoder puts the click later than the spec. Length offset = decoded frames minus the spec length "
        "(blank where the spec does not fix a length).",
        "",
    ]
    hdr = "| Vector | Spec first click | " + " | ".join(decs) + " |"
    lines += [hdr, "|" + "---|" * (len(decs) + 2)]
    for v in vectors:
        cells = []
        for d in decs:
            m = by.get((d, v["file"]))
            if not m:
                cells.append("n/a")
            elif "error" in m:
                cells.append("unsupported: " + m["error"][:60].replace("|", "/"))
            else:
                rate = v["sample_rate"]
                diffs = [c - w for c, w in zip(m["clicks"], v["spec_click_samples"])]
                if len(m["clicks"]) != len(v["spec_click_samples"]):
                    cells.append(f"found {len(m['clicks'])} clicks")
                    continue
                d0 = diffs[0]
                s = f"{round(d0):+d} smp ({round(d0) / rate * 1000:+.1f} ms)"
                if max(diffs) - min(diffs) > 2:
                    s += f", spread {max(diffs) - min(diffs):.0f}"
                if v["spec_length_samples"] is not None:
                    s += f"; len {m['length_samples'] - v['spec_length_samples']:+d}"
                cells.append(s)
        lines.append(
            f"| `{v['file']}` | {v['spec_click_samples'][0]} | "
            + " | ".join(cells)
            + " |"
        )
    macs = sorted({m.get("macos") for m in meas if m.get("macos")})
    lines += [
        "",
        "Decoders: symphonia 0.5.5 (gapless on); ffmpeg "
        + os.environ.get("OA_FFMPEG_VERSION", "")
        + (f"; CoreAudio on macOS {', '.join(macs)}" if macs else "")
        + ".",
    ]
    return "\n".join(lines) + "\n"


def main():
    want = sys.argv[1:] or ["symphonia", "ffmpeg"]
    vectors = expected()
    path = os.path.join(VEC, "measurements.json")
    old = json.load(open(path)) if os.path.exists(path) else []
    new = []
    for w in want:
        new += RUNNERS[w](vectors)
    got = {m["decoder"] for m in new}
    meas = [m for m in old if m["decoder"] not in got] + new
    meas.sort(
        key=lambda m: (
            ORDER.index(m["decoder"]) if m["decoder"] in ORDER else 9,
            m["file"],
        )
    )
    json.dump(meas, open(path, "w"), indent=1)
    open(path, "a").write("\n")
    md = render(meas, vectors)
    open(os.path.join(VEC, "RESULTS.md"), "w").write(md)
    print(md)


if __name__ == "__main__":
    main()
