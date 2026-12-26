# SPDX-License-Identifier: GPL-3.0-only
# film-model: a Rust port of spektrafilm by Andrea Volpato.
"""Writes the reference vectors in tests/vectors/ from Python spektrafilm.

Run it with a Python environment where spektrafilm (experimental branch,
commit 28bf883) is importable:

    python tools/oracle.py /path/to/spektrafilm/src/spektrafilm/data tests/vectors

Pass `--diffusion-only` after the paths to regenerate just the diffusion vectors.

It writes, for a few film and paper pairs:

- core_<case>.npy: 300 colour patches and a grey ramp through the colour
  model (spatial and random effects off), sRGB-encoded float32;
- spatial_<case>.npy: a small synthetic image with spektrafilm's defaults
  (halation, coupler spread, scanner sharpening) but no grain;
- grain.json: grain mean and standard deviation per grey patch;
- neutral.json: solve_neutral_filter_shifts results;
- manifest.json: the inputs, settings and the sha256 of every data file read.

The outputs are derived from spektrafilm's data (CC BY-SA 4.0, Andrea
Volpato); see CREDITS.md.
"""

import dataclasses
import hashlib
import json
import os
import sys
import time

import numpy as np

from spektrafilm import Simulator, digest_params, init_params
from spektrafilm.runtime.print_balance import solve_neutral_filter_shifts

TABLE = "arctic2026beta04"
SPATIAL_PITCH_UM = 5.0
GRAIN_PITCH_UM = 6.0
GRAIN_PATCH = 256
GRAIN_LEVELS = [0.03, 0.09, 0.184, 0.4, 0.9]

# (case, film, paper or "scan", extra settings)
CASES = [
    ("portra400_endura", "kodak_portra_400", "kodak_portra_endura", {}),
    ("portra400_endura_ev1", "kodak_portra_400", "kodak_portra_endura", {"ev": 1.0}),
    ("gold200_endura", "kodak_gold_200", "kodak_portra_endura", {}),
    ("ektar100_endura", "kodak_ektar_100", "kodak_portra_endura", {}),
    ("provia100f_scan", "fujifilm_provia_100f", "scan", {}),
    ("doublex_2302", "kodak_doublex", "kodak_2302", {}),
    ("vision3_500t_2383", "kodak_vision3_500t", "kodak_2383", {}),
    ("trix_scan", "kodak_trix", "scan", {}),
]
SPATIAL_CASES = ["portra400_endura", "provia100f_scan", "doublex_2302"]
GRAIN_CASES = ["portra400_endura", "provia100f_scan"]
NEUTRAL_CASES = ["portra400_endura", "ektar100_endura", "vision3_500t_2383"]


def build(film, paper, mode, ev=0.0, film_format_mm=35.0):
    p = init_params(film_profile=film, print_profile=paper if paper != "scan" else "kodak_portra_endura")
    if paper == "scan":
        p.workflow.route = "input > film > scan"
    p.camera.auto_exposure = False
    p.camera.exposure_compensation_ev = ev
    p.camera.film_format_mm = film_format_mm
    p.settings.rgb_to_raw_method = TABLE
    p.settings.use_enlarger_lut = False
    p.settings.use_scanner_lut = False
    if mode == "core":
        p.debug.deactivate_spatial_effects = True
        p.debug.deactivate_stochastic_effects = True
    elif mode == "spatial":
        p.debug.deactivate_stochastic_effects = True
    elif mode == "grain":
        p.print_render.glare.active = False
    return p


def run(params, img):
    sim = Simulator(digest_params(params))
    return np.asarray(sim.process(img.astype(np.float64)))[..., :3].astype(np.float32)


def patches():
    rng = np.random.default_rng(336)
    colours = rng.uniform(0.0, 1.0, (280, 3)) * (2.0 ** rng.uniform(-4.0, 1.5, (280, 1)))
    ramp = 0.184 * 2.0 ** np.linspace(-6.0, 4.0, 20)
    grey = np.repeat(ramp[:, None], 3, axis=1)
    return np.concatenate([grey, colours]).astype(np.float32)


