#!/usr/bin/env python3
"""Build every Linux release component inside the baseline container."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request
try:
    import tomllib
except ImportError:
    import tomli as tomllib

ROOT = Path(__file__).resolve().parents[2]

ONNXRUNTIME_VERSION = "1.31.1"
# Official Microsoft Linux releases (RHEL 8 / manylinux_2_28): require only
# GLIBC_2.28, GLIBCXX_3.4.22, CXXABI_1.3.11, fitting Ubuntu 22.04's abi.py
# ceilings. Pyke's ort-sys 2.0.0-rc.15 static archives need GLIBC_2.38
# (both arches) and CXXABI_1.3.15 (arm64).
ONNXRUNTIME_RELEASES = {
    "x86_64": (
        f"https://github.com/microsoft/onnxruntime/releases/download/v{ONNXRUNTIME_VERSION}/onnxruntime-linux-x64-{ONNXRUNTIME_VERSION}.tgz",
        "c849e36a1ef3e22d4ff217b9d1ce4a3cf5b9467b975610913ae959ad5b16bdc9",
        f"onnxruntime-linux-x64-{ONNXRUNTIME_VERSION}",
    ),
    "arm64": (
        f"https://github.com/microsoft/onnxruntime/releases/download/v{ONNXRUNTIME_VERSION}/onnxruntime-linux-aarch64-{ONNXRUNTIME_VERSION}.tgz",
        "5317505e2da99be65f8e2775ba3c2afd6d2961fd78aba1bd8f56159f48820c78",
        f"onnxruntime-linux-aarch64-{ONNXRUNTIME_VERSION}",
    ),
}


def run(*args, cwd=ROOT, **kwargs):
    print("+ " + " ".join(map(str, args)), flush=True)
    subprocess.run(list(map(str, args)), cwd=cwd, check=True, **kwargs)


def clean_at(tag, destination, commit=None):
    if commit:
        described = subprocess.run(["git", "rev-parse", "HEAD"], cwd=destination, capture_output=True, text=True)
    else:
        described = subprocess.run(["git", "describe", "--tags", "--exact-match"], cwd=destination, capture_output=True, text=True)
    status = subprocess.run(["git", "status", "--porcelain"], cwd=destination, capture_output=True, text=True)
    return described.returncode == 0 and described.stdout.strip() == (commit or tag) and status.returncode == 0 and not status.stdout


def checkout(url, tag, destination, commit=None):
    """Check out a tag, or a commit for sources whose release has no tag."""
    # A cached checkout keeps its build objects; one that is not clean at the
    # pinned tag (an interrupted clone, a stray edit) is cloned again.
    if destination.exists() and not clean_at(tag, destination, commit):
        print(f"Replacing {destination}: not clean at {tag}", flush=True)
        shutil.rmtree(destination)
    if not destination.exists():
        if commit:
            run("git", "init", "-q", destination)
            run("git", "fetch", "--depth=1", url, commit, cwd=destination)
            run("git", "checkout", "-q", "--detach", "FETCH_HEAD", cwd=destination)
        else:
            run("git", "clone", "--depth=1", "--branch", tag, url, destination)
    if not clean_at(tag, destination, commit):
        raise SystemExit(f"Source must be clean at {tag}: {destination}")


def release(arch):
    """The bundle folder and archive a build writes under dist/."""
    return f"linux-{arch}", f"graffitty-linux-{arch}.tar.gz"


def gpui_build():
    """The release build of the app (CLAUDE.md: release builds only)."""
    return ("cargo", "build", "--release", "--locked", "-p", "graffitty-gpui", "--bin", "graffitty-gpui")


def probed(output):
    """The bundled programs started with --version after export. The app has
    no --version that leaves its window closed, so it is not probed."""
    return [output / "tools/gft", output / "filetree/nvim/bin/nvim"]


def elf_executable(path):
    """Whether `path` is an executable ELF file, checked without running it."""
    path = Path(path)
    if not path.is_file() or not os.access(path, os.X_OK):
        return False
    with path.open("rb") as file:
        return file.read(4) == b"\x7fELF"


def sources_for(cache, build, name, version):
    """Where a pinned third-party source lives: the cache keeps one version of
    each, with its build objects, and drops the others."""
    if cache is None:
        return build / name
    for stale in cache.glob(f"{name}-*"):
        if stale.name != f"{name}-{version}":
            shutil.rmtree(stale)
    return cache / f"{name}-{version}"


def prepare_onnxruntime(arch, build, cache):
    """Fetch and SHA-256-verify Microsoft's manylinux_2_28 ONNX Runtime so the
    release stays within Ubuntu 22.04's glibc 2.35 / libstdc++ 3.4.30 ceilings."""
    url, digest, folder = ONNXRUNTIME_RELEASES[arch]
    archive = (cache or build) / f"{folder}.tgz"
    data = archive.read_bytes() if archive.exists() else b""
    if hashlib.sha256(data).hexdigest() != digest:
        with urllib.request.urlopen(url, timeout=120) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise SystemExit("ONNX Runtime checksum mismatch")
        archive.write_bytes(data)
    # Distinct prefix from the `.tgz` archive name so `sources_for`'s glob
    # never matches the downloaded tarball in a shared cache directory.
    extracted = sources_for(cache, build, "onnxruntime-sdk", f"{arch}-{ONNXRUNTIME_VERSION}")
    runtime = extracted / folder
    if not (runtime / "lib/libonnxruntime.so.1").exists():
        if extracted.exists():
            shutil.rmtree(extracted)
        extracted.mkdir(parents=True)
        with tarfile.open(archive, "r:gz") as tar:
            tar.extractall(extracted, filter="data")
    return runtime


