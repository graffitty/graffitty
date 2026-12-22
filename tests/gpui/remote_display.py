# /// script
# dependencies = ["websocket-client>=1.8,<2"]
# ///
"""Exercise remote multi-monitor and detach on a non-default session, including PTY and lease lifetime.

First, an empty network server: signing in asks for one session by itself. A
refusal (the fixture shell is missing) keeps Retry and Cancel up without asking
again. Two quick Enter presses send one retry. Escape dismisses it before the
reply arrives. Mouse clicks also check the covered New Tab button, Retry,
Cancel and a second selection of the same server. With the shell back,
a new sign-in creates one session and its shell echoes input.

Add --linked with a Chromium host available to the test server to exercise a split presentation.
Add --reuse-only to verify Sessions connects and returns home in one window.
Add --empty-only to run just the empty-server scenarios.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/server"))
from screen_checks import HiddenDisplay
from test_session_transfer import Peer
from test_terminal_scene import Owner, SERVER

GPUI = Path(os.environ.get("GRAFFITTY_TEST_GPUI", ROOT / "target/debug/graffitty-gpui"))


def frontend_env(root):
    inherited = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
    env = dict(inherited, HOME=root, GRAFFITTY_BIN=str(SERVER), GRAFFITTY_SERVER=str(SERVER),
               PATH=str(SERVER.parent) + os.pathsep + os.environ["PATH"])
    for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
        env[f"XDG_{kind}_HOME"] = str(Path(root) / kind.lower())
    return env


def listed_sessions(owner):
    """The server's inventory over RPC; unlike a local attach it creates nothing."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
    env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(owner.descriptor)
    listed = subprocess.run([SERVER, "session", "list", "--json"], env=env,
                            capture_output=True, text=True, timeout=10, check=True)
    return json.loads(listed.stdout)


def empty_server(sessions_connect=False):
    with tempfile.TemporaryDirectory(prefix="gft-empty-") as root, Owner(network=True, empty=True) as owner:
        descriptor = json.loads(owner.descriptor.read_text())
        launch = Path(root) / "launch.json"
        launch.touch(mode=0o600)
        launch.write_text(json.dumps({"url": descriptor["url"], "token": descriptor["token"]}))
        env = frontend_env(root)
        assert listed_sessions(owner) == [], "The fixture server is not empty"

        def replay(*extra):
            result = subprocess.run([GPUI, "--smoke-test", "--test-remote-display",
                                     "--test-remote-empty", *extra, f"--remote-connection={launch}"],
                                    env=env, capture_output=True, text=True, timeout=60)
            output = result.stdout + result.stderr
            print(output, end="")
            assert result.returncode == 0, f"Empty-server replay {extra} exited {result.returncode}"
            return output

        if not sessions_connect and os.name != "nt":
            # A real server refusal: the server cannot start its shell.
            shell = owner.path / "writer.py"
            unavailable = shell.with_name("writer.py.unavailable")
            shell.rename(unavailable)
            try:
                for clicks in (False, True):
                    extra = ["--test-remote-empty-click"] if clicks else []
                    output = replay("--test-remote-empty-refused", *extra)
                    assert "Cancelled Retry drained its refusal and returned to Servers." in output, output
                    assert "Empty server refusal: Retry and Cancel stayed up" in output, output
                    if clicks:
                        assert "Dispatched mouse clicks on Retry and Cancel." in output, output
                        assert "Selecting the connected server again produced one new refusal." in output, output
                    refusals = output.count("Could not create session:")
                    expected = 3 if clicks else 2
                    assert refusals == expected, f"Expected {expected} refusals, saw {refusals}"
                    assert listed_sessions(owner) == [], "A refused request left a session"
                    route = "mouse" if clicks else "keyboard"
                    print(f"PASS Refused creation retries once and stays cancelled after a late refusal ({route})")
            finally:
                unavailable.rename(shell)
        elif not sessions_connect:
            print("SKIP Missing-shell refusal requires a POSIX fixture")

        marker = "empty-" + uuid4().hex[:12]
        payload = Path(root) / "empty-payload"
        payload.write_text(marker)
        env.update(GFT_TEST_DISPLAY_PAYLOAD=str(payload), GFT_TEST_DISPLAY_MARKER=marker)
        output = replay("--test-sessions-connect") if sessions_connect else replay()
        assert f"its shell echoed {marker}." in output, output
        assert "Could not create session:" not in output, "The accepted first session was refused"
        sessions = listed_sessions(owner)
        assert len(sessions) == 1, f"Expected exactly one created session, got {sessions}"
        print("PASS Empty server sign-in creates one session and attaches its live shell")
        # A second viewer can still be acting on the initial empty inventory.
        late = Peer(descriptor["local"], workspace=sessions[0]["id"])
        try:
            reply = late.action("session_new", if_empty=True)
            assert reply["type"] == "ack" and reply["id"] == late.workspace
            invalid = late.action("session_new", if_empty="yes")
            assert invalid["type"] == "error" and "if_empty" in invalid["message"]
            assert [s["id"] for s in listed_sessions(owner)] == [late.workspace]
        finally:
            late.socket.close()


