#!/usr/bin/env python3
"""Stage a native Linux desktop bundle from current source and built dependencies.

Writes dist/linux-<arch>/ and dist/graffitty-linux-<arch>.tar.gz.
"""
import argparse
import hashlib
import json
import platform
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[2]
from shared_libraries import bundle, needed
from abi import audit

CHROMIUM_FILES = ("graffitty_chromium", "libcef.so", "icudtl.dat", "LICENSE.txt", "CREDITS.html")
ONNXRUNTIME_NOTICES = (
    ("LICENSE", "ONNXRuntime-LICENSE.txt"),
    ("ThirdPartyNotices.txt", "ONNXRuntime-ThirdPartyNotices.txt"),
)
NOTICES = (
    ("LICENSE", "Graffitty-LICENSE.txt"),
    ("NOTICE", "Graffitty-NOTICE.txt"),
    ("fonts/OFL.txt", "bundled-fonts-OFL.txt"),
    ("licenses/godotty-MIT.txt", "godotty-LICENSE.txt"),
    ("licenses/herdr-Apache-2.0.txt", "herdr-LICENSE.txt"),
    ("licenses/herdr-app-Apache-2.0.txt", "herdr-app-LICENSE.txt"),
    ("licenses/herdr-core-Apache-2.0.txt", "herdr-core-LICENSE.txt"),
    ("licenses/vue-flow-MIT.txt", "vue-flow-LICENSE.txt"),
    ("fork/portable-pty/LICENSE.md", "portable-pty-LICENSE.txt"),
    # GPUI (Zed Industries) under Apache-2.0; fork/gpui-linux and fork/gpui-wgpu carry the same text.
    ("fork/gpui/LICENSE-APACHE", "gpui-LICENSE.txt"),
)


def release(arch):
    """The bundle folder and archive a build writes under dist/
    (build_native.release). The archive holds one `graffitty` folder."""
    return f"linux-{arch}", f"graffitty-linux-{arch}.tar.gz"


def triple(arch):
    return f"{'aarch64' if arch == 'arm64' else arch}-unknown-linux-gnu"


def ffmpeg_license(arch):
    """FFmpeg's license for the video decoder linked into gft (tools/build_chromium_video.py)."""
    return ROOT / ".cache/chromium-video" / triple(arch) / "COPYING.LGPLv2.1"


def copy_tree(source, destination):
    shutil.copytree(source, destination, ignore=shutil.ignore_patterns(".git", "__pycache__"))


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--gpui", type=Path, required=True, help="Release graffitty-gpui executable (the Graffitty app)")
    parser.add_argument("--server", type=Path, required=True, help="Freshly built gft executable")
    parser.add_argument("--chromium-runtime", type=Path, required=True, help="Matching complete Linux CEF host runtime")
    parser.add_argument("--filetree-runtime", type=Path, default=ROOT / "dist/filetree",
                        help="Bundled filetree from tools/build_filetree_runtime.py")
    parser.add_argument("--onnxruntime", type=Path,
                        help="Extracted Microsoft ONNX Runtime folder (for license notices)")
    return parser, parser.parse_args(argv)


def missing_inputs(args, arch):
    """Every problem with the inputs, before anything is written."""
    problems = []
    files = [args.server, args.filetree_runtime / "manifest.json", ffmpeg_license(arch), args.gpui]
    problems += [f"Build the native dependency first: {path}" for path in files if not path.is_file()]
    manifest = args.filetree_runtime / "manifest.json"
    if manifest.is_file() and json.loads(manifest.read_text())["platform"] != f"linux-{'aarch64' if arch == 'arm64' else arch}":
        problems.append("The filetree runtime was built for another platform")
    problems += [f"Missing Chromium runtime file: {name}" for name in CHROMIUM_FILES
                 if not (args.chromium_runtime / name).is_file()]
    if args.onnxruntime is not None:
        problems += [f"Missing ONNX Runtime notice file: {src}" for src, _ in ONNXRUNTIME_NOTICES
                     if not (args.onnxruntime / src).is_file()]
    return problems


