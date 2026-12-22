"""Exact-thread CLI routing through a private owner, without a Godot frontend."""
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from private_session_e2e import PrivateClient, local_socket

CLI = Path(os.environ.get("GRAFFITTY_TEST_CLI", ROOT / "target/debug/gft"))


@unittest.skipUnless(os.name == "posix", "POSIX process-owned rollout fixture")
class AgentContextTests(unittest.TestCase):
    def test_detached_owner_routes_exact_threads_and_rejects_stale_context(self):
        with tempfile.TemporaryDirectory(prefix="gft-context-") as directory:
            root = Path(directory).resolve()
            env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("GRAFFITTY_", "CODEX_"))}
            for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
                env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
            executable = root / "codex"
            shutil.copy("/bin/cat", executable)
            sessions = root / "provider" / "sessions"
            sessions.mkdir(parents=True)
            env["CODEX_HOME"] = str(sessions.parent)
            threads = [str(uuid.uuid4()), str(uuid.uuid4())]
            rollouts = []
            for thread in threads:
                path = sessions / f"rollout-test-{thread}.jsonl"
                path.write_text(json.dumps({"type": "session_meta", "payload": {"id": thread, "source": "cli"}}) + "\n")
                rollouts.append(path)

            def cli(*args, extra=None):
                return subprocess.run([CLI, *args], env={**env, **(extra or {})},
                                      capture_output=True, text=True, timeout=35)

            with PrivateServer(env, root, "/bin/sh") as owner:
                created = cli("session", "new", "-d", "-s", "routing", "-c", str(root))
                self.assertEqual(created.returncode, 0, created.stderr)
                local = json.loads(owner.descriptor.read_text())["local"]

                def context_request(token, params, version=1):
                    sock = local_socket(local["url"], timeout=35)
                    try:
                        sock.sendall((json.dumps({"version": version, "id": "test", "token": token,
                                                  "method": "agent.context", "params": params}) + "\n").encode())
                        data = bytearray()
                        while not data.endswith(b"\n"):
                            chunk = sock.recv(65536)
                            if not chunk:
                                raise EOFError("owner closed before replying to agent.context")
                            data.extend(chunk)
                        return json.loads(data)
                    finally:
                        sock.close()

                client = PrivateClient(local, "routing")
                try:
                    first = client.topology["panes"][0]["id"]
                    second = client.action("create", first, kind="pane")["created"]

                    def launch(pane, rollout, terminal=client):
                        # A real foreground PID holds its own rollout open. No
                        # hooks, graph registration, provider daemon or model calls.
                        command = f"exec 3<{shlex.quote(str(rollout))}; exec {shlex.quote(str(executable))}"
                        for method, params in (("pane.send", {"text": command}),
                                               ("terminal.press", {"key": "Enter"})):
                            reply = terminal.action("rpc", pane, method=method, params=params)
                            self.assertNotIn("error", reply, reply)

                    launch(first, rollouts[0])
                    launch(second, rollouts[1])
                    deadline = time.monotonic() + 10
                    while True:
                        result = cli("graph", "adjacent", extra={"CODEX_THREAD_ID": threads[1]})
                        if result.returncode == 0:
                            break
                        self.assertLess(time.monotonic(), deadline, result.stdout)
                        time.sleep(.1)
                    self.assertEqual(json.loads(result.stdout)["result"]["self"], f"t{second}")

                    first_context = context_request(local["token"], {"thread_id": threads[0], "provider_home": env["CODEX_HOME"]})["result"]
                    stale = {"GRAFFITTY_SOCKET": local["url"], "GRAFFITTY_TOKEN": first_context["token"]}
                    result = cli("graph", "adjacent", extra={**stale, "CODEX_THREAD_ID": threads[1]})
                    self.assertEqual(result.returncode, 0, result.stdout)
                    self.assertEqual(json.loads(result.stdout)["result"]["self"], f"t{second}")
                    result = cli("graph", "adjacent", extra={**stale, "CODEX_THREAD_ID": str(uuid.uuid4())})
                    self.assertEqual(json.loads(result.stdout)["error"]["code"], "missing_context")

                    for token, params, version, code in [
                        (first_context["token"], {"thread_id": threads[1]}, 1, "unauthorized"),
                        (local["token"], {"thread_id": "invalid"}, 1, "invalid_thread"),
                        (local["token"], [], 1, "invalid_params"),
                        (local["token"], {"thread_id": threads[1]}, 2, "unsupported_version"),
                    ]:
                        self.assertEqual(context_request(token, params, version)["error"]["code"], code)

                    # A resumed copy has the same UUID in two different account
                    # homes. The daemon still points at the first server.
                    other = root / "other"
                    other.mkdir()
                    second_env = env.copy()
                    for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
                        second_env[f"XDG_{kind}_HOME"] = str(other / kind.lower())
                    second_env["CODEX_HOME"] = str(other / "provider")
                    copied = other / "provider" / "sessions" / rollouts[1].name
                    copied.parent.mkdir(parents=True)
                    shutil.copy(rollouts[1], copied)
                    with PrivateServer(second_env, other, "/bin/sh") as peer:
                        created = cli("session", "new", "-d", "-s", "resumed", "-c", str(other), extra=second_env)
                        self.assertEqual(created.returncode, 0, created.stderr)
                        remote = PrivateClient(json.loads(peer.descriptor.read_text())["local"], "resumed")
                        try:
                            resumed = remote.topology["panes"][0]["id"]
                            launch(resumed, copied, remote)
                            target = {**stale, "CODEX_THREAD_ID": threads[1],
                                      "CODEX_HOME": second_env["CODEX_HOME"],
                                      "GRAFFITTY_SERVER_DESCRIPTOR": str(owner.descriptor)}
                            deadline = time.monotonic() + 10
                            while True:
                                result = cli("graph", "adjacent", extra=target)
                                if result.returncode == 0:
                                    break
                                self.assertLess(time.monotonic(), deadline, result.stdout)
                                time.sleep(.1)
                            self.assertNotEqual(resumed, second)
                            self.assertEqual(json.loads(result.stdout)["result"]["self"], f"t{resumed}")
                            target["CODEX_HOME"] = env["CODEX_HOME"]
                            result = cli("graph", "adjacent", extra=target)
                            self.assertEqual(json.loads(result.stdout)["result"]["self"], f"t{second}")
                            conflict = remote.action("create", resumed, kind="pane")["created"]
                            launch(conflict, rollouts[1], remote)
                            deadline = time.monotonic() + 10
                            while True:
                                result = cli("graph", "adjacent", extra=target)
                                if result.returncode != 0:
                                    break
                                self.assertLess(time.monotonic(), deadline)
                                time.sleep(.1)
                            self.assertIn("across servers", result.stdout)
                        finally:
                            remote.socket.close()

                    duplicate = client.action("create", first, kind="pane")["created"]
                    launch(duplicate, rollouts[1])
                    deadline = time.monotonic() + 10
                    while True:
                        result = cli("graph", "adjacent", extra={"CODEX_THREAD_ID": threads[1]})
                        if result.returncode != 0:
                            break
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.1)
                    self.assertIn("Found 2 live Graffitty panes", result.stdout)
                    client.action("close", duplicate)
                    client.action("close", second)
                    result = cli("graph", "adjacent", extra={**stale, "CODEX_THREAD_ID": threads[1]})
                    self.assertEqual(json.loads(result.stdout)["error"]["code"], "missing_context")
                finally:
                    client.socket.close()


if __name__ == "__main__":
    unittest.main()