def restore_remote_view(root, descriptor, workspace):
    """Reopen a second tab and its camera in a fresh client of the same server."""
    folder = Path(root) / "view-replay"
    folder.mkdir()
    launch = folder / "launch.json"
    launch.touch(mode=0o600)
    launch.write_text(json.dumps({
        "url": descriptor["url"], "token": descriptor["token"], "initial_session": workspace,
    }))
    env = dict(frontend_env(str(folder)), GFT_TEST_DISPLAY_SESSION=str(workspace))
    targets = []
    for phase in ("save", "restore"):
        result = subprocess.run([GPUI, "--smoke-test", "--test-remote-display", f"--remote-connection={launch}"],
                                env=dict(env, GFT_TEST_REMOTE_VIEW=phase), text=True, capture_output=True, timeout=60)
        assert result.returncode == 0, (result.stdout, result.stderr)
        rows = [line for line in result.stdout.splitlines() if line.startswith("Remote view target ")]
        assert len(rows) == 1, (result.stdout, result.stderr)
        targets.append(rows[0])
    assert targets[0] == targets[1], targets


def connect_all():
    with (tempfile.TemporaryDirectory(prefix="gft-batch-") as root,
          Owner(network=True, empty=True) as first, Owner(network=True, empty=True) as second):
        connections = []
        for owner in (first, second):
            descriptor = json.loads(owner.descriptor.read_text())
            connections.append({"url": descriptor["url"], "token": descriptor["token"]})
        launch = Path(root) / "batch.json"
        launch.touch(mode=0o600)
        launch.write_text(json.dumps({"connections": connections}))
        result = subprocess.run([GPUI, "--smoke-test", "--test-remote-display",
                                 "--test-sessions-connect", f"--remote-connections={launch}"],
                                env=frontend_env(root), capture_output=True, text=True, timeout=60)
        assert result.returncode == 0, (result.stdout, result.stderr)
        assert all(len(listed_sessions(owner)) == 1 for owner in (first, second))
        print("PASS Connect all keeps two live servers in two windows, reusing the original")


def main():
    # The server puts Unix holder sockets under its test state directory.
    if sys.platform == "darwin":
        tempfile.tempdir = os.environ["TMPDIR"] = "/tmp"
    empty_server(sessions_connect=True)
    connect_all()
    if "--reuse-only" in sys.argv:
        return
    empty_server()
    if "--empty-only" in sys.argv:
        return
    with tempfile.TemporaryDirectory(prefix="gft-display-") as root, Owner(network=True, empty=True, chromium_host=os.environ.get("GRAFFITTY_CHROMIUM_HOST")) as owner:
        descriptor = json.loads(owner.descriptor.read_text())
        first = Peer(descriptor["local"], "display-first", new=True)
        target = Peer(descriptor["local"], "display-target", new=True)
        try:
            restore_remote_view(root, descriptor, first.workspace)
            launch = Path(root) / "launch.json"
            launch.touch(mode=0o600)
            launch.write_text(json.dumps({
                "url": descriptor["url"], "token": descriptor["token"], "initial_session": target.workspace,
            }))
            env = dict(frontend_env(root), GFT_TEST_DISPLAY_SESSION=str(target.workspace))
            payload = Path(root) / "display-payload"
            env["GFT_TEST_DISPLAY_PAYLOAD"] = str(payload)
            if sys.platform == "darwin":
                HiddenDisplay.start(Path(root))
                if HiddenDisplay.id:
                    env["GFT_TEST_SECOND_DISPLAY"] = HiddenDisplay.id
            scenarios = [[], ["--test-remote-monitor"]]
            if "--linked" in sys.argv:
                scenarios.append(["--test-remote-linked"])
            for extra in scenarios:
                marker = "peer-" + uuid4().hex[:12]
                # Earlier scenarios may leave the cursor at the right margin.
                payload.write_text("\r\n" + marker)
                env["GFT_TEST_DISPLAY_MARKER"] = marker
                subprocess.run([GPUI, "--smoke-test", "--test-remote-display", *extra,
                                f"--remote-connection={launch}"], env=env, check=True, timeout=60)
                if "--test-remote-monitor" in extra:
                    observer = Peer(descriptor["local"], workspace=target.workspace)
                    try:
                        positions = observer.topology["workspace_state"]["subtabs"]["positions"]
                        assert len(positions) == 2, f"Interrupted expansion persisted {positions}"
                    finally:
                        observer.socket.close()
        finally:
            HiddenDisplay.stop()
            target.socket.close()
            first.socket.close()


if __name__ == "__main__":
    main()
