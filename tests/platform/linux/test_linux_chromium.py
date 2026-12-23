#!/usr/bin/env python3
# /// script
# dependencies = ["websocket-client>=1.8,<2"]
# ///
"""Check the Linux Chromium host's control and GPU frames over SSH.

SSH selects the Linux machine; --exec-prefix optionally enters a container.
Owns disposable profiles, never production data.
"""
import argparse
import json
import os
from pathlib import Path, PurePosixPath
import shlex
import subprocess
import traceback
import uuid

ROOT = Path(__file__).resolve().parents[3]


class Matrix:
    def __init__(self, args):
        self.args = args
        self.prefix = shlex.split(args.exec_prefix)
        self.output = args.artifacts.resolve()
        self.output.mkdir(parents=True, exist_ok=False)
        self.remote = PurePosixPath(args.repo) / ".cache/linux-chromium-e2e" / uuid.uuid4().hex
        self.results = {}

    def command(self, *words):
        return ["ssh", self.args.ssh, shlex.join(self.prefix + [str(w) for w in words])]

    def call(self, *words, **kwargs):
        return subprocess.run(self.command(*words), check=True, timeout=kwargs.pop("timeout", 60), **kwargs)

    def deploy(self):
        for source in [ROOT / "tests/chromium/chromium_linux_backend_e2e.py",
                       ROOT / "tests/chromium/chromium_native_backend_e2e.py",
                       ROOT / "tests/chromium/h264_roundtrip.py", ROOT / "tests/chromium/h264_roundtrip.js"]:
            self.call("python3", "-c", "import os,sys;from pathlib import Path;os.umask(0o077);p=Path(sys.argv[1]);p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(sys.stdin.buffer.read())",
                      self.remote / source.name, input=source.read_bytes(), capture_output=True)

    def record(self, name, action):
        directory = self.output / name
        directory.mkdir()
        try:
            action(directory)
            self.results[name] = {"status": "pass"}
        except Exception as error:
            (directory / "failure.txt").write_text(traceback.format_exc())
            self.results[name] = {"status": "fail", "reason": str(error)}
        (self.output / "results.json").write_text(json.dumps(self.results, indent=2))
        print(name, self.results[name]["status"], flush=True)

    def native(self, platform, backend, output):
        remote_output = self.remote / output.name
        try:
            with (output / "native.log").open("wb") as log:
                self.call("python3", self.remote / "chromium_linux_backend_e2e.py", "--host", self.args.host,
                          "--capture-library", self.args.capture_library, "--platform", platform,
                          "--backend", backend, "--artifacts", remote_output, stdout=log, stderr=subprocess.STDOUT, timeout=300)
        finally:
            with (output / "native-artifacts.tar.gz").open("wb") as archive:
                collected = subprocess.run(self.command("tar", "-C", remote_output, "-czf", "-", "."),
                                           stdout=archive, stderr=subprocess.PIPE, timeout=60)
            if collected.returncode:
                (output / "archive-error.txt").write_bytes(collected.stderr)
        assert collected.returncode == 0, "Native evidence archive could not be collected"

    def resources(self, output):
        with (output / "resources.log").open("wb") as log:
            self.call("cargo", "test", "--locked", "--manifest-path", PurePosixPath(self.args.repo) / "Cargo.toml",
                      "-p", "terminal-resource-monitor", "linux::tests", "--", "--include-ignored",
                      stdout=log, stderr=subprocess.STDOUT, timeout=600)

    def run(self):
        self.deploy()
        if not self.args.skip_resources:
            self.record("linux-resources", self.resources)
        for platform in self.args.platform:
            for backend in self.args.backend:
                self.record(f"{platform}-{backend}-native", lambda out: self.native(platform, backend, out))
        return 1 if any(r["status"] != "pass" for r in self.results.values()) else 0


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssh", required=True, help="SSH host/alias for Linux")
    parser.add_argument("--exec-prefix", default="", help="Optional command inside SSH, e.g. container-enter")
    parser.add_argument("--repo", required=True, help="Absolute Linux checkout path containing current resource-monitor sources")
    parser.add_argument("--host", required=True, help="Absolute Linux Chromium host path")
    parser.add_argument("--capture-library", required=True, help="Absolute Linux capture-test library path")
    parser.add_argument("--platform", action="append", choices=["wayland", "x11"])
    parser.add_argument("--backend", action="append", choices=["chrome", "alloy"])
    parser.add_argument("--skip-resources", action="store_true")
    parser.add_argument("--artifacts", type=Path, required=True, help="Fresh local directory for private evidence")
    args = parser.parse_args()
    for name in ("repo", "host", "capture_library"):
        if not PurePosixPath(getattr(args, name)).is_absolute():
            parser.error(f"--{name.replace('_', '-')} must be absolute")
    args.platform = args.platform or ["wayland", "x11"]
    args.backend = args.backend or ["chrome", "alloy"]
    for name in ("platform", "backend"):
        values = getattr(args, name)
        if len(values) != len(set(values)):
            parser.error(f"duplicate --{name}")
    raise SystemExit(Matrix(args).run())


if __name__ == "__main__":
    main()
