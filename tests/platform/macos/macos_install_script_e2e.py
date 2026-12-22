#!/usr/bin/env python3
"""Test: install.sh upgrades Graffitty on macOS without closing anything.

Steps:
1. Serve `--archive` to `packaging/install.sh` under one release tag in a
   temporary directory instead of GitHub.
2. Install the first release into a private Applications folder.
3. Start one attached session and one detached session with distinct input.
4. Skip the identical archive without handoff, install a republished archive
   without handoff (leaving the running server and window untouched), then
   hand off on the matching archive with `GRAFFITTY_HANDOFF=1`.

Passes when, after step 4:
- Both programs keep their process IDs, screen contents and independent input.
- The server runs from the new app bundle.
- The window has reopened on the same session. Its process runs the new
  bundle's executable, signed as `com.graffitty.app`.
- `gft` and `gft-gui` in the bin folder are still links into the app, and
  they now reach the new bundle's files.

Run:

    python3 tests/platform/macos/macos_install_script_e2e.py --archive dist/graffitty-macos-arm64.tar.gz

Notes:
- A Graffitty window opens while the test runs.
- All state is in the temporary directory. Your own installation is not touched.
"""
import argparse
import ctypes
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import re
import plistlib
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / d) for d in ("tests/server", "packaging/linux")]
from test_installer import install_script  # noqa: E402
from test_terminal_holder import DRIVER, alive  # noqa: E402

LSREGISTER = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
LIBPROC = ctypes.CDLL("/usr/lib/libproc.dylib")
APP_ID = "com.graffitty.app"
COMMANDS = ("gft", "gft-gui")


def executable(pid):
    """The file a running process executes, wherever its bundle has moved since."""
    buffer = ctypes.create_string_buffer(4096)  # PROC_PIDPATHINFO_MAXSIZE
    assert LIBPROC.proc_pidpath(pid, buffer, len(buffer)) > 0, f"no executable path for process {pid}"
    return Path(os.fsdecode(buffer.value))


