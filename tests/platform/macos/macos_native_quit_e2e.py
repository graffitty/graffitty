"""Run against a development Godot executable and a project with its built macOS extension."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--godot", default="godot")
    parser.add_argument("--project", type=Path, default=Path(__file__).resolve().parents[3] / "frontends/godot/project")
    parser.add_argument("--empty", action="store_true", help="exercise immediate quit with no active session")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="gft-native-quit-") as tmp:
        folder = Path(tmp)
        observer = folder / "observer.dylib"
        subprocess.run(["clang", "-dynamiclib", "-framework", "AppKit",
                        Path(__file__).with_name("quit_reply_observer.m"), "-o", observer], check=True)
        # Target this single child by PID, even when another Godot instance is running.
        request = folder / "request"
        subprocess.run(["clang", "-x", "objective-c", "-", "-framework", "AppKit", "-o", request],
                       input='''#import <AppKit/AppKit.h>
int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc != 2) return 2;
        return [[NSRunningApplication runningApplicationWithProcessIdentifier:atoi(argv[1])] terminate] ? 0 : 1;
    }
}
''', text=True, check=True)
        log = folder / "engine.log"
        env = dict(os.environ, HOME=tmp, DYLD_INSERT_LIBRARIES=str(observer))
        with log.open("w") as output:
            proc = subprocess.Popen([args.godot, "--path", args.project, "--script",
                                     "res://tests/macos_native_quit_smoke.gd", *(["--", "--empty"] if args.empty else [])],
                                    stdout=output, stderr=subprocess.STDOUT, env=env)
            try:
                markers = ["READY native quit"] if args.empty else ["READY native quit", "CANCELED native quit"]
                for marker in markers:
                    deadline = time.monotonic() + 20
                    while marker not in log.read_text() and proc.poll() is None and time.monotonic() < deadline:
                        time.sleep(0.05)
                    if marker not in log.read_text():
                        raise RuntimeError(f"Missing {marker}\n{log.read_text()}")
                    subprocess.run([request, str(proc.pid)], check=True)
                proc.wait(timeout=20)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
        events = [line for line in log.read_text().splitlines() if line.startswith(
            ("REQUEST native", "CANCEL native", "CONFIRM native", "AppKit received reply"))]
        expected = ["REQUEST native quit", "CANCEL native quit", "AppKit received reply NO",
                    "REQUEST native quit", "CONFIRM native quit", "AppKit received reply YES"]
        if args.empty:
            expected = ["REQUEST native quit", "AppKit received reply YES"]
        if proc.returncode or events != expected:
            raise RuntimeError(log.read_text())
        print("PASS", " → ".join(events))


if __name__ == "__main__":
    main()
