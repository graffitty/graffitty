#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2"]
# ///
"""Compare retained and streamed scenery with a matching 1080p Godot capture.

    uv run tests/gpui/world_comparison.py <world folder> <reference> <evidence> --lighting baked|bistro

The reference directory holds godot.png and camera.json for the same scene
without weather or terminal surfaces. Keep evidence outside the checkout.
--lighting names the world's own grading: its baked light atlas, or Bistro's
night post-processing. Use --compare-only to recheck existing captures
without rebuilding.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
CAMERA_KEYS = ("eye", "target", "fov_y", "near", "far")


def capture(folder, destination, camera, incremental, lighting):
    destination.mkdir(parents=True)
    mesh = folder / f"{folder.name}.mesh"
    link = destination / "scene.mesh"
    link.symlink_to(mesh.resolve(strict=True))
    env = {k: v for k, v in os.environ.items() if not k.startswith("WORLD_")}
    env["WORLD_CAPTURE"] = str(destination.resolve())
    env["WORLD_CAMERA"] = " ".join(map(str, [
        *camera["eye"], *camera["target"], camera["fov_y"], camera["near"], camera["far"]
    ]))
    if lighting == "baked":
        # landscape.rs still names this switch after one world.
        env["WORLD_BAKED_LIGHT"] = "1"
    else:
        env["WORLD_POST"] = "bistro"
    if incremental:
        env["WORLD_INCREMENTAL"] = "1"
    try:
        subprocess.run([
            "cargo", "test", "--locked", "--release", "-p", "graffitty-world-bevy",
            "--lib", "capture_landscape", "--", "--ignored", "--nocapture",
        ], cwd=ROOT, env=env, check=True)
    finally:
        link.unlink()


def pixels(path):
    with Image.open(path) as image:
        if image.size != (1920, 1080):
            raise ValueError(f"{path} has size {image.size}, expected 1920 × 1080")
        return np.asarray(image.convert("RGBA"))


def compare(folder, reference, evidence, compare_only, lighting):
    if not (folder / f"{folder.name}.mesh").is_file():
        raise ValueError(f"{folder} lacks {folder.name}.mesh")
    camera = json.loads((folder / "camera.json").read_text())
    expected = json.loads((reference / "camera.json").read_text())
    for key in CAMERA_KEYS:
        if camera[key] != expected[key]:
            raise ValueError(f"Godot and GPUI disagree on camera parameter {key}")
    godot = pixels(reference / "godot.png")
    frames = []
    for mode in ("retained", "streamed"):
        destination = evidence / f"{folder.name}-{mode}"
        if not compare_only:
            capture(folder, destination, camera, mode == "streamed", lighting)
        frames.append(pixels(destination / "wgpu.png"))
    changed = np.count_nonzero(np.any(frames[0] != frames[1], axis=2))
    error = np.abs(frames[0][:, :, :3].astype(np.int16) - godot[:, :, :3])
    return {
        "world": folder.name,
        "streaming_changed_pixels": int(changed),
        "godot_rgb_mae": float(error.mean()),
        "godot_rgb_p95": float(np.percentile(error, 95)),
        "godot_rgb_p99": float(np.percentile(error, 99)),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("--compare-only", action="store_true")
    parser.add_argument("--max-mae", type=float)
    parser.add_argument("--lighting", choices=("baked", "bistro"), required=True)
    args = parser.parse_args()
    report = compare(args.folder, args.reference, args.evidence, args.compare_only, args.lighting)
    print(json.dumps(report, indent=2))
    if report["streaming_changed_pixels"]:
        parser.error("Streaming changed the resolved image")
    if args.max_mae is not None and report["godot_rgb_mae"] > args.max_mae:
        parser.error("Godot RGB difference exceeds the requested limit")
