"""Real server-owned Chromium: package self-import under Node/Bun + Playwright Test.
No chromium download, window, external services, or test-only CDP port.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

PACKAGE = Path(__file__).resolve().parents[1]
ROOT = PACKAGE.parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer
from private_session_e2e import PrivateClient


class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"<!doctype html><title>Owned test page</title><h1>Graffitty</h1>")

    def log_message(self, *_args):
        pass


def wait(check, what, timeout=30):
    until = time.monotonic() + timeout
    while not (value := check()):
        if time.monotonic() > until:
            raise RuntimeError("Timed out: " + what)
        time.sleep(.05)
    return value


def rpc(pane, method, **params):
    """One request with the capability of `pane`, as a program inside it makes."""
    with socket.socket(socket.AF_UNIX) as peer:
        peer.settimeout(15)
        peer.connect(pane["GRAFFITTY_SOCKET"].removeprefix("ipc://"))
        peer.sendall(json.dumps(dict(id=1, version=1, token=pane["GRAFFITTY_TOKEN"],
                                     method=method, params=params)).encode() + b"\n")
        reply = json.loads(peer.makefile("rb").readline())
    if "error" in reply:
        raise RuntimeError(f"{method}: {reply['error']}")
    return reply["result"]


def evaluate(pane, chromium, expression):
    ticket = rpc(pane, "chromium.command", chromium=chromium, action="cdp", args={
        "method": "Runtime.evaluate", "params": {"expression": expression, "returnByValue": True}})["ticket"]
    reply = wait(lambda: rpc(pane, "chromium.result", chromium=chromium, ticket=ticket), expression)
    if "error" in reply:
        raise RuntimeError(str(reply["error"]))
    return reply["result"]["result"].get("value")


def pane_shell(directory):
    """A login shell that first saves the capability its pane was given."""
    shell = directory / "shell"
    names = ("GRAFFITTY_SOCKET", "GRAFFITTY_TOKEN", "GRAFFITTY_PANE")
    fields = ",".join(f'"{name}":"%s"' for name in names)
    values = " ".join(f'"${name}"' for name in names)
    shell.write_text(f"""#!/bin/sh
printf '{{{fields}}}' {values} > '{directory}'/"$GRAFFITTY_PANE.tmp"
mv '{directory}'/"$GRAFFITTY_PANE.tmp" '{directory}'/"$GRAFFITTY_PANE.json"
exec /bin/sh
""")
    shell.chmod(0o755)
    return str(shell)


def run(env, *command, timeout=60):
    subprocess.run(command, cwd=PACKAGE, env=env, check=True, timeout=timeout)


def revoke(env, server, pane):
    """Closing the pane must end its attachment and its authority."""
    client = subprocess.Popen(["node", "tests/authorization.mjs", "revoke"], cwd=PACKAGE, env=env)
    try:
        wait((Path(env["GRAFFITTY_PLAYWRIGHT_TEST_DIR"]) / "revoke").exists, "attachment before revocation")
        viewer = PrivateClient(json.loads(server.descriptor.read_text())["local"], "owner")
        viewer.action("close", int(pane["GRAFFITTY_PANE"].removeprefix("t")))
        if client.wait(timeout=30):
            raise RuntimeError("The revoked client did not finish cleanly")
    finally:
        if client.poll() is None:
            client.kill()
            client.wait()


def main():
    subprocess.run(["npm", "run", "build"], cwd=PACKAGE, check=True)
    # The terminal holder's Unix socket lives below this directory; macOS's
    # default per-user temp path is too long for sockaddr_un (SUN_LEN).
    directory = Path(tempfile.mkdtemp(prefix="gpw-e2e-", dir="/tmp"))
    web = ThreadingHTTPServer(("127.0.0.1", 0), Page)
    threading.Thread(target=web.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{web.server_port}/"
    env = {key: value for key, value in os.environ.items() if not key.startswith("GRAFFITTY_")}
    env.update(GRAFFITTY_PLAYWRIGHT_TEST_DIR=str(directory), GRAFFITTY_PLAYWRIGHT_TEST_URL=url)
    for kind in ("STATE", "CONFIG", "CACHE", "DATA"):
        env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
    try:
        with PrivateServer(env, directory, pane_shell(directory)) as server:
            for name in ("owner", "foreign"):
                subprocess.run([server.binary, "session", "new", "-d", "-s", name], env=env, check=True, timeout=20)
            saved = wait(lambda: (found := sorted(directory.glob("t*.json")))[1:] and found, "two panes")
            owner, foreign = (json.loads(path.read_text()) for path in saved[-2:])
            chromium = rpc(owner, "chromium.create", url=url)["chromium"]
            loaded = f"document.readyState === 'complete' && location.href === {json.dumps(url)}"
            wait(lambda: evaluate(owner, chromium, loaded), "the test page")
            evaluate(owner, chromium, "window.ownerProof='graffitty-owned'; window.retainedCount=0")
            env.update(owner, GRAFFITTY_CHROMIUM=chromium, GRAFFITTY_FOREIGN_TEST_TOKEN=foreign["GRAFFITTY_TOKEN"])
            run(env, "node", "tests/authorization.mjs")
            run(env, "node", "tests/background.mjs")
            for runtime in ("node", "bun"):
                if not shutil.which(runtime):
                    raise RuntimeError(f"{runtime} is required for this compatibility test")
                run(env, runtime, "tests/client.mjs")
            run(env, "node", "tests/launch.mjs")
            run(env, "node", "node_modules/@playwright/test/cli.js", "test", "--config", "tests/playwright.config.ts")
            state = evaluate(owner, chromium, "[window.ownerProof, window.retainedCount, window.fixturePassed]")
            if state != ["graffitty-owned", 2, True]:
                raise RuntimeError(f"The clients did not share the original page: {state}")
            revoke(env, server, owner)
        print(f"PASS: real Graffitty attachment E2E. Artifacts: {directory}")
    finally:
        web.shutdown()
        web.server_close()


if __name__ == "__main__":
    main()