def signed_identifier(pid):
    """The code signing identifier of the running process (not of a file on disk)."""
    shown = subprocess.run(["codesign", "--display", "--verbose=1", str(pid)], capture_output=True, text=True)
    found = re.search(r"^Identifier=(.+)$", shown.stdout + shown.stderr, re.M)
    assert shown.returncode == 0 and found, f"codesign could not show process {pid}: {shown.stderr}"
    return found.group(1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--previous-app", type=Path, help="Start from a private copy of an earlier signed Graffitty.app")
    arguments = parser.parse_args()
    archive = arguments.archive.resolve()
    # Keep this path short: Unix socket paths under it are limited to 104 bytes on macOS.
    root = Path(tempfile.mkdtemp(prefix="gfti", dir="/tmp")).resolve()
    applications = root / "Applications"
    applications.mkdir()
    app = applications / "Graffitty.app"
    cli = root / "bin/gft"
    env = {key: value for key, value in os.environ.items() if not key.startswith(("GRAFFITTY_", "TMUX", "CODEX_"))}
    for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
        env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
    descriptor = root / "state/graffitty/server.json"
    driver = root / "driver.sh"
    driver.write_text(DRIVER)
    driver.chmod(0o755)
    (root / "config/graffitty").mkdir(parents=True)
    (root / "config/graffitty/server.toml").write_text(f'[terminal]\nshell = ["{driver}"]\nlogin_shell = false\n')
    env.update(GRAFFITTY_SERVER_DESCRIPTOR=str(descriptor), HOLD_DIR=str(root))
    version = "v0.0.16"
    releases = root / "releases"
    releases.mkdir()
    local_archive = releases / archive.name
    shutil.copyfile(archive, local_archive)

    def publish():
        checksum = hashlib.sha256()
        with local_archive.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                checksum.update(block)
        (releases / f"{version}.txt").write_text(
            f"{checksum.hexdigest()}  graffitty-macos-arm64.tar.gz  {local_archive.name}\n")

    def install(skip=False, requested=version, handoff=False):
        install_env = dict(
            env,
            GRAFFITTY_RELEASES=str(releases),
            GRAFFITTY_INSTALL_SKIP_IF_EXISTS=str(int(skip)),
            GRAFFITTY_VERSION=requested,
            GRAFFITTY_APP_DIR=str(applications),
            GRAFFITTY_BIN_DIR=str(root / "bin"),
        )
        if handoff:
            install_env["GRAFFITTY_HANDOFF"] = "1"
        result = subprocess.run(
            ["sh"], input=install_script("install_macos"), text=True, capture_output=True, timeout=600,
            env=install_env)
        assert result.returncode == 0, f"install.sh {version}:\n{result.stdout}{result.stderr}"
        return result.stderr

    def gft(*args, pane=None):
        environment = dict(env)
        if pane is not None:
            for line in (root / f"{pane}.env").read_text().splitlines():
                key, _, value = line.partition("=")
                environment[key] = value
        result = subprocess.run([cli, *args], env=environment, capture_output=True, text=True, timeout=90)
        assert result.returncode == 0 and '"error"' not in result.stdout, f"gft {' '.join(args)}: {result.stdout}{result.stderr}"
        return result.stdout

    def wait(ready, what, seconds=90):
        deadline = time.monotonic() + seconds
        while True:
            try:
                value = ready()
            except (OSError, ValueError, AssertionError, subprocess.SubprocessError):
                value = None
            if value:
                return value
            assert time.monotonic() < deadline, f"Timed out waiting for {what}"
            time.sleep(.2)

    def windows(previous=False):
        """Process ids of the installed app's windows.

        With `previous`, also match a Godot app from before 0.0.16. Its
        `Contents/MacOS/Graffitty` launcher replaces itself with
        `Contents/MacOS/GraffittyRuntime`, which runs the window.
        """
        name = "Graffitty(Runtime)?" if previous else "Graffitty"
        found = subprocess.run(["pgrep", "-f", "^" + re.escape(str(app / "Contents/MacOS")) + "/" + name + "( |$)"],
                               capture_output=True, text=True).stdout.split()
        return {int(pid) for pid in found}

    def sessions():
        return json.loads(gft("session", "list", "--json"))

    def programs():
        try:
            return [int(pid) for pid in (root / "pids").read_text().split()]
        except OSError:
            return []

    def screen(pane):
        return gft("terminal", "get-text", pane=pane)

    def running_bundle(pid):
        """The bundle a window process runs from, its executable and its bundle identifier."""
        path = executable(pid)
        bundle = path.parents[2]
        info = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())["CFBundleIdentifier"]
        return bundle, path.relative_to(bundle), info

    def command_links():
        """Each command link's target text and the inode of the file it reaches."""
        found = {}
        for name in COMMANDS:
            link = root / "bin" / name
            assert link.is_symlink(), f"{link} is a link, not a copy"
            target = Path(os.readlink(link))
            assert target == app / "Contents/Resources/graffitty/tools" / name, f"{link} -> {target}"
            assert link.resolve().is_file() and os.access(link, os.X_OK), f"{link} reaches an executable"
            found[name] = (target, link.stat().st_ino)
        return found

    try:
        publish()
        assert "gft server restart --relaunch" in install()
        original = cli.stat().st_ino
        (releases / "latest.txt").write_text("v0.0.15\n")
        assert "Keeping the installed app" in install(skip=True, requested="latest")
        assert cli.stat().st_ino == original
        assert "No session server is running" in install(handoff=True)
        assert cli.stat().st_ino != original, "rerunning the command replaces even an identical release"
        assert (app / "Contents/MacOS/Graffitty").is_file() and cli.resolve().is_file(), "the app and its command are installed"
        assert not list(applications.glob(".graffitty-install.*")), "nothing is left beside the app"
        installed_links = command_links()
        print("PASS install.sh installs the app and links its commands")

        if arguments.previous_app:
            # Keep the original and its Launch Services registration untouched.
            app.rename(root / "candidate.noindex")
            shutil.copytree(arguments.previous_app, app, symlinks=True)
            subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
            assert plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleIdentifier"] != "com.graffitty.app"

        subprocess.Popen([app / "Contents/MacOS/Graffitty"], env=env, cwd=root, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        pane = wait(lambda: next(iter(programs()), None), "the terminal's program")
        wait(lambda: sessions()[0]["attached"], "the window to show its session")
        opened = wait(lambda: windows(previous=bool(arguments.previous_app)), "the app's window")
        old_id = plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleIdentifier"]
        for pid in opened:
            shown = running_bundle(pid)
            assert (shown[0], shown[2]) == (app, old_id), f"window {pid} runs the app installed first: {shown}"
        server = json.loads(descriptor.read_text())["pid"]
        gft("terminal", "send-text", "--text", "before", "--enter", pane=pane)
        wait(lambda: "got:before" in screen(pane), "the program's first reply")
        gft("session", "new", "-d", "-s", "background", "-c", str(root))
        other = wait(lambda: next((pid for pid in programs() if pid != pane), None),
                     "a program in the detached session")
        gft("terminal", "send-text", "--text", "hidden-before", "--enter", pane=other)
        wait(lambda: "got:hidden-before" in screen(other), "the detached program's first reply")
        before = sessions()
        assert len(before) == 2 and sum(bool(row["attached"]) for row in before) == 1
        print("PASS the installed app runs distinct attached and detached programs")

        parked_archive = local_archive.with_suffix(".away")
        if not arguments.previous_app:
            local_archive.rename(parked_archive)
            try:
                skipped = install(skip=True)
            finally:
                parked_archive.rename(local_archive)
            assert "archive SHA-256 matches" in skipped, skipped
            assert "gft server restart --relaunch" in skipped, skipped
            assert json.loads(descriptor.read_text())["pid"] == server, "skipping restarted the server"
            assert windows() == opened, "skipping touched the running window"
        # A second gzip member changes the published digest but preserves the signed app.
        with local_archive.open("ab") as stream:
            stream.write(gzip.compress(b""))
        publish()
        staged_only = install(skip=True)
        assert "gft server restart --relaunch" in staged_only, staged_only
        assert plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleIdentifier"] == "com.graffitty.app"
        assert json.loads(descriptor.read_text())["pid"] == server, "default install restarted the server"
        assert windows(previous=bool(arguments.previous_app)) == opened, "default install touched the running window"
        # Opting into handoff runs `gft internal update finish` even when the archive SHA-256 already matches.
        local_archive.rename(parked_archive)
        try:
            result = install(skip=True, handoff=True)
        finally:
            parked_archive.rename(local_archive)
        assert "archive SHA-256 matches" in result, result
        assert "2 terminal(s) kept" in result, result
        assert alive(pane) and alive(other), "both programs survived"
        current = wait(lambda: json.loads(descriptor.read_text())["pid"] != server
                       and json.loads(descriptor.read_text())["pid"], "the upgraded server")
        command = subprocess.run(["ps", "-o", "command=", "-p", str(current)], capture_output=True, text=True).stdout
        assert command.startswith(str(app)), f"the server runs from the installed bundle: {command}"
        gft("terminal", "send-text", "--text", "after", "--enter", pane=pane)
        wait(lambda: "got:after" in screen(pane), "the program's reply after the upgrade")
        assert "got:before" in screen(pane), "the screen kept its output from before the upgrade"
        assert (root / f"{pane}.input").read_text().split() == ["before", "after"], "input reached the same program"
        assert not list(applications.glob(".graffitty-install.*")), "the replaced bundle is gone"
        updated_links = command_links()
        for name, (target, reached) in updated_links.items():
            assert target == installed_links[name][0], f"{name} keeps the same link text"
            assert reached == (app / "Contents/Resources/graffitty/tools" / name).stat().st_ino, \
                f"{name} reaches the new bundle's file"
            assert reached != installed_links[name][1], f"{name} no longer reaches the replaced file"
        gft("terminal", "send-text", "--text", "hidden-after", "--enter", pane=other)
        wait(lambda: "got:hidden-after" in screen(other), "the detached program after upgrade")
        assert "got:hidden-before" in screen(other)
        assert (root / f"{other}.input").read_text().split() == ["hidden-before", "hidden-after"]
        print("PASS the upgrade preserved both programs, screens, input streams and command links")

        reopened = wait(lambda: windows() - opened, "the window to reopen")
        wait(lambda: not any(alive(pid) for pid in opened), "the replaced version's window to leave")
        def attachment_state(rows):
            return {row["id"]: bool(row["attached"]) for row in rows}

        wait(lambda: attachment_state(sessions()) == attachment_state(before),
             "the original window to reopen with the background session still detached")
        time.sleep(3)
        assert all(alive(pid) for pid in reopened), "the reopened window stays"
        assert attachment_state(sessions()) == attachment_state(before) and programs() == [pane, other], "the reopened window resumed, and opened nothing new"
        for pid in reopened:
            shown = running_bundle(pid)
            assert shown == (app, Path("Contents/MacOS/Graffitty"), APP_ID), f"reopened window {pid} runs the updated bundle: {shown}"
            assert signed_identifier(pid) == APP_ID, f"reopened window {pid} is signed as {APP_ID}"
        assert "archive SHA-256 matches" in install(skip=True), "the relaunched app held the installer lock"
        assert command_links() == updated_links, "a skipped install leaves the command links alone"
        print("PASS the window reopened on the same session, from the updated bundle, and released the install lock")
    finally:
        for pid in windows(previous=True):
            os.kill(pid, signal.SIGKILL)
        for pid in subprocess.run(["pgrep", "-f", str(root)], capture_output=True, text=True).stdout.split():
            if int(pid) != os.getpid():
                os.kill(int(pid), signal.SIGKILL)
        for pid in programs():
            if alive(pid):
                os.kill(pid, signal.SIGKILL)
        subprocess.run([LSREGISTER, "-u", str(app)], capture_output=True)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    main()
