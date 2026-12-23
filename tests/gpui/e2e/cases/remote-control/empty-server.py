"""Sign in to a server without sessions: it gets one. If its shell cannot start,
the window says so and offers Retry and Cancel."""
import json
import os
import subprocess

from harness import GFT, PrivateServer

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    home = t.home / "far"
    home.mkdir()
    shell = t.home / "shell"
    shell.write_text("#!/bin/sh\nexec /bin/sh \"$@\"\n")
    shell.chmod(0o755)
    env = dict(t.env, HOME=str(t.home / "home"), **{f"XDG_{kind}_HOME": str(home / kind.lower()) for kind in ("CONFIG", "STATE", "DATA", "CACHE")})
    with PrivateServer(env, home / "s", str(shell), listen="127.0.0.1:0") as server:
        remote = json.loads(server.descriptor.read_text())["remote"]
        sessions = lambda: json.loads(subprocess.run([str(GFT), "session", "list", "--json"], env=server.env, capture_output=True, text=True, timeout=20).stdout or "[]")
        t.check(not sessions(), "The server has no session")
        away = shell.with_name("shell-away")
        os.rename(shell, away)

        t.say("Its shell is missing")
        guest = t.guest("laptop", remote["url"], remote["token"])
        with guest as g:
            g.wait(lambda: g.has("empty-session-dialog"), "The window says that it could not create a session", 20)
            g.shot("refused")
            g.click("empty-session-retry")
            g.settle(3)
            g.wait(lambda: g.has("empty-session-dialog"), "Retry asks again and gets the same answer")
            t.check(not sessions(), "No session is left behind")
            os.rename(away, shell)
            t.say("The shell is back")
            g.click("empty-session-retry")
            g.wait(lambda: g.state()["ready"] and not g.has("empty-session-dialog"), "Retry opens a session", 20)
            t.check(len(sessions()) == 1, "The server has exactly one")
            g.run("echo first-$((40+2))", expect="first-42")
