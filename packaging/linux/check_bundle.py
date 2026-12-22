#!/usr/bin/env python3
"""Check an exported Linux bundle before publishing it. Runs nothing from it.

The default is the Graffitty (GPUI) release: `gft-gui` is the app's own ELF
executable, `tools/gft` the CLI and server, and `gft` a relative symlink to
`tools/gft` (what `install.sh` `bundle_ok` requires from 0.0.16). The Godot
bundle is regression only (`--godot-regression`); its `gft-gui` is a Godot
export with an embedded pack.

    python3 packaging/linux/check_bundle.py dist/linux-arm64
    python3 packaging/linux/check_bundle.py dist/graffitty-linux-arm64.tar.gz
    python3 packaging/linux/check_bundle.py --godot-regression dist/godot-linux-arm64
"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import sys
import tarfile
import tempfile

ARCHES = ("arm64", "x86_64")
# ELF e_machine: EM_AARCH64, EM_X86_64.
ELF_MACHINES = {"arm64": 183, "x86_64": 62}
ICON_SIZES = (16, 22, 24, 32, 48, 64, 96, 128, 256, 512)
# Godot ends an executable with an embedded pack with this magic.
GODOT_PACK_MAGIC = b"GDPC"


def archive_name(arch, godot_regression=False):
    """The archive `build_native.release` writes for `arch`."""
    return f"graffitty-godot-linux-{arch}.tar.gz" if godot_regression else f"graffitty-linux-{arch}.tar.gz"


def elf_machine(path):
    """A 64-bit little-endian ELF file's e_machine, or None."""
    with Path(path).open("rb") as file:
        header = file.read(20)
    if len(header) < 20 or header[:4] != b"\x7fELF" or header[4] != 2 or header[5] != 1:
        return None
    return int.from_bytes(header[18:20], "little")


def godot_export(path):
    """Whether `path` is a Godot executable with an embedded pack."""
    with Path(path).open("rb") as file:
        file.seek(0, os.SEEK_END)
        if file.tell() < len(GODOT_PACK_MAGIC):
            return False
        file.seek(-len(GODOT_PACK_MAGIC), os.SEEK_END)
        return file.read() == GODOT_PACK_MAGIC


def executable_problems(bundle, name, arch):
    """`name` is a regular executable ELF file for `arch`, not a link or script."""
    path = bundle / name
    if path.is_symlink() or not path.is_file():
        return [f"{name} is not a regular file"]
    if not os.access(path, os.X_OK):
        return [f"{name} is not executable"]
    machine = elf_machine(path)
    if machine is None:
        return [f"{name} is not a 64-bit ELF executable"]
    if arch in ELF_MACHINES and machine != ELF_MACHINES[arch]:
        return [f"{name} is built for ELF machine {machine}, not {arch}"]
    return []


def checksum_problems(bundle):
    """SHA256SUMS lists every file once, inside the bundle, with its current hash."""
    sums = bundle / "SHA256SUMS"
    if not sums.is_file():
        return []
    problems, listed = [], set()
    for number, line in enumerate(sums.read_text().splitlines(), 1):
        digest, separator, name = line.partition("  ")
        relative = PurePosixPath(name)
        if not separator or len(digest) != 64 or relative.is_absolute() or ".." in relative.parts:
            problems.append(f"SHA256SUMS line {number} is not '<sha256>  <bundle path>'")
            continue
        if name in listed:
            problems.append(f"SHA256SUMS repeats {name}")
        listed.add(name)
        path = bundle / name
        if not path.is_file():
            problems.append(f"SHA256SUMS lists missing {name}")
        elif hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            problems.append(f"SHA256SUMS does not match {name}")
    files = {path.relative_to(bundle).as_posix() for path in bundle.rglob("*") if path.is_file()}
    unlisted = sorted(files - listed - {"SHA256SUMS"})
    if unlisted:
        problems.append(f"SHA256SUMS does not cover {', '.join(unlisted[:5])}"
                        + (f" and {len(unlisted) - 5} more" if len(unlisted) > 5 else ""))
    return problems


