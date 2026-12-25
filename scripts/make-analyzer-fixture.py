#!/usr/bin/env python3
"""Writes a short synthetic dance loop (mono 16-bit WAV, standard library only) for the
analyzer smoke test: 128 BPM in 4/4, kicks on every beat (the first of each bar louder),
hats on the off-beats, a bass line and an A minor chord. The first beat falls at 0.100 s,
so the expected grid is 128 BPM with a first downbeat at 0.100 s and the key is A:minor."""

import math
import struct
import sys
import wave

RATE = 44100
BPM = 128.0
FIRST_BEAT = 0.100
SECONDS = 24.0


def main(path: str) -> None:
    n = int(RATE * SECONDS)
    out = [0.0] * n
    beat = 60.0 / BPM
    seed = 12345
    k = 0
    while True:
        t0 = FIRST_BEAT + k * beat
        if t0 >= SECONDS:
            break
        start = int(t0 * RATE)
        gain = 0.9 if k % 4 == 0 else 0.7
        phase = 0.0
        for i in range(int(0.18 * RATE)):
            if start + i >= n:
                break
            t = i / RATE
            freq = 50.0 + 110.0 * math.exp(-t * 28.0)
            phase += 2 * math.pi * freq / RATE
            out[start + i] += gain * math.sin(phase) * math.exp(-t * 14.0)
        # Off-beat hat: a short burst of deterministic noise.
        hat = int((t0 + beat / 2) * RATE)
        for i in range(int(0.04 * RATE)):
            if hat + i >= n:
                break
            seed = (seed * 1103515245 + 12345) & 0x7FFFFFFF
            noise = (seed / 0x7FFFFFFF) * 2 - 1
            out[hat + i] += 0.18 * noise * math.exp(-i / RATE * 90.0)
        k += 1
    # Bass note A1 under the whole loop and a sustained A minor chord (A3 C4 E4).
    for i in range(n):
        t = i / RATE
        s = 0.12 * math.sin(2 * math.pi * 55.0 * t)
        for f in (220.0, 261.63, 329.63):
            s += 0.05 * math.sin(2 * math.pi * f * t)
        out[i] += s
    peak = max(abs(v) for v in out) or 1.0
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(
            b"".join(struct.pack("<h", int(v / peak * 0.9 * 32767)) for v in out)
        )


if __name__ == "__main__":
    main(sys.argv[1])
