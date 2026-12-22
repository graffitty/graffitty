#!/usr/bin/env python3
"""Stage a native Linux desktop bundle from current source and built dependencies.

`--gpui <binary>` stages the Graffitty release: dist/linux-<arch>/ and
dist/graffitty-linux-<arch>.tar.gz. `--godot <editor>` stages the Godot
regression bundle instead: dist/godot-linux-<arch>/ and
dist/graffitty-godot-linux-<arch>.tar.gz.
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
sys.path.insert(0, str(ROOT / "tools"))
from check_godot import failed as godot_failed
from shared_libraries import bundle, needed
from abi import audit

GODOT_PROJECT = ROOT / "frontends/godot/project"
CHROMIUM_FILES = ("graffitty_chromium", "libcef.so", "icudtl.dat", "LICENSE.txt", "CREDITS.html")
# Notices for code in both frontends' gft and the shared Rust crates.
SHARED_NOTICES = (
    ("LICENSE", "Graffitty-LICENSE.txt"),
    ("NOTICE", "Graffitty-NOTICE.txt"),
    ("frontends/godot/extension/fonts/OFL.txt", "bundled-fonts-OFL.txt"),
    ("licenses/godotty-MIT.txt", "godotty-LICENSE.txt"),
    ("licenses/herdr-Apache-2.0.txt", "herdr-LICENSE.txt"),
    ("licenses/herdr-app-Apache-2.0.txt", "herdr-app-LICENSE.txt"),
    ("licenses/herdr-core-Apache-2.0.txt", "herdr-core-LICENSE.txt"),
    ("licenses/vue-flow-MIT.txt", "vue-flow-LICENSE.txt"),
    ("fork/portable-pty/LICENSE.md", "portable-pty-LICENSE.txt"),
)
# GPUI (Zed Industries) under Apache-2.0; fork/gpui-linux and fork/gpui-wgpu carry the same text.
GPUI_NOTICES = (("fork/gpui/LICENSE-APACHE", "gpui-LICENSE.txt"),)


def release(frontend, arch):
    """The bundle folder and archive a frontend's build writes under dist/
    (build_native.release). Both archives hold one `graffitty` folder."""
    if frontend == "godot":
        return f"godot-linux-{arch}", f"graffitty-godot-linux-{arch}.tar.gz"
    return f"linux-{arch}", f"graffitty-linux-{arch}.tar.gz"


def triple(arch):
    return f"{'aarch64' if arch == 'arm64' else arch}-unknown-linux-gnu"


def godot_extension(arch):
    return GODOT_PROJECT / f"addons/graffitty/bin/libgraffitty.linux.{arch}.so"


def ffmpeg_license(arch):
    """FFmpeg's license for the video decoder linked into gft (tools/build_chromium_video.py)."""
    return ROOT / ".cache/chromium-video" / triple(arch) / "COPYING.LGPLv2.1"


def copy_tree(source, destination):
    shutil.copytree(source, destination, ignore=shutil.ignore_patterns(
        ".godot", ".git", "__pycache__"))


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    frontend = parser.add_mutually_exclusive_group(required=True)
    frontend.add_argument("--gpui", type=Path, help="Release graffitty-gpui executable (the Graffitty app)")
    frontend.add_argument("--godot", help="Godot regression bundle: native Godot with matching export templates")
    parser.add_argument("--godot-source", type=Path, default=ROOT / "build/native/godot",
                        help="Godot only: matching Godot source tree for engine/third-party notices")
    parser.add_argument("--template", type=Path, help="Godot only: release template built in the same container")
    parser.add_argument("--server", type=Path, required=True, help="Freshly built gft executable")
    parser.add_argument("--chromium-runtime", type=Path, required=True, help="Matching complete Linux CEF host runtime")
    parser.add_argument("--filetree-runtime", type=Path, default=ROOT / "dist/filetree",
                        help="Bundled filetree from tools/build_filetree_runtime.py")
    args = parser.parse_args(argv)
    if args.gpui and args.template:
        parser.error("--template belongs to the Godot regression bundle (--godot)")
    return parser, args


