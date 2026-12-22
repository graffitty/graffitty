"""Test headless wgpu and native Windows and macOS window adapters."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SUITES = [
    ("gpui-pre-macos", "wgpu-renderer,test-support"),
    ("gpui-pre-windows", "test-support"),
    ("gpui-pre-windows", "wgpu-renderer,test-support"),
    ("gpui-pre-wgpu", "test-support,render-counts"),
]


def stage_workspace(stage, macos):
    # The forks are excluded from the app workspace. Give their tests their
    # own members so Cargo can enable features and resolve test-only deps.
    crates = ["gpui-windows", "gpui-wgpu"]
    if macos:
        crates.append("gpui-macos")
    members = [f"fork/{crate}" for crate in crates]
    for name in (*members, "frontends/godot/extension/fonts", "frontends/gpui/fonts"):
        shutil.copytree(ROOT / name, stage / name, ignore=shutil.ignore_patterns("target"))
    # Force Cargo to compile the staged sources even if another temporary
    # workspace reused this target directory with newer source timestamps.
    for crate in crates:
        (stage / "fork" / crate / "Cargo.toml").touch()
        (stage / "fork" / crate / "src" / (crate.replace("-", "_") + ".rs")).touch()
    shutil.copyfile(ROOT / "Cargo.lock", stage / "Cargo.lock")
    gpui = json.dumps((ROOT / "fork/gpui").as_posix(), ensure_ascii=False)
    apple = json.dumps((ROOT / "fork/gpui-apple").as_posix(), ensure_ascii=False)
    apple_patch = f'gpui-pre-apple = {{ path = {apple} }}\n' if macos else ""
    (stage / "Cargo.toml").write_text(
        f'[workspace]\nresolver = "3"\nmembers = {json.dumps(members)}\n'
        '[patch.crates-io]\n'
        f'gpui-pre = {{ path = {gpui} }}\n'
        'gpui-pre-wgpu = { path = "fork/gpui-wgpu" }\n'
        + apple_patch,
        encoding="utf-8",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="Type-check without linking")
    mode.add_argument("--no-run", action="store_true", help="Build without running")
    parser.add_argument("--target", help="Rust target triple")
    parser.add_argument("filters", nargs="*", help="Test filters after --")
    args = parser.parse_args()
    windows = "windows" in args.target.split("-") if args.target else os.name == "nt"
    if windows and os.name != "nt" and not (args.check or args.no_run):
        parser.error("Windows cross-checks need --check or --no-run")
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target").resolve()
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="gpui-tests-") as folder:
        stage = Path(folder)
        macos = sys.platform == "darwin" and (not args.target or args.target.endswith("-apple-darwin"))
        stage_workspace(stage, macos)
        if windows:
            # The release presenter must compile without DX11 shader artifacts.
            # An existing non-executable file catches accidental FXC invocations
            # even on Windows builders with the full SDK installed.
            command = [
                "cargo", "check", "--release", "--lib", "--tests",
                "-p", "gpui-pre-windows", "--features", "wgpu-renderer,test-support",
                "--target-dir", str(target),
            ]
            if args.target:
                command += ["--target", args.target]
            subprocess.run(
                command, cwd=stage, check=True,
                env=dict(os.environ, GPUI_FXC_PATH=str(stage / "Cargo.toml")),
            )
        for package, features in SUITES:
            if package == "gpui-pre-macos" and not macos:
                continue
            if package == "gpui-pre-windows" and not windows:
                continue
            command = ["cargo", "check", "--tests"] if args.check else ["cargo", "test", "--lib"]
            command += ["-p", package, "--features", features, "--target-dir", str(target)]
            if args.target:
                command += ["--target", args.target]
            if args.no_run:
                command.append("--no-run")
            if not (args.check or args.no_run):
                filters = args.filters
                if package == "gpui-pre-macos" and not filters:
                    filters = ["renderer::tests"]
                command += ["--", "--test-threads=1", *filters]
            subprocess.run(command, cwd=stage, check=True, env=dict(os.environ, GPUI_REQUIRE_GPU_TESTS="1"))


if __name__ == "__main__":
    main()
