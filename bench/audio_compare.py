#!/usr/bin/env python3
"""Test-time comparison of limetools' audio module with FFmpeg.

Never shipped and never a dependency of the module: FFmpeg (its atempo,
rubberband, loudnorm and ebur128 filters, and swresample/soxr) is used here
only as a reference, through its command line, on the same files. Needs
python3 with numpy, and ffmpeg on PATH (skips what is missing).

  cargo build --profile bench -p limetools-audio --example audiotool
  python3 bench/audio_compare.py stretch [FILE.wav ...]   # quality + speed tables
  python3 bench/audio_compare.py loudness [FILE.wav ...]  # vs ebur128, loudnorm
  python3 bench/audio_compare.py resample                 # vs swr and soxr

Synthetic signals (tone, chord, drums, speech-like) are made here; extra
WAV files given on the command line are added to the "real" rows. Prints
Markdown tables.
"""

import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "bench" / "out" / "audio"
TOOL = ROOT / "target" / "release" / "examples" / "audiotool"
RATE = 44100
FFMPEG = shutil.which("ffmpeg")


# ---------------------------------------------------------------- WAV I/O

def read_wav(path):
    b = Path(path).read_bytes()
    assert b[:4] == b"RIFF" and b[8:12] == b"WAVE"
    o = 12
    fmt = ch = rate = bits = 0
    while o + 8 <= len(b):
        cid, n = b[o:o + 4], int.from_bytes(b[o + 4:o + 8], "little")
        if cid == b"fmt ":
            fmt = int.from_bytes(b[o + 8:o + 10], "little")
            ch = int.from_bytes(b[o + 10:o + 12], "little")
            rate = int.from_bytes(b[o + 12:o + 16], "little")
            bits = int.from_bytes(b[o + 22:o + 24], "little")
            if fmt == 0xFFFE:
                fmt = int.from_bytes(b[o + 32:o + 34], "little")
        elif cid == b"data":
            d = b[o + 8:o + 8 + n]
            if fmt == 3 and bits == 32:
                x = np.frombuffer(d, "<f4")
            elif fmt == 1 and bits == 16:
                x = np.frombuffer(d, "<i2") / 32768.0
            elif fmt == 1 and bits == 32:
                x = np.frombuffer(d, "<i4") / 2147483648.0
            elif fmt == 1 and bits == 24:
                a = np.frombuffer(d, np.uint8).reshape(-1, 3).astype(np.int32)
                x = ((a[:, 0] << 8 | a[:, 1] << 16 | a[:, 2] << 24) >> 8) / 8388608.0
            else:
                raise ValueError(f"WAV format {fmt}/{bits}")
            x = x[: len(x) // ch * ch]
            return x.reshape(-1, ch).T.astype(np.float64), rate
        o += 8 + n + (n & 1)
    raise ValueError("no data")


def write_wav(path, x, rate):
    x = np.atleast_2d(np.asarray(x, np.float32))
    data = x.T.astype("<f4").tobytes()
    ch = x.shape[0]
    hdr = b"RIFF" + (36 + len(data)).to_bytes(4, "little") + b"WAVEfmt " + (16).to_bytes(4, "little")
    hdr += (3).to_bytes(2, "little") + ch.to_bytes(2, "little") + rate.to_bytes(4, "little")
    hdr += (rate * ch * 4).to_bytes(4, "little") + (ch * 4).to_bytes(2, "little") + (32).to_bytes(2, "little")
    hdr += b"data" + len(data).to_bytes(4, "little")
    Path(path).write_bytes(hdr + data)


# ---------------------------------------------------------------- signals

def t_axis(sec, rate=RATE):
    return np.arange(int(sec * rate)) / rate


def sig_tone(sec=20):
    t = t_axis(sec)
    x = 0.4 * np.sin(2 * np.pi * 440 * t)
    return np.stack([x, x])


def sig_chord(sec=20):
    t = t_axis(sec)
    x = np.zeros_like(t)
    for f in (261.63, 329.63, 392.0):
        for h in range(1, 6):
            x += 0.08 / h * np.sin(2 * np.pi * f * h * t + h)
    return np.stack([x, 0.8 * x])


def sig_drums(sec=20, period=0.5):
    rng = np.random.default_rng(7)
    t = t_axis(sec)
    x = 0.05 * np.sin(2 * np.pi * 110 * t)
    onsets = np.arange(0.25, sec - 0.5, period)
    for o in onsets:
        i = int(o * RATE)
        n = int(0.12 * RATE)
        env = np.exp(-np.arange(n) / (0.025 * RATE))
        x[i:i + n] += 0.6 * env * rng.standard_normal(n)
    return np.stack([x, x]), onsets


def sig_speechlike(sec=20):
    # A glottal pulse train with a gliding pitch through formant-like
    # resonances, cut into syllables: speech's structure without a voice.
    rng = np.random.default_rng(3)
    t = t_axis(sec)
    f0 = 120 + 30 * np.sin(2 * np.pi * 0.7 * t)
    phase = np.cumsum(2 * np.pi * f0 / RATE)
    src = np.zeros_like(t)
    for h in range(1, 30):
        src += np.sin(h * phase) / h
    spec = np.fft.rfft(src)
    f = np.fft.rfftfreq(len(src), 1 / RATE)
    shape = sum(np.exp(-0.5 * ((f - fc) / bw) ** 2) for fc, bw in ((500, 120), (1500, 200), (2500, 300)))
    x = np.fft.irfft(spec * (0.05 + shape), len(src))
    gate = np.zeros_like(t)
    s = 0.1
    while s < sec - 0.4:
        d = rng.uniform(0.12, 0.3)
        i, j = int(s * RATE), int((s + d) * RATE)
        gate[i:j] = np.hanning(j - i)
        s += d + rng.uniform(0.03, 0.15)
    x = x * gate
    x = 0.5 * x / np.max(np.abs(x))
    return np.stack([x, x])


def flite_speech():
    if not shutil.which("flite"):
        return None
    p = OUT / "flite.wav"
    if not p.exists():
        txt = ("The quick brown fox jumps over the lazy dog. Speech should stay clear when it is "
               "slowed down or sped up, without echoes, warbling or a metallic sound. "
               "Every consonant matters: peter piper picked a peck of pickled peppers.")
        subprocess.run(["flite", "-t", txt, "-o", str(OUT / "flite-raw.wav")], check=True)
        x, r = read_wav(OUT / "flite-raw.wav")
        write_wav(OUT / "flite-mono.wav", x, r)
        # To 44.1 kHz stereo with FFmpeg's soxr (reference quality).
        subprocess.run([FFMPEG, "-v", "error", "-y", "-i", str(OUT / "flite-mono.wav"), "-af",
                        "aresample=44100:resampler=soxr:precision=28", "-ac", "2", "-c:a", "pcm_f32le", str(p)],
                       check=True)
    return p


# ---------------------------------------------------------------- engines

def run(cmd):
    t = time.perf_counter()
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"{cmd[0]} failed: {r.stderr[-400:]}")
    return time.perf_counter() - t, r