def missing_inputs(args, arch):
    """Every problem with the inputs, before anything is written."""
    problems = []
    godot = args.godot is not None
    files = [args.server, args.filetree_runtime / "manifest.json", ffmpeg_license(arch)]
    if godot:
        files += [godot_extension(arch), args.godot_source / "LICENSE.txt", args.godot_source / "COPYRIGHT.txt"]
    else:
        files.append(args.gpui)
    problems += [f"Build the native dependency first: {path}" for path in files if not path.is_file()]
    manifest = args.filetree_runtime / "manifest.json"
    if manifest.is_file() and json.loads(manifest.read_text())["platform"] != f"linux-{'aarch64' if arch == 'arm64' else arch}":
        problems.append("The filetree runtime was built for another platform")
    problems += [f"Missing Chromium runtime file: {name}" for name in CHROMIUM_FILES
                 if not (args.chromium_runtime / name).is_file()]
    return problems


def export_godot(args, arch, output, build):
    source = GODOT_PROJECT
    stage = build / f"linux-{arch}/project"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    for directory in ("scenes", "config", "presets", "mods", "graffitty", "assets/icons",
                      "assets/branding/exports", "addons/source_assets"):
        copy_tree(source / directory, stage / directory)
    native = stage / "addons/graffitty/bin"
    native.mkdir(parents=True)
    shutil.copy2(godot_extension(arch), native)
    shutil.copy2(source / "addons/graffitty/graffitty.gdextension", native.parent)
    (stage / "project.godot").write_text((source / "project.godot").read_text())
    preset = (Path(__file__).with_name("export_presets.cfg")).read_text()
    if args.template:
        preset += "\ncustom_template/release=" + json.dumps(str(args.template.resolve())) + "\n"
    (stage / "export_presets.cfg").write_text(preset.replace('@ARCH@', arch))
    for flags in (("--editor", "--import"),
                  ("--export-release", "Linux", str(output / "gft-gui"))):
        result = subprocess.run([args.godot, "--headless", "--path", str(stage), *flags],
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        print(result.stdout, end="")
        if godot_failed(result.returncode, result.stdout):
            raise RuntimeError("Godot import/export failed")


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
    if args.godot:
        shutil.copy2(args.godot_source / "LICENSE.txt", licenses / "Godot-LICENSE.txt")
        shutil.copy2(args.godot_source / "COPYRIGHT.txt", licenses / "Godot-COPYRIGHT.txt")
        accesskit_licenses = args.godot_source / "bin/build_deps/accesskit/licenses"
        if accesskit_licenses.is_dir():
            shutil.copytree(accesskit_licenses, licenses / "accesskit")
    shutil.copy2(ffmpeg_license(arch), licenses / "FFmpeg-LGPLv2.1.txt")
    shutil.copy2(output / "chromium-linux/LICENSE.txt", licenses / "CEF-LICENSE.txt")
    shutil.copy2(output / "chromium-linux/CREDITS.html", licenses / "Chromium-CREDITS.html")
    for path in sorted((output / "filetree/licenses").iterdir()):
        shutil.copy2(path, licenses / ("filetree-" + path.name))
    for path, name in SHARED_NOTICES + (() if args.godot else GPUI_NOTICES):
        shutil.copy2(ROOT / path, licenses / name)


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


def prepare(args, arch, dist=ROOT / "dist", build=ROOT / "build"):
    """Stages the bundle and writes its archive. Returns the archive path."""
    frontend = "godot" if args.godot else "gpui"
    folder, archive_name = release(frontend, arch)
    output, archive = dist / folder, dist / archive_name
    # Never replace an installed or running runtime.
    if output.exists() or archive.exists():
        raise SystemExit(f"Move the previous generated bundle/archive first: {output}, {archive}")
    output.mkdir(parents=True)
    if args.godot:
        export_godot(args, arch, output, build)
    else:
        stage_gpui(args.gpui, output)
    stage_shared(args, output)
    bundle(output, runtimes=("chromium-linux",))
    abi = audit(output, arch)
    stage_licenses(args, arch, output)
    (output / "build.json").write_text(json.dumps({
        "abi": abi, "architecture": arch, "frontend": frontend, **source_state(),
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
