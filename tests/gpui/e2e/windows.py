#!/usr/bin/env python3
# /// script
# dependencies = ["pillow>=11"]
# ///
"""Run the Windows cases on a Windows PC over SSH, and bring their results here.

    uv run tests/gpui/e2e/windows.py HOST                    # send, build and run
    uv run tests/gpui/e2e/windows.py HOST pane-titles        # cases by name
    uv run tests/gpui/e2e/windows.py HOST --no-build         # after editing a case

It works in one folder of the PC and shows nothing on its screen. `env.ps1` in
that folder can set what the build needs there, such as PATH.
"""
import argparse
import base64
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import tomllib

import run

ROOT = run.ROOT
# What Git does not list and the build needs: DVC files, and links to folders.
ASSETS = ("assets", "apps/cli/assets", "fonts")


def remote(host, script, check=True):
    """Run PowerShell on the PC, with its output here."""
    script = "$ErrorActionPreference = 'Continue'; $ProgressPreference = 'SilentlyContinue'; $env:PYTHONUTF8 = '1'\n" \
             "[Console]::OutputEncoding = [Text.UTF8Encoding]::new()\n" + script
    encoded = base64.b64encode(script.encode("utf-16-le")).decode()
    done = subprocess.run(["ssh", host, f"powershell -NoProfile -ExecutionPolicy Bypass -OutputFormat Text -EncodedCommand {encoded}"])
    if check and done.returncode:
        sys.exit(f"The PC answered with code {done.returncode}")
    return done.returncode


def copy(source, target):
    subprocess.run(["scp", "-q", source, target], check=True)


def send(host, folder):
    """Copy what changed in the working tree, uncommitted files too, and drop what is gone here."""
    listed = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "-z"], cwd=ROOT, capture_output=True, text=True, check=True)
    files = {f for f in listed.stdout.split("\0") if f and (ROOT / f).is_file()}
    for part in ASSETS:
        files |= {path.relative_to(ROOT).as_posix() for path in (ROOT / part).rglob("*") if path.is_file()}
    # Each file's time and size here, as the PC last got it.
    stamps = {f: f"{(stat := (ROOT / f).stat()).st_mtime_ns} {stat.st_size}" for f in files}
    with tempfile.TemporaryDirectory() as temporary:
        sent, archive = Path(temporary) / "sent.json", Path(temporary) / "source.tgz"
        known = subprocess.run(["scp", "-q", f"{host}:{folder}/sent.json", str(sent)], stderr=subprocess.DEVNULL).returncode == 0
        old = json.loads(sent.read_text()) if known else {}
        changed = sorted(f for f in files if stamps[f] != old.get(f))
        gone = sorted(set(old) - files)
        print(f"Sending {len(changed)} files", flush=True)
        if not changed and not gone:
            return
        with tarfile.open(archive, "w:gz", compresslevel=6, dereference=True) as tar:
            for file in changed:
                tar.add(ROOT / file, file)
        # Until everything is unpacked, no list says what the PC has.
        remote(host, f"New-Item -ItemType Directory -Force '{folder}/src' | Out-Null; Remove-Item '{folder}/sent.json' -ErrorAction SilentlyContinue; exit 0")  # There is none the first time.
        sent.write_text(json.dumps(stamps))
        gone_list = Path(temporary) / "gone.txt"
        gone_list.write_text("\n".join(gone), encoding="utf-8")
        for file in (archive, gone_list):
            copy(str(file), f"{host}:{folder}/{file.name}")
        remote(host, f"""Set-Location '{folder}'
tar.exe -xzf source.tgz -C src
if ($LASTEXITCODE) {{ exit 1 }}
foreach ($old in [IO.File]::ReadAllLines("$PWD/gone.txt")) {{ if ($old) {{ Remove-Item -LiteralPath "src/$old" -Force -ErrorAction SilentlyContinue }} }}
Remove-Item source.tgz, gone.txt""")
        copy(str(sent), f"{host}:{folder}/sent.json")


def fetch(host, folder, names):
    """Bring the results of these cases here."""
    paths = " ".join(f"'windows/{name}'" for name in names)
    with tempfile.TemporaryDirectory() as temporary:
        archive = Path(temporary) / "results.tar"
        remote(host, f"Set-Location '{folder}/src/build/gpui-e2e'; tar.exe -cf ../results.tar {paths}; exit $LASTEXITCODE")
        copy(f"{host}:{folder}/src/build/results.tar", str(archive))
        for name in names:
            run.clear(run.OUTPUT / "windows" / name)
        with tarfile.open(archive) as tar:
            tar.extractall(run.OUTPUT, filter="data")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("host", help="The PC, as `ssh` takes it")
    parser.add_argument("names", nargs="*", help="Windows cases")
    parser.add_argument("--no-build", action="store_true", help="The app has not changed")
    parser.add_argument("--folder", default="project/graffitty-e2e", help="Its folder on the PC, from the home folder")
    args = parser.parse_args()
    every = [path.stem for path in run.discover([]) if path.parent.name == run.WINDOWS]
    if unknown := set(args.names) - set(every):
        sys.exit("No Windows case named: " + ", ".join(sorted(unknown)))
    names = args.names or every
    send(args.host, args.folder)
    # The copy has no Git history to name a version.
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    revision = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    start = f"$env:GRAFFITTY_BUILD_VERSION = '{version}'; $env:GRAFFITTY_BUILD_REVISION = '{revision}'; Set-Location '{args.folder}/src'; if (Test-Path ../env.ps1) {{ . ../env.ps1 }}\n"
    if not args.no_build:
        remote(args.host, start + "uv run --no-project tests/gpui/e2e/build.py; exit $LASTEXITCODE")
    failed = remote(args.host, start + f"uv run tests/gpui/e2e/run.py {' '.join(names)}; exit $LASTEXITCODE", check=False)
    fetch(args.host, args.folder, names)
    run.refresh()
    print(f"Report: {run.OUTPUT / 'index.html'}")
    sys.exit(failed)


if __name__ == "__main__":
    main()
