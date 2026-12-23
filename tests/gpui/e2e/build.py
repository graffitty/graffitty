#!/usr/bin/env python3
"""Build the windowless GPUI test app and the server it uses (target/e2e/)."""
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
from mise_tasks import native_build_environment  # noqa: E402


def windows():
    """The same two programs, ConPTY beside the server, and the Chromium host if its files are here."""
    powershell = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]
    done = subprocess.run([*powershell, """$ErrorActionPreference = 'Stop'
. ./tools/prepare-windows-video.ps1
$ErrorActionPreference = 'Continue'
cargo build --locked --profile e2e -p graffitty-gpui --bin graffitty-gpui --features e2e; if ($LASTEXITCODE) { exit 1 }
cargo build --locked --profile e2e -p graffitty-cli --bin gft; exit $LASTEXITCODE"""], cwd=ROOT, env=native_build_environment())
    if done.returncode:
        sys.exit("The Windows build failed")
    sys.path.insert(0, str(ROOT / "packaging/windows"))
    from prepare_bundle import stage_conpty
    stage_conpty(ROOT / "target/e2e")
    subprocess.run([sys.executable, str(ROOT / "tools/build_filetree_runtime.py")], cwd=ROOT, check=True)
    sdk, runtime = os.environ.get("GRAFFITTY_CEF_SDK"), ROOT / "fork/cef/artifacts/windows-x64/cef-windows-x64-runtime.zip"
    if not sdk or not runtime.is_file():
        print("No Chromium SDK (GRAFFITTY_CEF_SDK) or runtime (dvc pull): the browser case will report it missing.")
        return
    host = ROOT / "dist/chromium-windows/graffitty_chromium.exe"
    sources = [Path(__file__), runtime, *(ROOT / "apps/server/chromium").glob("*.*")]
    if not host.exists() or host.stat().st_mtime < max(path.stat().st_mtime for path in sources):
        subprocess.run([*powershell, "& ./apps/server/chromium/build-windows.ps1 -CefRoot $env:GRAFFITTY_CEF_SDK; exit $LASTEXITCODE"], cwd=ROOT, check=True)
        os.utime(host)


subprocess.run(["uv", "run", str(ROOT / "tools/build_info.py")], cwd=ROOT, check=True)
if sys.platform == "win32":
    windows()
    sys.exit()
subprocess.run([sys.executable, str(ROOT / "tools/build_chromium_video.py")], cwd=ROOT, check=True)
for package in (["-p", "graffitty-gpui", "--bin", "graffitty-gpui", "--features", "e2e"],
                ["-p", "graffitty-cli", "--bin", "gft"]):
    subprocess.run(["cargo", "build", "--locked", "--profile", "e2e", *package],
                   cwd=ROOT, env=native_build_environment(), check=True)


def chromium_host():
    """A copy of the Chromium host that can never show a window, for browser panes."""
    sdk = ROOT / "fork/cef/artifacts/macos-arm64/sdk"
    if not sdk.exists():
        print("No Chromium SDK (dvc pull assets.dvc): cases with browser panes will report it missing.")
        return
    name = ROOT / "dist/chromium-host-path.txt"
    if not name.exists():
        subprocess.run(["bash", str(ROOT / "apps/server/chromium/build.sh")], check=True)
    built = ROOT / "dist" / name.read_text().strip()
    bundle = built.parents[2]
    host = ROOT / "target/e2e/Chromium GPU Host.app"
    probe, stamp = host / "Contents/MacOS/probe", host.with_suffix(".stamp")
    sources = [built, ROOT / "frontends/gpui/src/e2e_guard.m", Path(__file__), *(ROOT / "apps/server/chromium").glob("*.[hm]*")]
    if stamp.exists() and stamp.stat().st_mtime > max(path.stat().st_mtime for path in sources):
        return
    subprocess.run(["rm", "-rf", str(host)], check=True)
    subprocess.run(["cp", "-Rc", str(bundle), str(host)], check=True)
    guard = host.with_name("chromium-guard.o")
    subprocess.run(["clang", "-O2", "-fobjc-arc", "-arch", "arm64", "-mmacosx-version-min=12.0", "-c",
                    str(ROOT / "frontends/gpui/src/e2e_guard.m"), "-o", str(guard)], check=True)
    start = 'extern "C" void graffitty_e2e_guard(void);\n__attribute__((constructor)) static void guard() { graffitty_e2e_guard(); }\n'
    subprocess.run(["clang++", "-std=c++20", "-O2", "-fobjc-arc", "-arch", "arm64", "-mmacosx-version-min=12.0", "-I", str(sdk),
                    str(ROOT / "apps/server/chromium/host.mm"), "-x", "objective-c++", "-", "-x", "none",
                    str(guard), str(sdk / "libcef_dll_wrapper.a"),
                    *(word for name in ("Cocoa", "Metal", "IOSurface") for word in ("-framework", name)), "-o", str(probe)],
                   input=start, text=True, check=True)
    subprocess.run(["codesign", "--force", "--deep", "--sign", "-", str(host)], check=True)
    stamp.touch()


if sys.platform == "darwin":
    chromium_host()