def atempo_chain(s):
    parts = []
    while s > 2.0:
        parts.append("atempo=2.0")
        s /= 2.0
    while s < 0.5:
        parts.append("atempo=0.5")
        s /= 0.5
    parts.append(f"atempo={s:.6f}")
    return ",".join(parts)


def stretch(engine, src, speed, dst):
    if engine in ("vocoder", "wsola"):
        sec, r = run([str(TOOL), "stretch", str(src), str(dst), str(speed), "--method", engine])
        ms = float(r.stderr.split()[1])
        return sec, ms / 1000
    if engine == "atempo":
        f = atempo_chain(speed)
    elif engine == "rubberband":
        f = f"rubberband=tempo={speed}"
    elif engine == "rubberband-together":
        f = f"rubberband=tempo={speed}:channels=together"
    else:
        raise ValueError(engine)
    sec, _ = run([FFMPEG, "-v", "error", "-y", "-i", str(src), "-af", f, "-c:a", "pcm_f32le", str(dst)])
    return sec, None


# ---------------------------------------------------------------- metrics

def stft_db(x, n=2048, hop=512):
    w = np.hanning(n)
    frames = 1 + (len(x) - n) // hop
    idx = np.arange(n)[None, :] + hop * np.arange(frames)[:, None]
    s = np.abs(np.fft.rfft(x[idx] * w, axis=1))
    return 20 * np.log10(s + 1e-9)