def gpui_env(ort_root, env=None):
    """Environment for linking graffitty-gpui against the staged ONNX Runtime
    shared library; shared_libraries.py rewrites the rpath to $ORIGIN/lib."""
    merged = dict(os.environ if env is None else env)
    lib_dir = str(Path(ort_root) / "lib")
    merged["ORT_LIB_PATH"] = lib_dir
    merged["ORT_PREFER_DYNAMIC_LINK"] = "1"
    rpath = f"-C link-arg=-Wl,-rpath,{lib_dir}"
    existing = merged.get("RUSTFLAGS", "").strip()
    merged["RUSTFLAGS"] = f"{existing} {rpath}".strip()
    return merged


def build_chromium_host(arch, build, cache, jobs):
    """The Chromium runtime: the pinned CEF SDK and the Graffitty host built
    against it (apps/server/chromium/build-linux.sh). Returns its folder."""
    artifacts = ROOT / f"fork/cef/artifacts/linux-{'x64' if arch == 'x86_64' else 'arm64'}"
    archive = artifacts / f"cef-linux-{'x64' if arch == 'x86_64' else 'arm64'}-sdk.tar.zst"
    if not archive.is_file():
        raise SystemExit(f"Fetch the CEF SDK first: {artifacts}.dvc")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    extracted = sources_for(cache, build, "cef", digest[:16])
    sdk = extracted / f"graffitty-linux-{'x64' if arch == 'x86_64' else 'arm64'}"
    verify = ["sha256sum", "--quiet", "--check", artifacts / "SHA256SUMS-sdk-files"]
    if not sdk.is_dir() or subprocess.run(list(map(str, verify)), cwd=sdk).returncode:
        if extracted.exists():
            shutil.rmtree(extracted)
        extracted.mkdir(parents=True)
        run("tar", "--zstd", "-xf", archive, "-C", extracted)
        run(*verify, cwd=sdk)
    run("bash", "apps/server/chromium/build-linux.sh", env=dict(os.environ, CEF_ROOT=str(sdk), BUILD_JOBS=str(jobs)))
    host = ROOT / "dist" / (ROOT / "dist/chromium-host-path.txt").read_text().strip()
    return host.parent


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--check", action="store_true", help="Run native packaging tests without a full build")
    p.add_argument("--cache", type=Path, help="Persistent cache: toolchains, downloads, Cargo output and Neovim builds")
    args = p.parse_args()
    os.environ["LC_ALL"] = "C"
    if platform.libc_ver() != ("glibc", "2.35"):
        raise SystemExit("Use the Ubuntu 22.04 build container (glibc 2.35)")
    if args.check:
        run("python3", "-m", "unittest", "discover", "-s", "packaging/linux", "-p", "test_*.py")
        run("python3", "packaging/linux/test_relocation.py")
        return
    if args.jobs < 1:
        p.error("--jobs must be positive")
    machine = platform.machine()
    arch = {"aarch64": "arm64", "x86_64": "x86_64"}[machine]
    target = f"{machine}-unknown-linux-gnu"
    config = tomllib.loads((ROOT / "mise.toml").read_text())["tools"]
    build = ROOT / "build/native"
    build.mkdir(parents=True, exist_ok=True)
    cache = args.cache.resolve() if args.cache else None
    if cache:
        cache.mkdir(parents=True, exist_ok=True)
        os.environ["RUSTUP_HOME"] = str(cache / "rustup")
        os.environ["CARGO_HOME"] = str(cache / "cargo")
        os.environ["PATH"] = f"{cache / 'cargo/bin'}:{os.environ['PATH']}"
        os.environ["UV_CACHE_DIR"] = str(cache / "uv")
    cargo_target = cache / "target" if cache else ROOT / "target"
    os.environ["CARGO_BUILD_TARGET"] = target
    os.environ["CARGO_TARGET_DIR"] = str(cargo_target)
    os.environ["CARGO_BUILD_JOBS"] = str(args.jobs)
    if not shutil.which("cargo"):
        with urllib.request.urlopen("https://sh.rustup.rs", timeout=120) as response:
            installer = build / "rustup.sh"
            installer.write_bytes(response.read())
        run("sh", installer, "-y", "--profile", "minimal", "--default-host", target)
    elif cache:
        # A cached toolchain follows stable like a fresh install would.
        run("rustup", "update", "--no-self-update", "stable")
    zig_version = config["zig"]
    if not Path("/opt/zig/zig").exists():
        with urllib.request.urlopen("https://ziglang.org/download/index.json", timeout=120) as response:
            zig_release = json.load(response)[zig_version][f"{machine}-linux"]
        archive = (cache or build) / f"zig-{zig_version}-{machine}.tar.xz"
        data = archive.read_bytes() if archive.exists() else b""
        if hashlib.sha256(data).hexdigest() != zig_release["shasum"]:
            with urllib.request.urlopen(zig_release["tarball"], timeout=120) as response:
                data = response.read()
            if hashlib.sha256(data).hexdigest() != zig_release["shasum"]:
                raise SystemExit("Zig checksum mismatch")
            archive.write_bytes(data)
        # Extract on the container filesystem; Zig has many small files and
        # does not belong in the source bind mount.
        with tempfile.TemporaryDirectory(prefix="graffitty-zig-", dir="/opt") as temporary:
            with tarfile.open(archive) as tar:
                directory = tar.getmembers()[0].name.split("/")[0]
                tar.extractall(temporary, filter="data")
            shutil.move(Path(temporary) / directory, "/opt/zig")
    if subprocess.check_output(["zig", "version"], text=True).strip() != zig_version:
        raise SystemExit("Installed Zig does not match mise.toml")
    run("python3", "tools/build_info.py")
    run("python3", "tools/build_chromium_video.py", "--target", target)
    os.environ["GRAFFITTY_VIDEO_REQUIRED"] = "1"
    run("cargo", "build", "--release", "--locked", "-p", "graffitty-cli")
    run("uv", "run", "--no-project", "--with", "websocket-client>=1.8,<2", "python",
        "-m", "unittest", "discover", "-s", "tests/server", "-p", "test_terminal_scene.py",
        env=dict(os.environ, GRAFFITTY_TEST_SERVER=str(cargo_target / f"{target}/release/gft")))
    ort = prepare_onnxruntime(arch, build, cache)
    run(*gpui_build(), env=gpui_env(ort))
    gpui = cargo_target / f"{target}/release/graffitty-gpui"
    # Pages render in the session server's Chromium.
    chromium = build_chromium_host(arch, build, cache, args.jobs)
    lock = json.loads((ROOT / "packaging/filetree/lock.json").read_text())
    nvim = sources_for(cache, build, "neovim", "v" + lock["neovim"]["version"])
    checkout("https://github.com/neovim/neovim.git", "v" + lock["neovim"]["version"], nvim)
    prefix = build / "neovim-install"
    run("make", f"-j{args.jobs}", "CMAKE_BUILD_TYPE=Release", f"CMAKE_INSTALL_PREFIX={prefix}", cwd=nvim)
    run("make", "install", cwd=nvim)
    run("python3", "tools/build_filetree_runtime.py", "--neovim-prefix", prefix)
    server = cargo_target / f"{target}/release/gft"
    run("python3", "packaging/linux/prepare_bundle.py",
        "--gpui", gpui, "--server", server, "--chromium-runtime", chromium,
        "--onnxruntime", ort)
    folder, archive = release(arch)
    output = ROOT / "dist" / folder
    if not (ROOT / "dist" / archive).is_file():
        raise SystemExit(f"The export did not write dist/{archive}")
    if not elf_executable(output / "gft-gui"):
        raise SystemExit(f"{output / 'gft-gui'} is not the app's executable")
    run("python3", "packaging/linux/check_bundle.py", output)
    for binary in probed(output):
        run(binary, "--version")


if __name__ == "__main__":
    main()