def link_problems(bundle):
    """Every symlink stays inside the bundle, so it still works once relocated."""
    root = bundle.resolve()
    problems = []
    for path in sorted(bundle.rglob("*")):
        if not path.is_symlink():
            continue
        target = os.readlink(path)
        inside = path.parent.resolve() / target
        if os.path.isabs(target) or not Path(os.path.normpath(inside)).is_relative_to(root):
            problems.append(f"{path.relative_to(bundle)} links outside the bundle: {target}")
    return problems


def problems(bundle, godot_regression=False):
    """Everything wrong with the bundle folder, or an empty list."""
    bundle = Path(bundle)
    found = []
    for name in ("install.py", "SHA256SUMS", "PLATFORM", "build.json"):
        if not (bundle / name).is_file():
            found.append(f"missing {name}")
    for size in ICON_SIZES:
        if not (bundle / f"icons/hicolor/{size}x{size}/apps/graffitty.png").is_file():
            found.append(f"missing the {size}x{size} application icon")
    arch = None
    if (bundle / "PLATFORM").is_file():
        platform = (bundle / "PLATFORM").read_text().strip()
        arch = platform.removeprefix("linux-")
        if platform != f"linux-{arch}" or arch not in ARCHES:
            found.append(f"PLATFORM is {platform!r}, not linux-arm64 or linux-x86_64")
            arch = None
    if arch and (bundle / "build.json").is_file():
        metadata = json.loads((bundle / "build.json").read_text())
        expected = "godot" if godot_regression else "gpui"
        if metadata.get("frontend") != expected:
            found.append(f"build.json frontend must be {expected}")
        built = metadata.get("architecture")
        if built != arch:
            found.append(f"build.json architecture is {built!r}, PLATFORM is {arch}")

    app = executable_problems(bundle, "gft-gui", arch)
    found += app
    if not app:
        if godot_regression and not godot_export(bundle / "gft-gui"):
            found.append("gft-gui is not a Godot export with an embedded pack (regression bundle)")
        elif not godot_regression and godot_export(bundle / "gft-gui"):
            found.append("gft-gui is a Godot export; the release is the GPUI app "
                         "(check the Godot bundle with --godot-regression)")
    found += executable_problems(bundle, "tools/gft", arch)

    # install.sh resolves the server beside the desktop client through this link.
    link = bundle / "gft"
    if link.is_symlink():
        if os.readlink(link) != "tools/gft":
            found.append(f"gft links to {os.readlink(link)!r}, not tools/gft")
    elif not godot_regression or link.exists():
        found.append("gft is not a symlink to tools/gft")

    found += link_problems(bundle)
    found += checksum_problems(bundle)
    return found


def archive_problems(archive, godot_regression=False):
    """The archive holds one `graffitty` folder that passes `problems`."""
    archive = Path(archive)
    found = []
    with tarfile.open(archive) as tar:
        members = tar.getmembers()
        for member in members:
            parts = PurePosixPath(member.name).parts
            if not parts or parts[0] != "graffitty" or ".." in parts or member.name.startswith("/"):
                return [f"{archive.name} has {member.name!r} outside one graffitty folder"]
        with tempfile.TemporaryDirectory(prefix="graffitty-bundle-check-") as temporary:
            tar.extractall(temporary, filter="data")
            bundle = Path(temporary) / "graffitty"
            found += problems(bundle, godot_regression)
            platform = bundle / "PLATFORM"
            arch = platform.read_text().strip().removeprefix("linux-") if platform.is_file() else None
    if arch in ARCHES and archive.name != archive_name(arch, godot_regression):
        found.append(f"{archive.name} should be named {archive_name(arch, godot_regression)}")
    return found


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("bundle", type=Path, help="exported bundle folder or its .tar.gz")
    parser.add_argument("--godot-regression", action="store_true",
                        help="check the Godot regression bundle instead of the release")
    args = parser.parse_args(argv)
    if args.bundle.is_dir():
        found = problems(args.bundle, args.godot_regression)
    elif args.bundle.name.endswith(".tar.gz") and args.bundle.is_file():
        found = archive_problems(args.bundle, args.godot_regression)
    else:
        parser.error(f"{args.bundle} is neither a bundle folder nor a .tar.gz")
    kind = "Godot regression bundle" if args.godot_regression else "Graffitty release bundle"
    if found:
        print(f"{args.bundle}: not a valid {kind}", file=sys.stderr)
        for problem in found:
            print(f"- {problem}", file=sys.stderr)
        return 1
    print(f"{args.bundle}: valid {kind}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