def stage_gpui(gpui, output):
    """The app is the bundle's gft-gui. It starts and calls the gft beside
    its own executable (frontends/gpui/src/main.rs local_launch)."""
    shutil.copy2(gpui, output / "gft-gui")
    (output / "gft-gui").chmod(0o755)
    (output / "gft").symlink_to("tools/gft")


def stage_shared(args, output):
    shutil.copy2(Path(__file__).with_name("install.py"), output)
    # Keep the freedesktop layout for the per-user application menu.
    shutil.copytree(ROOT / "assets/branding/exports/linux/hicolor", output / "icons/hicolor")
    tools = output / "tools"
    tools.mkdir()
    shutil.copy2(args.server, tools / "gft")
    # The CLI and server must start on a machine without GPU libraries: VA-API
    # loads the system's libva on demand instead (va_loader_linux.c).
    gpu = [name for name in needed(tools / "gft") if name.startswith(("libva", "libdrm"))]
    if gpu:
        raise SystemExit(f"gft must not link {', '.join(gpu)}; libva is loaded on demand")
    shutil.copy2(ROOT / "tools/install_shell_integration.py", tools)
    shutil.copy2(ROOT / "tools/install_context_menu.py", tools)
    copy_tree(ROOT / "apps/server/shell-integration", tools / "shell-integration")
    copy_tree(ROOT / "skills/terminal-chromium", output / "skills/terminal-chromium")
    copy_tree(ROOT / "skills/graffitty", output / "skills/graffitty")
    copy_tree(args.chromium_runtime, output / "chromium-linux")
    (output / "chromium-host-path.txt").write_text("chromium-linux/graffitty_chromium\n")
    shutil.copytree(args.filetree_runtime, output / "filetree", symlinks=True)


def stage_licenses(args, arch, output):
    licenses = output / "licenses"
    licenses.mkdir()
    shutil.copy2(ffmpeg_license(arch), licenses / "FFmpeg-LGPLv2.1.txt")
    shutil.copy2(output / "chromium-linux/LICENSE.txt", licenses / "CEF-LICENSE.txt")
    shutil.copy2(output / "chromium-linux/CREDITS.html", licenses / "Chromium-CREDITS.html")
    for path in sorted((output / "filetree/licenses").iterdir()):
        shutil.copy2(path, licenses / ("filetree-" + path.name))
    for path, name in NOTICES:
        shutil.copy2(ROOT / path, licenses / name)
    if args.onnxruntime is not None:
        for src, name in ONNXRUNTIME_NOTICES:
            shutil.copy2(args.onnxruntime / src, licenses / name)


def source_state():
    return {
        "source_commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "source_dirty": bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT)),
    }


def write_checksums(output):
    checks = []
    for path in sorted(output.rglob("*")):
        if path.is_file():
            checks.append(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.relative_to(output)}\n")
    (output / "SHA256SUMS").write_text("".join(checks))


def prepare(args, arch, dist=ROOT / "dist"):
    """Stages the bundle and writes its archive. Returns the archive path."""
    folder, archive_name = release(arch)
    output, archive = dist / folder, dist / archive_name
    # Never replace an installed or running runtime.
    if output.exists() or archive.exists():
        raise SystemExit(f"Move the previous generated bundle/archive first: {output}, {archive}")
    output.mkdir(parents=True)
    stage_gpui(args.gpui, output)
    stage_shared(args, output)
    bundle(output, runtimes=("chromium-linux",))
    abi = audit(output, arch)
    stage_licenses(args, arch, output)
    (output / "build.json").write_text(json.dumps({
        "abi": abi, "architecture": arch, "frontend": "gpui", **source_state(),
    }, indent=2) + "\n")
    (output / "PLATFORM").write_text(f"linux-{arch}\n")
    write_checksums(output)
    with tarfile.open(archive, "w:gz") as tar:
        tar.add(output, arcname="graffitty")
    return archive


def main():
    parser, args = parse()
    arch = {"aarch64": "arm64", "arm64": "arm64", "x86_64": "x86_64"}.get(platform.machine())
    if sys.platform != "linux" or not arch:
        parser.error("Run on native ARM64 or x86_64 Linux")
    problems = missing_inputs(args, arch)
    if problems:
        parser.error(problems[0])
    print(prepare(args, arch))


if __name__ == "__main__":
    main()
