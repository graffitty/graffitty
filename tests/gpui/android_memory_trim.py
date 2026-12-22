"""Verify a simulated Android memory warning reaches the running Graffitty render loop.

Launch the app first. This checks delivery only. It cannot establish a GPU
memory budget or reproduce an Android low-memory kill.
"""
import argparse
import re
import subprocess
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--package", default="com.graffitty.client")
    args = parser.parse_args()
    if not re.fullmatch(r"com\.graffitty\.[a-zA-Z0-9_.]+", args.package):
        parser.error("Expected a Graffitty package")

    def adb(*command):
        return subprocess.check_output(
            ["adb", "-s", args.serial, *command], text=True, timeout=15
        ).strip()

    pid = adb("shell", "pidof", args.package)
    if not pid.isdecimal():
        raise SystemExit("Expected one running app process")

    def messages():
        return adb("logcat", "-d", "--pid=" + pid, "-v", "threadtime", "graffitty:I", "*:S")

    previous = set(messages().splitlines())
    adb("shell", "am", "send-trim-memory", args.package, "RUNNING_CRITICAL")
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        lines = [line for line in messages().splitlines() if line not in previous]
        if adb("shell", "pidof", args.package) != pid:
            raise SystemExit("App process changed during trim")
        requested = False
        for line in lines:
            if "Android memory trim requested (level 15)" in line:
                requested = True
            if requested and "Android memory trim dispatched" in line:
                print("PASS: simulated RUNNING_CRITICAL reached the render loop")
                return
        time.sleep(0.25)
    raise SystemExit("Missing trim request or dispatch in logcat")


if __name__ == "__main__":
    main()