def synthetic(w=64, h=48):
    y, x = np.mgrid[0:h, 0:w].astype(np.float64)
    img = np.empty((h, w, 3))
    img[..., 0] = 0.05 + 0.5 * x / w
    img[..., 1] = 0.05 + 0.4 * y / h
    img[..., 2] = 0.12 + 0.1 * np.sin(x / 5.0) * np.cos(y / 7.0)
    img[(x // 8 + y // 8) % 2 == 0] *= 0.5
    img[18:24, 40:46] = [8.0, 7.0, 5.0]
    img[30:34, 10:30] = [0.02, 0.3, 0.6]
    return img.astype(np.float32)


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def diffusion_vectors(out):
    # A flat field, a bright block, and a coloured block. Sample cuts across
    # both blocks and their surround rather than storing full frames.
    w = h = 768
    img = np.full((h, w, 3), 0.09, np.float32)
    img[290:320, 290:320] = [2.0, 1.75, 1.5]
    img[265:285, 390:420] = [0.12, 0.35, 0.5]
    xs = sorted(set(range(200, 480, 11)) | {0, 289, 290, 319, 320, 389, 390, 419, 420})
    ys = [0, 267, 289, 298, 320, 340, 390]
    cases = []
    for pitch, grade, name in [(14.0, 0.125, "eighth"), (6.0, 0.5, "half"), (14.0, 1.0, "one")]:
        p = build("kodak_portra_400", "scan", "core", film_format_mm=pitch * w / 1000.0)
        p = digest_params(p)
        p.camera.diffusion_filter.active = True
        p.camera.diffusion_filter.strength = grade
        sim = Simulator(p)
        result = np.asarray(sim.process(img.astype(np.float64)))
        vector = f"diffusion_{name}.npy"
        np.save(os.path.join(out, vector), result[np.ix_(ys, xs)][..., :3].astype(np.float32))
        cases.append({"pitch": pitch, "grade": grade, "vector": vector})
    with open(os.path.join(out, "diffusion.json"), "w") as f:
        json.dump({"size": [w, h], "x": xs, "y": ys, "cases": cases}, f, indent=1)
        f.write("\n")


def main():
    data, out = sys.argv[1:3]
    os.makedirs(out, exist_ok=True)
    if sys.argv[3:] == ["--diffusion-only"]:
        diffusion_vectors(out)
        return
    manifest = {"spektrafilm_commit": "28bf883", "table": TABLE, "cases": [], "files": {}}
    used = {
        f"luts/spectral_upsampling/{TABLE}_reflectance_xy_tc.npy",
        f"luts/spectral_upsampling/{TABLE}_reflectance_xy_tc.toml",
        "presets/couplers.toml",
        "presets/grain.toml",
        "filters/neutral_print_filters.json",
        "filters/heat_absorbing/schott/KG3.csv",
    }
    cases = {c[0]: c for c in CASES}
    pin = patches()
    np.save(os.path.join(out, "core_input.npy"), pin)
    sin = synthetic()
    np.save(os.path.join(out, "spatial_input.npy"), sin)
    for name, film, paper, extra in CASES:
        used.add(f"profiles/{film}.json")
        if paper != "scan":
            used.add(f"profiles/{paper}.json")
        t = time.perf_counter()
        core = run(build(film, paper, "core", extra.get("ev", 0.0)), pin[None])[0]
        np.save(os.path.join(out, f"core_{name}.npy"), core)
        entry = {"name": name, "film": film, "paper": paper, "ev": extra.get("ev", 0.0)}
        if name in SPATIAL_CASES:
            fmt = SPATIAL_PITCH_UM * max(sin.shape[:2]) / 1000.0
            spatial = run(build(film, paper, "spatial", film_format_mm=fmt), sin)
            np.save(os.path.join(out, f"spatial_{name}.npy"), spatial)
            entry["spatial_pitch_um"] = SPATIAL_PITCH_UM
        manifest["cases"].append(entry)
        print(f"{name}: {time.perf_counter() - t:.1f} s", flush=True)

    grain = {"pitch_um": GRAIN_PITCH_UM, "patch": GRAIN_PATCH, "levels": GRAIN_LEVELS, "cases": {}}
    img = np.concatenate([np.full((GRAIN_PATCH, GRAIN_PATCH, 3), v, np.float32) for v in GRAIN_LEVELS], axis=1)
    for name in GRAIN_CASES:
        _, film, paper, _ = cases[name]
        fmt = GRAIN_PITCH_UM * max(img.shape[:2]) / 1000.0
        res = run(build(film, paper, "grain", film_format_mm=fmt), img)
        stats = []
        m = 16
        for k in range(len(GRAIN_LEVELS)):
            patch = res[m:-m, k * GRAIN_PATCH + m:(k + 1) * GRAIN_PATCH - m].reshape(-1, 3).astype(np.float64)
            stats.append({"mean": patch.mean(0).tolist(), "std": patch.std(0).tolist()})
        grain["cases"][name] = stats
        print(f"grain {name} done", flush=True)
    with open(os.path.join(out, "grain.json"), "w") as f:
        json.dump(grain, f, indent=1)

    neutral = {}
    for name in NEUTRAL_CASES:
        _, film, paper, _ = cases[name]
        p = build(film, paper, "core")
        start = digest_params(build(film, paper, "core")).enlarger
        m, y = solve_neutral_filter_shifts(p)
        neutral[name] = {"start": [start.m_filter_shift, start.y_filter_shift], "m_filter_shift": m, "y_filter_shift": y}
        print(f"neutral {name}: {m:.4f} {y:.4f}", flush=True)
    with open(os.path.join(out, "neutral.json"), "w") as f:
        json.dump(neutral, f, indent=1)

    manifest["files"] = {u: sha256(os.path.join(data, u)) for u in sorted(used)}
    manifest["core_input"] = "300 patches: 20 greys 0.184 * 2^[-6, 4], then 280 random ProPhoto colours"
    manifest["spatial_input"] = "64 x 48 synthetic image"
    with open(os.path.join(out, "manifest.json"), "w") as f:
        json.dump(manifest, f, indent=1)
    diffusion_vectors(out)


if __name__ == "__main__":
    main()
