#!/usr/bin/env python3
"""Package the DVC files needed to build and test, so anyone can build a release.

    python3 tools/build_assets_zip.py --version v0.0.17

Writes `dist/graffitty-build-assets.zip`. It uses the repository's own paths:
unpack it at the repository root. `build-assets-manifest.json` inside lists every
file with its size and hashes. Nothing is uploaded.

Each file is checked against the `.dvc` files committed at `--version`.
`--data` names a folder with the restored files, if not this checkout.
Demo videos and documentation media are left out. See docs/developers/build-and-run/build-assets.md.
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import time
import zipfile

ROOT = Path(__file__).resolve().parent.parent
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+(?:[.+-][0-9A-Za-z.+-]+)?")
MANIFEST = "build-assets-manifest.json"
DVC_FILES = (
    "assets.dvc",
    "fonts.dvc",
    "apps/cli/assets.dvc",
    "crates/terminal-core/tests/copy-mode/neovim.json.dvc",
    "fork/cef/artifacts/macos-arm64.dvc",
    "fork/cef/artifacts/windows-x64.dvc",
    "fork/cef/artifacts/linux-x64.dvc",
    "fork/cef/artifacts/linux-arm64.dvc",
)
# Compressed already: stored as they are.
PACKED = {".zst", ".zip", ".png"}
# .dvcignore: never part of an output.
IGNORED = {".DS_Store", "__pycache__"}


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def parse_dvc(text: str) -> dict:
    """The single output of a .dvc file: flat `key: value` lines."""
    fields = dict(re.findall(r"^[- ] (\w+): (.+)$", text, re.MULTILINE))
    if text.count("- md5:") != 1 or not {"md5", "size", "path"} <= fields.keys():
        raise ValueError("expected one output")
    # Only a directory output has a file count.
    return {"md5": fields["md5"], "size": int(fields["size"]), "nfiles": int(fields.get("nfiles", 1)), "path": fields["path"]}


def hash_file(path: Path) -> tuple[str, str]:
    md5, sha256 = hashlib.md5(usedforsecurity=False), hashlib.sha256()
    with path.open("rb") as file:
        while block := file.read(1 << 20):
            md5.update(block)
            sha256.update(block)
    return md5.hexdigest(), sha256.hexdigest()


def directory_md5(files: list[dict]) -> str:
    """DVC's hash of a directory: its JSON listing, sorted by path."""
    listing = [{"md5": f["md5"], "relpath": f["path"]} for f in files]
    listing.sort(key=lambda entry: entry["relpath"])
    return hashlib.md5(json.dumps(listing, sort_keys=True).encode(), usedforsecurity=False).hexdigest() + ".dir"


def read_output(dvc_file: str, text: str, data: Path) -> dict:
    """The output's files under `data`, exactly as `dvc_file` records them."""
    recorded = parse_dvc(text)
    place = PurePosixPath(dvc_file).parent / recorded["path"]
    source, directory = data / place, recorded["md5"].endswith(".dir")
    if not (source.is_dir() if directory else source.is_file()):
        raise ValueError(f"missing {place}; restore it with `dvc pull {dvc_file}`")
    files = []
    folder = place if directory else place.parent
    for path in sorted(source.rglob("*")) if directory else [source]:
        relative = path.relative_to(data / folder)
        if IGNORED & set(relative.parts) or path.is_dir():
            continue
        md5, sha256 = hash_file(path)
        files.append({"path": relative.as_posix(), "size": path.stat().st_size, "md5": md5, "sha256": sha256})
    if (directory_md5(files) if directory else files[0]["md5"]) != recorded["md5"]:
        raise ValueError(f"{place} does not match {dvc_file}; restore it with `dvc pull {dvc_file}`")
    return {"dvc_file": dvc_file, "folder": folder.as_posix(), "md5": recorded["md5"],
            "size": recorded["size"], "nfiles": recorded["nfiles"], "files": files}


def write_zip(target: Path, outputs: list[dict], manifest: dict, data: Path, when: tuple) -> None:
    """The same input always gives the same bytes: one fixed time and mode."""
    def entry(name: str, size: int) -> zipfile.ZipInfo:
        info = zipfile.ZipInfo(name, when)
        info.create_system, info.external_attr, info.file_size = 3, 0o100644 << 16, size
        packed = PurePosixPath(name).suffix in PACKED
        info.compress_type = zipfile.ZIP_STORED if packed else zipfile.ZIP_DEFLATED
        return info

    with zipfile.ZipFile(target, "w") as archive:
        text = (json.dumps(manifest, indent=2) + "\n").encode()
        archive.writestr(entry(MANIFEST, len(text)), text)
        for output in outputs:
            for file in output["files"]:
                name = f"{output['folder']}/{file['path']}"
                with (data / name).open("rb") as source, archive.open(entry(name, file["size"]), "w") as packed:
                    shutil.copyfileobj(source, packed, 1 << 20)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--version", required=True, help="release tag, e.g. v0.0.17")
    parser.add_argument("--data", type=Path, default=ROOT, help="folder with the restored files (default: this checkout)")
    parser.add_argument("--output", type=Path, default=ROOT / "dist/graffitty-build-assets.zip", help="the zip to write")
    args = parser.parse_args()
    if not TAG.fullmatch(args.version):
        sys.exit(f"invalid version {args.version!r} (expected e.g. v0.0.17)")
    commit = git("rev-parse", f"refs/tags/{args.version}^{{commit}}").strip()
    when = time.gmtime(int(git("show", "-s", "--format=%ct", commit)))[:6]
    # Everything is verified before anything is written.
    try:
        outputs = [read_output(f, git("show", f"{commit}:{f}"), args.data) for f in DVC_FILES]
    except ValueError as error:
        sys.exit(str(error))
    manifest = {"version": 1, "release": args.version, "commit": commit, "outputs": outputs}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    write_zip(args.output, outputs, manifest, args.data, when)
    for output in outputs:
        print(f"{output['size'] / 1e6:7.1f} MB  {output['nfiles']:4} files  {output['folder']}")
    print(f"{hash_file(args.output)[1]}  {args.output} ({args.output.stat().st_size / 1e6:.1f} MB)")


if __name__ == "__main__":
    main()