def warped_lsd(x, y, speed, n=2048, hop=512):
    """Mean log-spectral distance between each output frame and the input
    frame at the matching (time-scaled) position, over bins within 60 dB of
    the input frame's maximum. Lower is better; 0 is identical."""
    X = stft_db(x.mean(0), n, hop)
    Y = stft_db(y.mean(0), n, hop)
    out = []
    for j in range(Y.shape[0]):
        pos = j * speed
        i = int(pos)
        if i + 1 >= X.shape[0]:
            break
        f = pos - i
        ref = (1 - f) * X[i] + f * X[i + 1]
        top = ref.max()
        if top < -60:
            continue
        mask = ref > top - 60
        a = np.maximum(ref[mask], top - 60)
        b = np.maximum(Y[j][mask], top - 60)
        out.append(np.sqrt(np.mean((a - b) ** 2)))
    return float(np.mean(out))


def pitch_cents(y, f_ref=440.0):
    x = y.mean(0)
    mid = x[len(x) // 4: 3 * len(x) // 4]
    n = len(mid)
    s = np.abs(np.fft.rfft(mid * np.hanning(n), 8 * n))
    f = np.fft.rfftfreq(8 * n, 1 / RATE)
    band = (f > f_ref * 0.8) & (f < f_ref * 1.2)
    k = np.argmax(np.where(band, s, 0))
    a, b, c = np.log(s[k - 1:k + 2] + 1e-12)
    d = 0.5 * (a - c) / (a - 2 * b + c)
    fp = (k + d) * RATE / (8 * n)
    return 1200 * np.log2(fp / f_ref)


def flutter_db(y):
    x = y.mean(0)
    x = x[len(x) // 5: 4 * len(x) // 5]
    n = int(0.010 * RATE)
    r = np.sqrt(np.mean(x[: len(x) // n * n].reshape(-1, n) ** 2, axis=1))
    return float(np.std(20 * np.log10(r + 1e-9)))


def transient_scores(y, onsets, speed):
    """Pre-echo (energy 2-25 ms before each expected onset relative to
    25 ms after it, dB; lower is better) and how many extra attacks the
    envelope shows (doubled or smeared transients)."""
    x = y.mean(0)
    pre, extra = [], 0
    hop = int(0.002 * RATE)
    env = np.sqrt(np.convolve(x * x, np.ones(hop) / hop, "same"))
    for o in onsets:
        t = int(o / speed * RATE)
        a = x[t - int(0.025 * RATE): t - int(0.002 * RATE)]
        b = x[t: t + int(0.025 * RATE)]
        if len(a) and len(b):
            pre.append(10 * np.log10((np.mean(a * a) + 1e-12) / (np.mean(b * b) + 1e-12)))
    # Attacks: envelope rises by 6 dB within 5 ms, at least 30 ms apart.
    e = 20 * np.log10(env + 1e-6)
    d5 = int(0.005 * RATE)
    rise = e[d5:] - e[:-d5]
    cand = np.where(rise > 6)[0]
    attacks, last = 0, -10 ** 9
    for c in cand:
        if c - last > 0.03 * RATE:
            attacks += 1
        last = c
    expected = sum(1 for o in onsets if o / speed * RATE < len(x) - 0.03 * RATE)
    extra = attacks - expected
    return float(np.mean(pre)), extra


def stereo_drift(x, y):
    """Change of the side/mid energy ratio, dB (0 keeps the image)."""
    def sm(z):
        m = z[0] + z[1]
        s = z[0] - z[1]
        return 10 * np.log10((np.mean(s * s) + 1e-12) / (np.mean(m * m) + 1e-12))
    return float(sm(y) - sm(x))


# ---------------------------------------------------------------- reports

ENGINES = ["vocoder", "wsola", "atempo", "rubberband"]


def cmd_stretch(extra_files):
    OUT.mkdir(parents=True, exist_ok=True)
    engines = ENGINES if FFMPEG else ["vocoder", "wsola"]
    speeds = [0.5, 0.75, 1.25, 1.5, 2.0]
    inputs = {}
    for name, sig in (("tone", sig_tone()), ("chord", sig_chord()), ("speech-like", sig_speechlike())):
        p = OUT / f"{name}.wav"
        write_wav(p, sig, RATE)
        inputs[name] = p
    drums, onsets = sig_drums()
    write_wav(OUT / "drums.wav", drums, RATE)
    inputs["drums"] = OUT / "drums.wav"
    fl = flite_speech() if FFMPEG else None
    if fl:
        inputs["speech (flite)"] = fl
    for f in extra_files:
        inputs[Path(f).stem[:24]] = Path(f)

    rows = {}
    for name, p in inputs.items():
        x, rate = read_wav(p)
        assert rate == RATE, f"{p}: {rate} Hz (convert to 44.1 kHz first)"
        for speed in speeds:
            for e in engines:
                dst = OUT / f"{name.replace(' ', '_')}-{e}-{speed}.wav"
                wall, proc = stretch(e, p, speed, dst)
                y, _ = read_wav(dst)
                want = round(x.shape[1] / speed)
                r = rows.setdefault((name, speed, e), {})
                r["len_err"] = y.shape[1] - want
                r["lsd"] = warped_lsd(x, y, speed)
                r["sec"] = proc if proc is not None else wall
                if name == "tone":
                    r["cents"] = pitch_cents(y)
                if name == "chord":
                    r["flutter"] = flutter_db(y)
                if name == "drums":
                    r["pre"], r["extra"] = transient_scores(y, onsets, speed)
                if x.shape[0] == 2 and name not in ("tone",):
                    r["stereo"] = stereo_drift(x, y)

    def table(title, key, names, fmt, better="lower"):
        print(f"\n### {title} ({better} is better)\n")
        print("| input | speed | " + " | ".join(engines) + " |")
        print("|---|--:|" + "--:|" * len(engines))
        for name in names:
            for s in speeds:
                vals = [rows[(name, s, e)].get(key) for e in engines]
                print(f"| {name} | {s} | " + " | ".join("" if v is None else fmt(v) for v in vals) + " |")

    names = list(inputs)
    table("Time-warped log-spectral distance, dB", "lsd", names, lambda v: f"{v:.2f}")
    table("Pitch error on a 440 Hz tone, cents", "cents", ["tone"], lambda v: f"{v:+.2f}", "closer to 0")
    table("Level flutter on a stationary chord, dB (std of 10 ms RMS)", "flutter", ["chord"], lambda v: f"{v:.3f}")
    table("Pre-echo before drum hits, dB", "pre", ["drums"], lambda v: f"{v:.1f}")
    table("Extra (doubled) attacks on drums", "extra", ["drums"], lambda v: f"{v:+d}", "closer to 0")
    table("Stereo image drift (side/mid change), dB", "stereo", [n for n in names if n != "tone"], lambda v: f"{v:+.2f}", "closer to 0")
    table("Length error, samples", "len_err", names, lambda v: f"{v:+d}", "closer to 0")
    table("Time, s (ours: processing only; FFmpeg: whole CLI run)", "sec", names, lambda v: f"{v:.3f}")

    # One summary: mean LSD per engine over everything.
    print("\n### Mean log-spectral distance over all inputs and speeds\n")
    for e in engines:
        v = [rows[(n, s, e)]["lsd"] for n in names for s in speeds]
        print(f"- {e}: {np.mean(v):.3f} dB")


def ebur128(path):
    r = subprocess.run([FFMPEG, "-hide_banner", "-nostats", "-i", str(path), "-af", "ebur128=peak=true",
                        "-f", "null", "-"], capture_output=True, text=True)
    txt = r.stderr[r.stderr.rfind("Summary:"):]
    def grab(label):
        i = txt.find(label)
        return float(txt[i + len(label):].split()[0]) if i >= 0 else None
    return {"integrated": grab("I:"), "range": grab("LRA:"), "truePeak": grab("Peak:")}


def ours_loudness(path):
    t = time.perf_counter()
    r = subprocess.run([str(TOOL), "loudness", str(path)], capture_output=True, text=True, check=True)
    d = json.loads(r.stdout)
    d["sec"] = float(r.stderr.split()[1]) / 1000
    d["wall"] = time.perf_counter() - t
    return d


def cmd_loudness(extra_files):
    OUT.mkdir(parents=True, exist_ok=True)
    files = [Path(f) for f in extra_files]
    if not files:
        for name, sig in (("chord", sig_chord()), ("speech-like", sig_speechlike()), ("drums", sig_drums()[0])):
            p = OUT / f"{name}.wav"
            write_wav(p, sig, RATE)
            files.append(p)
    print("| file | ours I | ebur128 I | ours LRA | ebur128 LRA | ours TP | ebur128 TP | ours s | ebur128 s |")
    print("|---|--:|--:|--:|--:|--:|--:|--:|--:|")
    for p in files:
        o = ours_loudness(p)
        t = time.perf_counter()
        f = ebur128(p)
        ft = time.perf_counter() - t
        print(f"| {p.stem[:24]} | {o['integrated']:.2f} | {f['integrated']} | {o['range']:.2f} | {f['range']} | "
              f"{o['truePeak']:.2f} | {f['truePeak']} | {o['sec']:.3f} | {ft:.3f} |")
    # Normalisation to -14 LUFS / -1 dBTP: ours vs single-pass loudnorm.
    print("\n| file | target | ours I / TP after | loudnorm I / TP after | ours s | loudnorm s |")
    print("|---|--:|--:|--:|--:|--:|")
    for p in files:
        a = OUT / f"{p.stem}-norm-ours.wav"
        b = OUT / f"{p.stem}-norm-loudnorm.wav"
        t0 = time.perf_counter()
        run([str(TOOL), "normalize", str(p), str(a), "-14", "--ceiling", "-1"])
        t1 = time.perf_counter()
        x, rate = read_wav(p)
        run([FFMPEG, "-v", "error", "-y", "-i", str(p), "-af", "loudnorm=I=-14:TP=-1:LRA=11", "-ar", str(rate),
             "-c:a", "pcm_f32le", str(b)])
        t2 = time.perf_counter()
        ea, eb = ebur128(a), ebur128(b)
        print(f"| {p.stem[:24]} | -14 / -1 | {ea['integrated']} / {ea['truePeak']} | {eb['integrated']} / {eb['truePeak']} | "
              f"{t1 - t0:.2f} | {t2 - t1:.2f} |")


def cmd_resample(_):
    OUT.mkdir(parents=True, exist_ok=True)
    # A log sweep 20 Hz to 20 kHz at 44.1 kHz, to 48 kHz and to 22.05 kHz.
    sec = 10
    t = t_axis(sec)
    f0, f1 = 20.0, 20000.0
    k = np.log(f1 / f0)
    phase = 2 * np.pi * f0 * sec / k * (np.exp(t / sec * k) - 1)
    x = 0.5 * np.sin(phase)
    src = OUT / "sweep.wav"
    write_wav(src, np.stack([x]), RATE)
    print("| to | engine | SNR in passband, dB | worst alias, dB | s |")
    print("|--:|---|--:|--:|--:|")
    for to in (48000, 22050):
        engines = [("ours high", None), ("ours fast", "--fast")]
        if FFMPEG:
            engines += [("swr default", "swr"), ("soxr precision 28", "soxr")]
        for name, opt in engines:
            dst = OUT / f"sweep-{to}-{name.replace(' ', '_')}.wav"
            if opt in (None, "--fast"):
                cmd = [str(TOOL), "resample", str(src), str(dst), str(to)] + ([opt] if opt else [])
            elif opt == "swr":
                cmd = [FFMPEG, "-v", "error", "-y", "-i", str(src), "-af", f"aresample={to}", "-c:a", "pcm_f32le", str(dst)]
            else:
                cmd = [FFMPEG, "-v", "error", "-y", "-i", str(src), "-af", f"aresample={to}:resampler=soxr:precision=28",
                       "-c:a", "pcm_f32le", str(dst)]
            sec_run, _ = run(cmd)
            y, _ = read_wav(dst)
            y = y[0]
            # The ideal output: the same sweep evaluated at the new rate,
            # with everything above the passband edge removed.
            tt = np.arange(len(y)) / to
            fi = f0 * np.exp(tt / sec * k)
            ideal = 0.5 * np.sin(2 * np.pi * f0 * sec / k * (np.exp(tt / sec * k) - 1))
            edge = 0.9 * min(to, RATE) / 2
            keep = (fi < edge) & (tt > 0.05) & (tt < sec - 0.05)
            err = y[keep] - ideal[keep]
            snr = 10 * np.log10(np.mean(ideal[keep] ** 2) / np.mean(err ** 2))
            # Aliasing: output energy while the input is above the new Nyquist.
            above = (fi > to / 2 * 1.02) & (tt < sec - 0.05)
            alias = 10 * np.log10(np.max(np.convolve(y * y, np.ones(256) / 256, "same")[above]) / 0.125 + 1e-30) if above.any() else float("nan")
            print(f"| {to} | {name} | {snr:.1f} | {alias:.1f} | {sec_run:.3f} |")


if __name__ == "__main__":
    if not TOOL.exists():
        sys.exit("build first: cargo build --profile bench -p limetools-audio --example audiotool")
    cmd = sys.argv[1] if len(sys.argv) > 1 else "stretch"
    {"stretch": cmd_stretch, "loudness": cmd_loudness, "resample": cmd_resample}[cmd](sys.argv[2:])
