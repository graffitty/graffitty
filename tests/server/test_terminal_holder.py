"""Tests: terminal programs keep running when the session server does not.

Setup for each test:
- A private headless server.
- The pane's shell is a driver script. It records its pid and pane
  capability, prints a marker, and echoes every input line.

Each test restarts the server, crashes it, or replaces it with another build.
Afterwards the same program must:
- still run,
- still show its earlier output,
- still receive input through the capability it started with.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tools",)]
import dev_server

CLI = Path(os.environ.get("GRAFFITTY_TEST_CLI", ROOT / "target/debug/gft"))

DRIVER = r"""#!/bin/sh
env | grep -E '^(GRAFFITTY_|HANDOVER_|CLAUDE_CODE_SESSION_ID=)' > "$HOLD_DIR/$$.env"
echo "before-marker-$$"
echo $$ >> "$HOLD_DIR/pids"
while IFS= read -r line; do
  echo "got:$line"
  echo "$line" >> "$HOLD_DIR/$$.input"
done
"""


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def parent(pid):
    return int(subprocess.run(["ps", "-o", "ppid=", "-p", str(pid)],
                              capture_output=True, text=True, check=True).stdout)


@unittest.skipUnless(os.name == "posix" and CLI.exists(), "Requires macOS/Linux and a built gft")
class TerminalHolderTests(unittest.TestCase):
    def setUp(self):
        # Keep this path short: Unix socket paths under it are limited to 104 bytes on macOS.
        # Set GRAFFITTY_TEST_TMPDIR to another short path if /tmp is too small.
        self.root = Path(tempfile.mkdtemp(prefix="gfth", dir=os.environ.get("GRAFFITTY_TEST_TMPDIR", "/tmp")))
        self.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        self.cli = CLI
        driver = self.root / "driver.sh"
        driver.write_text(DRIVER)
        driver.chmod(0o755)
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(("GRAFFITTY_", "TMUX", "CODEX_"))}
        for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
            self.env[f"XDG_{kind}_HOME"] = str(self.root / kind.lower())
        self.descriptor = self.root / "state/graffitty/server.json"
        self.descriptor.parent.mkdir(parents=True, mode=0o700)
        self.env.update(GRAFFITTY_SERVER_DESCRIPTOR=str(self.descriptor), SHELL=str(driver),
                        HOLD_DIR=str(self.root), GRAFFITTY_HOLDER_GRACE_MS="300")
        self.addCleanup(self.stop_everything)

    def start_server(self):
        self.log = (self.root / "server.log").open("ab")
        self.server = subprocess.Popen(
            [self.cli, "server", "--connection", self.descriptor, "--auth-file", self.root / "auth.json",
             "--shell", self.env["SHELL"]],
            env=self.env, cwd=self.root, stdout=self.log, stderr=self.log)
        self.wait(lambda: self.server_pid() == self.server.pid, "server descriptor")

    def stop_everything(self):
        pid = self.server_pid()
        for candidate in {pid, getattr(self, "server", None) and self.server.pid} - {None}:
            if alive(candidate):
                os.kill(candidate, signal.SIGTERM)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and self.processes():
            time.sleep(.1)
        for leftover in self.processes():
            os.kill(leftover, signal.SIGKILL)
        if getattr(self, "server", None):
            self.server.wait(timeout=10)
        if getattr(self, "log", None):
            self.log.close()

    def processes(self):
        """Running servers, holders and drivers started from this test's folder."""
        found = subprocess.run(["pgrep", "-f", str(self.root)], capture_output=True, text=True).stdout.split()
        found += [str(pid) for pid in self.driver_pids() if alive(pid)]
        return {int(pid) for pid in found} - {os.getpid()}

    def diagnostics(self):
        logs = [self.root / "server.log", *self.descriptor.parent.glob("*.log")]
        return "\n".join(f"== {log.name}\n{log.read_text(errors='replace')[-4000:]}" for log in logs if log.exists())

    def wait(self, ready, what, seconds=30):
        deadline = time.monotonic() + seconds
        while True:
            try:
                value = ready()
            except (OSError, ValueError, subprocess.SubprocessError):
                value = None
            if value:
                return value
            self.assertLess(time.monotonic(), deadline, f"Timed out waiting for {what}\n{self.diagnostics()}")
            time.sleep(.05)

    def server_pid(self):
        try:
            return json.loads(self.descriptor.read_text())["pid"]
        except (OSError, ValueError, KeyError):
            return None

    def gft(self, *args, pane=None, check=True):
        env = dict(self.env)
        if pane is not None:
            for line in (self.root / f"{pane}.env").read_text().splitlines():
                key, _, value = line.partition("=")
                env[key] = value
        result = subprocess.run([self.cli, *args], env=env, cwd=self.root,
                                capture_output=True, text=True, timeout=30)
        if check:
            self.assertEqual(result.returncode, 0, f"gft {' '.join(args)}: {result.stdout}{result.stderr}")
            self.assertNotIn('"error"', result.stdout, f"gft {' '.join(args)}")
        return result.stdout

    def driver_pids(self):
        try:
            return [int(pid) for pid in (self.root / "pids").read_text().split()]
        except OSError:
            return []

    def new_pane(self, name):
        known = set(self.driver_pids())
        self.gft("session", "new", "-d", "-s", name)
        return self.wait(lambda: next(iter(set(self.driver_pids()) - known), None), f"pane shell in {name}")

    def screen(self, pane):
        return self.gft("terminal", "get-text", pane=pane)

    def assert_kept(self, pane, holder, rounds):
        """Checks the pane's program: same process, same holder, output kept, input works."""
        self.assertTrue(alive(pane), "the pane's program survived")
        self.assertEqual(parent(pane), holder, "the same holder still owns the program")
        self.wait(lambda: f"before-marker-{pane}" in self.screen(pane), "the earlier output on the adopted screen")
        word = f"after-{rounds}"
        self.gft("terminal", "send-text", "--text", word, "--enter", pane=pane)
        self.wait(lambda: f"got:{word}" in self.screen(pane), "the program's reply on screen")
        self.assertEqual((self.root / f"{pane}.input").read_text().split()[-1], word,
                         "input reached the same program")
        sessions = self.gft("session", "list", "--json")
        self.assertIn("one", sessions)

    def started(self):
        self.start_server()
        pane = self.new_pane("one")
        holder = parent(pane)
        self.assertNotEqual(holder, self.server_pid(), "a holder, not the server, is the program's parent")
        self.gft("terminal", "send-text", "--text", "before", "--enter", pane=pane)
        self.wait(lambda: "got:before" in self.screen(pane), "the first reply")
        return pane, holder

    def test_dev_restart_preserves_program_and_screen(self):
        pane, holder = self.started()
        first = self.server_pid()
        with (patch.object(dev_server.sys.stdin, "isatty", return_value=True),
              patch("builtins.input", return_value="2")):
            dev_server.restart_if_requested(self.cli, self.descriptor, self.env)
        self.assertNotEqual(first, self.server_pid())
        self.assert_kept(pane, holder, 1)

    def test_dev_reset_ends_old_program_and_starts_new_build_holder(self):
        installed = self.root / "bin/gft"
        installed.parent.mkdir()
        shutil.copy2(CLI, installed)
        self.cli = installed
        pane, holder = self.started()
        staged = installed.with_name("gft.new")
        shutil.copy(CLI, staged)
        os.replace(staged, installed)
        # Give the launcher an invalid capability. It must not use a pane's capability by accident.
        env = dict(self.env, GRAFFITTY_SOCKET="invalid-pane", GRAFFITTY_TOKEN="invalid-token")
        with (patch.object(dev_server.sys.stdin, "isatty", return_value=True),
              patch("builtins.input", side_effect=["3", "RESTART"])):
            dev_server.restart_if_requested(self.cli, self.descriptor, env)
        self.wait(lambda: not alive(pane), "old program ends")
        self.wait(lambda: not alive(holder), "old build holder exits")
        self.wait(lambda: len(self.driver_pids()) >= 2, "fresh terminal starts")
        fresh = self.driver_pids()[-1]
        self.assertNotEqual(fresh, pane)
        self.assertTrue(alive(fresh))
        self.assertNotEqual(parent(fresh), holder)
        sessions = json.loads(self.gft("session", "list", "--json"))
        self.assertEqual(len(sessions), 1)
        self.assertNotEqual(sessions[0].get("name"), "one")

    def test_restart_reconciles_busy_reviewer_with_saved_osc_word(self):
        driver = Path(self.env["SHELL"])
        # The holder runs this once. It stays alive across restart without sending more OSC.
        driver.write_text(DRIVER.replace("while IFS=", r"printf '\033]7501;state=done:app=codex\033\\'" + "\nwhile IFS="))
        self.start_server()
        pid = self.new_pane("review")
        with patch.object(sys, "path", [str(ROOT / "tests/support"), *sys.path]):
            from private_session_e2e import PrivateClient

        def reviewer():
            peer = PrivateClient(json.loads(self.descriptor.read_text())["local"], "review")
            try:
                pane = peer.topology["panes"][0]["id"]
                return next(n for n in peer.topology["graph"]["nodes"] if n["pane"] == f"t{pane}")
            finally:
                peer.socket.close()

        self.wait(lambda: reviewer().get("program_status", {}).get("state") == "done", "the original OSC report")
        # Recreate the observed snapshot: graph busy, terminal already done.
        event = {"event": "UserPromptSubmit", "provider": "codex", "pid": pid, "integrated": True}
        self.gft("rpc", "agent.event", "--params", json.dumps(event), pane=pid)
        self.assertEqual(reviewer()["status"], "busy")
        self.gft("server", "restart")
        adopted = reviewer()
        self.assertEqual(adopted["status"], "idle", {k:adopted.get(k) for k in ("status", "provider", "program_status", "integrated")})
        self.assertEqual(adopted["program_status"]["state"], "done")
        self.assertTrue(alive(pid))

    def test_restart_preserves_read_wiring(self):
        sys.path.insert(0, str(ROOT / "tests/support"))
        from private_session_e2e import PrivateClient

        self.start_server()
        pid = self.new_pane("one")
        transcript = self.root / "source.jsonl"
        transcript.write_text("source marker\n")

        def read(peer):
            reply = peer.action("rpc", second, method="graph.read",
                                params={"node": f"t{first}", "offset": 0})
            self.assertEqual(reply["type"], "ack", reply)
            self.assertEqual(reply["result"]["text"], transcript.read_text())

        peer = PrivateClient(json.loads(self.descriptor.read_text())["local"], "one")
        try:
            first = peer.topology["panes"][0]["id"]
            second = peer.action("create", first, kind="pane")["created"]
            for pane in (first, second):
                event = {"provider": "codex", "event": "SessionStart"}
                if pane == first:
                    event.update(pid=pid, session_id="source", transport="inbox",
                                 transcript_path=str(transcript))
                reply = peer.action("rpc", pane, method="agent.event", params=event)
                self.assertEqual(reply["type"], "ack", reply)
            edge = {"from": f"t{first}", "to": f"t{second}", "read": True}
            reply = peer.action("rpc", first, method="graph.connect", params=edge)
            self.assertEqual(reply["type"], "ack", reply)
            read(peer)
            catalog_revision = peer.catalog["revision"]
        finally:
            peer.socket.close()

        for restart in range(2):
            self.gft("server", "restart")
            peer = PrivateClient(json.loads(self.descriptor.read_text())["local"], "one")
            try:
                self.assertGreater(peer.catalog["revision"], catalog_revision)
                catalog_revision = peer.catalog["revision"]
                wires = peer.topology["graph"]["edges"]
                self.assertEqual([{key: wire[key] for key in edge} for wire in wires], [edge])
                read(peer)
                self.assertNotIn(str(transcript), json.dumps(peer.topology))
                if restart == 0:
                    peer.action("rpc", first, method="agent.event",
                                params={"event": "SessionStart", "provider": "codex",
                                        "pid": pid, "session_id": "source", "transcript_path": None,
                                        "transport": "inbox"})
                    read(peer)
                if restart == 1:
                    peer.action("rpc", first, method="agent.event",
                                params={"event": "SessionStart", "provider": "codex",
                                        "pid": pid, "session_id": "replacement"})
                    denied = peer.action("rpc", second, method="graph.read", params={"node": f"t{first}"})
                    self.assertEqual(denied["type"], "error", denied)
            finally:
                peer.socket.close()

    def test_restart_reconciles_codex_queue_without_resending(self):
        from test_native_cancel_retry import write_json, write_worker_launcher
        from test_session_transfer import Peer
        from uuid import uuid4

        # Both owners launch workers through the private install's current link.
        self.cli = self.root / "version" / "gft"
        self.cli.parent.mkdir()
        shutil.copy2(CLI, self.cli)
        shim = self.root / "launcher" / "gft"
        shim.parent.mkdir()
        write_worker_launcher(shim, self.root, self.cli)
        (self.root / "current").symlink_to(shim.parent, target_is_directory=True)
        session = str(uuid4())
        write_json(self.root / "active", session)

        def operations(name):
            return [row for line in (self.root / "operations").read_text().splitlines()
                    if (row := json.loads(line))["request"]["op"] == name]

        def connect():
            peer = Peer(json.loads(self.descriptor.read_text())["local"], "one")
            self.addCleanup(peer.socket.close)
            return peer

        def rpc(pane, method, **params):
            reply = peer.action("rpc", pane, method=method, params=params)
            self.assertEqual(reply["type"], "ack", reply)
            return reply["result"]

        def delivery(pending):
            graph = peer.sync()["graph"]
            rows = [row for row in graph["journal"]["events"] if row["event_id"] == event]
            if not rows or rows[0]["pending"] != pending:
                return None
            row, = rows
            self.assertEqual(row["status"], "queued in Codex" if pending else "left Codex queue")
            node = next(n for n in graph["nodes"] if n["node"] == receiver)
            self.assertEqual(node["queued"], int(pending))
            self.assertEqual(rpc(target, "graph.inbox")["events"], [])
            return row

        self.start_server()
        self.new_pane("one")
        peer = connect()
        source = peer.topology["panes"][0]["id"]
        target = peer.action("create", source, kind="pane")["created"]
        sender, receiver = f"t{source}", f"t{target}"
        write_json(self.root / "scan", {
            sender: {"provider": "codex", "pid": 201, "started": "source",
                     "session_id": str(uuid4()), "status": "idle"},
            receiver: {"provider": "codex", "pid": 202, "started": "target",
                       "session_id": session, "status": "idle", "provider_home": str(self.root),
                       "discovery_transport": "codex_tui_listener", "listener_port": 12345},
        })
        self.wait(lambda: any(n["node"] == receiver and n.get("session_id") == session
                              for n in peer.sync()["graph"]["nodes"]), "Codex conversation")
        rpc(source, "graph.connect", **{"from": sender, "to": receiver, "send": True})
        event = rpc(source, "graph.send", to=receiver, text="only send once")["event_id"]
        self.wait(lambda: operations("codex_queue_status"), "native queue acceptance")
        queued, = operations("codex_queue")
        self.assertEqual(queued["request"]["event_id"], event)
        submission = queued["result"]["queuedSubmission"]["id"]
        original = self.wait(lambda: delivery(True), "pending native delivery")

        for _ in range(2):
            peer.socket.close()
            previous = self.server_pid()
            self.assertIn("2 terminal(s) kept", self.gft("server", "restart"))
            self.assertNotEqual(self.server_pid(), previous)
            peer = connect()
            polls = len(operations("codex_queue_status"))
            self.wait(lambda: len(operations("codex_queue_status")) > polls, "new owner polling Codex")
            restored = self.wait(lambda: delivery(True), "restored native delivery")
            for key in ("source", "target", "source_port", "target_port", "edge", "run_id"):
                self.assertEqual(restored[key], original[key], key)
            self.assertAlmostEqual(restored["queued_at"], original["queued_at"], places=5)
            self.assertEqual(json.loads((self.root / session).read_text()), [submission])

        # Only the provider removes this submission. The server should observe its absence.
        write_json(self.root / session, [])
        self.wait(lambda: delivery(False), "Codex consuming the queued submission")
        self.assertEqual(operations("codex_queue"), [queued])
        self.assertEqual(operations("codex_cancel"), [])

    @unittest.skipUnless(sys.platform == "darwin", "macOS detached process launch")
    def test_holder_detaches_without_passing_the_launch_marker_to_shells(self):
        pane, holder = self.started()
        self.assertEqual(os.getsid(holder), holder)
        self.assertNotIn("GRAFFITTY_INTERNAL_SETSID=", (self.root / f"{pane}.env").read_text())
        second = self.new_pane("two")
        self.assertEqual(parent(second), holder)
        self.assertNotIn("GRAFFITTY_INTERNAL_SETSID=", (self.root / f"{second}.env").read_text())

    def test_planned_restart_keeps_programs_and_screens(self):
        pane, holder = self.started()
        first = self.server_pid()
        self.assertIn("1 terminal(s) kept", self.gft("server", "restart"))
        self.assertNotEqual(self.server_pid(), first, "a new server owns the session")
        self.assertIsNotNone(self.server.wait(timeout=20), "the previous server exited")
        self.assertIn("got:before", self.screen(pane), "the saved screen keeps output from before the restart")
        self.assert_kept(pane, holder, 1)
        # Restart twice: a server that adopted terminals must be able to hand them over again.
        self.gft("server", "restart")
        self.assert_kept(pane, holder, 2)

    def test_restart_relaunch_notifies_only_when_requested_and_keeps_terminals(self):
        pane, holder = self.started()

        def read_exact(sock, size):
            data = bytearray()
            while len(data) < size:
                chunk = sock.recv(size - len(data))
                if not chunk:
                    raise EOFError("local frontend connection closed")
                data.extend(chunk)
            return bytes(data)

        def read_message(sock):
            while True:
                kind, size = struct.unpack("<BI", read_exact(sock, 5))
                payload = read_exact(sock, size)
                if kind == 1:
                    return json.loads(payload)

        def restart_with_client(extra_args):
            local = json.loads(self.descriptor.read_text())["local"]
            sock = socket.socket(socket.AF_UNIX)
            sock.settimeout(15)
            sock.connect(local["url"].removeprefix("ipc://"))
            auth = json.dumps({
                "type": "auth_local",
                "version": 1,
                "token": local["token"],
                "workspace": "one",
                "features": [],
            }).encode()
            sock.sendall(b"\x01" + struct.pack("<I", len(auth)) + auth)
            while read_message(sock).get("type") != "topology":
                pass

            received = []
            errors = []

            def listen():
                try:
                    while True:
                        message = read_message(sock)
                        if message.get("type") == "update":
                            received.append(message)
                            break
                except (EOFError, OSError):
                    pass
                except Exception as exc:  # pragma: no cover - surfaced by assertion below
                    errors.append(exc)
                finally:
                    sock.close()

            thread = threading.Thread(target=listen, daemon=True)
            thread.start()
            try:
                previous = self.server_pid()
                output = self.gft("server", "restart", *extra_args)
            finally:
                thread.join(timeout=15)
                sock.close()
            self.assertFalse(thread.is_alive(), "frontend listener did not finish")
            self.assertEqual(errors, [])
            self.assertIn("1 terminal(s) kept", output)
            self.assertNotEqual(self.server_pid(), previous, "a new server owns the session")
            return received

        self.assertEqual(restart_with_client([]), [], "plain restart must not tell local windows to relaunch")
        self.assert_kept(pane, holder, 1)

        notices = restart_with_client(["--relaunch"])
        self.assertEqual(notices, [{"type": "update", "relaunch": True}])
        self.assertIn("got:before", self.screen(pane), "the saved screen keeps output from before --relaunch")
        self.assert_kept(pane, holder, 2)

    def test_pane_started_by_claude_has_independent_session(self):
        parent_keys = {
            "CLAUDECODE", "CLAUDE_PID", "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_CHILD_NOTES_DIR", "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_SESSION_ATTENDED", "CLAUDE_CODE_MESSAGING_SOCKET",
            "CLAUDE_CODE_MESSAGING_TOKEN",
        }
        self.env.update(dict.fromkeys(parent_keys, "1"))
        self.env["CLAUDE_CONFIG_DIR"] = str(self.root / "profile")
        driver = Path(self.env["SHELL"])
        driver.write_text(
            '#!/bin/sh\nenv | cut -d= -f1 > "$HOLD_DIR/keys"\n'
            'echo "$CLAUDE_CONFIG_DIR" > "$HOLD_DIR/profile-path"\n'
            + DRIVER.partition("\n")[2]
        )
        self.start_server()
        self.new_pane("independent")
        keys = (self.root / "keys").read_text().splitlines()
        self.assertEqual(parent_keys.intersection(keys), set())
        self.assertEqual((self.root / "profile-path").read_text().strip(), self.env["CLAUDE_CONFIG_DIR"])

    def test_restart_keeps_the_servers_environment_not_the_callers(self):
        # An agent (or a pane's shell) that restarts the server must not become
        # every later terminal's environment: its session, socket and account.
        self.env["HANDOVER_MARK"] = "launcher"
        self.env.pop("CLAUDE_CODE_SESSION_ID", None)  # The test may itself run inside an agent.
        for terminals in (False, True):
            if terminals:
                self.started()
            else:
                self.start_server()
            first = self.server_pid()
            caller = dict(self.env, HANDOVER_MARK="agent", CLAUDE_CODE_SESSION_ID="leaked-session")
            result = subprocess.run([self.cli, "server", "restart"], env=caller, cwd=self.root,
                                    capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.wait(lambda: self.server_pid() not in (None, first), "the restarted server")
            pane = self.new_pane(f"after-{int(terminals)}")
            recorded = dict(line.partition("=")[::2] for line in (self.root / f"{pane}.env").read_text().splitlines())
            self.assertEqual(recorded.get("HANDOVER_MARK"), "launcher", "the new server keeps its predecessor's environment")
            self.assertNotIn("CLAUDE_CODE_SESSION_ID", recorded, "the restarting agent's session does not leak")
            self.assertFalse(self.descriptor.with_name("server.environment.json").exists(), "the handover is consumed")
            self.stop_everything()

    def test_filetree_association_survives_repeated_restart(self):
        runtime = ROOT / "dist/filetree"
        if not (runtime / "manifest.json").exists():
            self.skipTest("Requires the bundled filetree runtime")
        pane, holder = self.started()
        self.gft("rpc", "filetree.toggle", "--params", "{}", pane=pane)
        owner_path = self.descriptor.with_name("server.owner.json")

        def tree_state():
            return json.loads(owner_path.read_text())["filetrees"]["active"]

        trees = self.wait(lambda: tree_state(), "the persisted filetree association")
        self.assertEqual(len(trees), 1)
        tree_id, tree = next(iter(trees.items()))
        state = json.loads(owner_path.read_text())
        owner_id = next(s["id"] for s in state["sessions"] if s["id"] != int(tree_id))
        self.assertEqual(tree["owner"], owner_id)
        manifest = json.loads((runtime / "manifest.json").read_text())
        nvim = runtime / manifest["nvim"]

        def tree_pid():
            result = subprocess.run([nvim, "--clean", "--headless", "--server", tree["address"],
                                     "--remote-expr", "getpid()"], capture_output=True, text=True, timeout=5)
            return int(result.stdout.strip()) if result.returncode == 0 else None

        pid = self.wait(tree_pid, "filetree RPC readiness", seconds=90)
        for iteration in range(2):
            self.assertIn("2 terminal(s) kept", self.gft("server", "restart"))
            self.assert_kept(pane, holder, iteration)
            self.assertEqual(tree_state(), trees, "the association and original RPC address survive")
            self.assertEqual(self.wait(tree_pid, "adopted filetree RPC"), pid, "the same Neovim is connected")
        # Crash recovery reads the state the server saved before it replied to each RPC.
        first = self.server_pid()
        os.kill(first, signal.SIGKILL)
        self.wait(lambda: self.server_pid() not in (None, first) and alive(self.server_pid()),
                  "the holder to restart the filetree owner")
        self.assertTrue(alive(pane))
        self.assertEqual(parent(pane), holder)
        self.gft("terminal", "send-text", "--text", "after-crash", "--enter", pane=pane)
        self.wait(lambda: "got:after-crash" in self.screen(pane), "input after crash recovery")
        self.assertEqual(tree_state(), trees)
        self.assertEqual(self.wait(tree_pid, "filetree RPC after crash"), pid)
        # Toggle must close the filetree the server adopted. It must not open a second one.
        self.gft("rpc", "filetree.toggle", "--params", "{}", pane=pane)
        self.wait(lambda: not alive(pid), "the connected filetree to close")
        self.assertEqual(tree_state(), {})
        self.assertEqual(len(json.loads(owner_path.read_text())["sessions"]), 1)

    def test_crashed_server_is_restarted_by_the_holder(self):
        pane, holder = self.started()
        # No waiting here on purpose: once the caller has its reply, the new
        # session and its input must already be saved.
        state = json.loads(self.descriptor.with_name("server.owner.json").read_text())
        self.assertEqual(len(state["sessions"]), 1)
        first = self.server_pid()
        os.kill(first, signal.SIGKILL)
        self.server.wait(timeout=10)
        self.wait(lambda: (self.server_pid() not in (None, first)
                           and "one" in self.gft("session", "list", check=False)), "the holder to restart the server")
        self.assertIn("got:before", self.screen(pane), "the holder's tail rebuilds the screen")
        self.assert_kept(pane, holder, 1)

    def test_updated_build_adopts_old_terminals_and_drains_the_old_holder(self):
        # A new binary at the same path counts as a new build: the server
        # identifies its build by the executable file.
        installed = self.root / "bin/gft"
        installed.parent.mkdir()
        shutil.copy2(CLI, installed)
        self.cli = installed
        pane, holder = self.started()
        staged = installed.with_name("gft.new")
        shutil.copy(CLI, staged)
        os.replace(staged, installed)
        self.gft("server", "restart")
        self.assert_kept(pane, holder, 1)
        newer = self.new_pane("two")
        self.assertNotEqual(parent(newer), holder, "new terminals go to the new build's holder")
        self.assertTrue(alive(holder), "the old holder keeps its terminal")
        self.gft("session", "kill", "-t", "one")
        self.wait(lambda: not alive(pane), "the old session's program to end")
        self.wait(lambda: not alive(holder), "the drained old holder to exit")
        self.assertTrue(alive(newer))

    @unittest.skipUnless(os.environ.get("GRAFFITTY_TEST_PEER_CLI"), "requires a peer branch binary")
    def test_live_branch_handover_preserves_the_prepared_shell_and_held_terminal(self):
        sys.path.insert(0, str(ROOT / "tests/support"))
        from private_session_e2e import PrivateClient

        self.cli = self.root / "installation/tools/gft"
        self.cli.parent.mkdir(parents=True)
        shutil.copy(os.environ["GRAFFITTY_TEST_PEER_CLI"], self.cli)
        pane, holder = self.started()
        client = PrivateClient(json.loads(self.descriptor.read_text())["local"], "one")
        shell = {"program": "/bin/zsh", "args": ["-f"], "login": True}
        try:
            anchor = client.topology["panes"][0]["id"]
            reply = client.action("create", anchor, kind="pane", spawn={
                "shell": self.env["SHELL"], "checkpoint_shell": shell, "shell_integration": False,
            })
            self.assertIn("created", reply, reply)
            created = reply["created"]
        finally:
            client.socket.close()
        second = self.wait(lambda: next((pid for pid in self.driver_pids() if pid != pane), None), "second terminal")
        second_holder = parent(second)

        def verify_shell():
            saved = json.loads(self.gft("checkpoint", "save"))
            window, = json.loads(Path(saved["path"]).read_text())["windows"]
            panes = {p["id"]: p for p in window["panes"]}
            self.assertEqual(panes[created]["shell"], shell)

        verify_shell()
        previous = self.server_pid()
        staged = self.cli.with_suffix(".new")
        shutil.copy(CLI, staged)
        os.replace(staged, self.cli)
        self.assertIn("2 terminal(s) kept", self.gft("server", "restart"))
        self.assertNotEqual(self.server_pid(), previous)
        self.assert_kept(pane, holder, 1)
        self.assert_kept(second, second_holder, 2)
        verify_shell()

    @unittest.skipUnless(os.environ.get("GRAFFITTY_TEST_015_CLI"), "requires a 0.0.15 binary")
    def test_upgrade_from_015_saves_a_checkpoint_before_restarting(self):
        self.cli = self.root / "installation/tools/gft"
        self.cli.parent.mkdir(parents=True)
        shutil.copy(os.environ["GRAFFITTY_TEST_015_CLI"], self.cli)
        pane, holder = self.started()
        previous = self.server_pid()
        self.assertNotIn("restore_shell", json.loads(self.descriptor.read_text())["local"])
        staged = self.cli.with_suffix(".new")
        shutil.copy(CLI, staged)
        os.replace(staged, self.cli)
        before = {e["path"] for e in json.loads(self.gft("checkpoint", "list", "--tag", "auto"))}
        self.assertIn("1 terminal(s) kept", self.gft("internal", "update", "finish"))
        self.assertNotEqual(previous, self.server_pid())
        self.assert_kept(pane, holder, 1)
        entry = json.loads(self.gft("checkpoint", "list", "--tag", "auto"))[0]
        self.assertNotIn(entry["path"], before)
        self.assertEqual(entry["panes"], 1)
        window, = json.loads(Path(entry["path"]).read_text())["windows"]
        saved, = window["panes"]
        self.assertEqual(saved["shell"]["program"], self.env["SHELL"])
        prepared = json.loads(self.gft("checkpoint", "restore", "--tag", "auto", "--prepare-only"))
        restored, = json.loads(Path(prepared["prepared"]).read_text())["windows"][0]["panes"]
        self.assertEqual(restored["shell"], saved["shell"])

    @unittest.skipUnless(os.environ.get("GRAFFITTY_TEST_003_CLI"), "requires a 0.0.3 release binary")
    def test_003_holder_adopts_typed_address(self):
        self.cli = self.root / "installation/tools/gft"
        self.cli.parent.mkdir(parents=True)
        shutil.copy(os.environ["GRAFFITTY_TEST_003_CLI"], self.cli)
        pane, holder = self.started()
        self.assertIn("GRAFFITTY_PANE=%1", (self.root / f"{pane}.env").read_text())
        self.gft("internal", "update", "prepare")
        staged = self.cli.with_suffix(".new")
        shutil.copy(CLI, staged)
        os.replace(staged, self.cli)
        self.gft("internal", "update", "finish")
        self.assert_kept(pane, holder, 1)
        self.assertIn("t1", self.gft("pane", "pid", "%1", pane=pane))
        self.gft("server", "restart")
        self.assert_kept(pane, holder, 2)
        self.assertIn("t1", self.gft("pane", "pid", "%1", pane=pane))
        newer = self.new_pane("two")
        self.assertIn("GRAFFITTY_PANE=t2", (self.root / f"{newer}.env").read_text())
        self.assertIn('"error"', self.gft("pane", "pid", "%1", pane=newer, check=False))

    def test_versioned_installation_restarts_as_the_version_an_upgrade_made_current(self):
        # The Linux layout: one directory per version, and a `current` link to the one in use.
        installs = self.root / "installs"
        for version in ("0.1.0", "0.2.0"):
            (installs / version / "tools").mkdir(parents=True)
            shutil.copy(CLI, installs / version / "tools/gft")
        (installs / "current").symlink_to("0.1.0")
        self.cli = installs / "0.1.0/tools/gft"
        pane, holder = self.started()
        environment = (self.root / f"{pane}.env").read_text()
        self.assertIn(f"GRAFFITTY_BIN={installs}/current/tools/gft", environment,
                      "a terminal's gft outlives the version that started it")
        # Do what install.sh does: switch the link, then run the new version's finish step.
        (installs / "current.new").symlink_to("0.2.0")
        os.replace(installs / "current.new", installs / "current")
        self.cli = installs / "current/tools/gft"
        self.assertIn("1 terminal(s) kept", self.gft("internal", "update", "finish"))
        self.assert_kept(pane, holder, 1)
        newer = self.new_pane("two")
        command = subprocess.run(["ps", "-o", "command=", "-p", str(parent(newer))],
                                 capture_output=True, text=True, check=True).stdout
        self.assertNotEqual(parent(newer), holder, "new terminals go to the new version's holder")
        self.assertIn(str((installs / "0.2.0").resolve()), str(Path(command.split()[0]).resolve()),
                      "the restarted server runs the version the upgrade made current")

    def test_install_script_upgrades_a_running_graffitty_twice(self):
        """Runs packaging/install.sh from start to end. Releases come from local fixtures."""
        sys.path.insert(0, str(ROOT / "packaging/linux"))
        from test_installer import install_script, write_release
        releases = self.root / "releases"
        installs = self.root / "data/graffitty/installs"

        def install(version):
            if not (releases / version).exists():
                write_release(releases, version, CLI)
            env = dict(self.env, GRAFFITTY_HANDOFF="1", GRAFFITTY_RELEASES=str(releases), GRAFFITTY_VERSION=version, GRAFFITTY_NO_DESKTOP="1",
                       GRAFFITTY_BIN_DIR=str(self.root / "bin"))
            result = subprocess.run(["sh"], input=install_script(), text=True, capture_output=True, env=env,
                                    timeout=120)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(os.readlink(installs / "current"), version[1:])
            return result.stderr

        self.assertIn("No session server is running", install("v0.1.0"))
        self.cli = self.root / "bin/gft"
        pane, holder = self.started()
        self.assertIn("1 terminal(s) kept", install("v0.2.0"))
        self.assert_kept(pane, holder, 1)
        server = Path(subprocess.run(["ps", "-o", "command=", "-p", str(self.server_pid())],
                                     capture_output=True, text=True, check=True).stdout.split()[0])
        self.assertEqual(server.resolve(), (installs / "0.2.0/tools/gft").resolve(),
                         "the server restarted as the installed version")
        # This upgrade deletes the version directory the first terminal's holder runs from.
        self.assertIn("1 terminal(s) kept", install("v0.3.0"))
        self.assertFalse((installs / "0.1.0").exists(), "the installer kept only the two newest versions")
        self.assert_kept(pane, holder, 2)
        newer = self.new_pane("two")
        self.assertNotEqual(parent(newer), holder, "new terminals go to the installed version's holder")
        newer_holder = parent(newer)
        self.assertIn("2 terminal(s) kept", install("v0.3.0"))
        self.assert_kept(pane, holder, 3)
        self.assert_kept(newer, newer_holder, 3)

    def test_adopted_owner_keeps_unrecognized_checkpoint_metadata(self):
        pane, holder = self.started()
        self.gft("internal", "update", "prepare")
        owner = self.descriptor.with_name("server.owner.json")
        state = json.loads(owner.read_text())
        state["future_owner_data"] = {"revision": 2}
        state["sessions"][0]["future_session_data"] = ["keep", 7]
        original_id = state["sessions"][0]["id"]
        owner.write_text(json.dumps(state))
        self.gft("internal", "update", "finish")
        self.new_pane("second")
        self.gft("server", "restart")
        self.assert_kept(pane, holder, 1)
        state = json.loads(owner.read_text())
        self.assertEqual(state["future_owner_data"], {"revision": 2})
        self.assertEqual(len(state["sessions"]), 2)
        for session in state["sessions"]:
            if session["id"] == original_id:
                self.assertEqual(session["future_session_data"], ["keep", 7])
            else:
                self.assertNotIn("future_session_data", session)

    def test_parked_server_leaves_terminals_held_until_the_installation_finishes(self):
        pane, holder = self.started()
        first = self.server_pid()
        self.assertIn("1 terminal(s) kept", self.gft("internal", "update", "prepare"))
        self.assertIsNotNone(self.server.wait(timeout=20), "the server left")
        # Wait longer than the holder's restart delay. It must not start a server during an upgrade.
        time.sleep(1.5)
        self.assertIsNone(self.server_pid(), "nothing restarted the parked server")
        self.assertTrue(alive(pane) and alive(holder), "the holder kept the program")
        self.assertIn("1 terminal(s) kept", self.gft("internal", "update", "finish"))
        self.assertNotEqual(self.server_pid(), first)
        self.assert_kept(pane, holder, 1)
        self.assertFalse(self.descriptor.with_suffix(".update.json").exists(), "the parked record is spent")
        # Finishing a second time must do nothing: nothing is parked and the build is the same.
        resumed = self.server_pid()
        self.assertIn("already runs this version", self.gft("internal", "update", "finish"))
        self.assertEqual(self.server_pid(), resumed)
        self.assert_kept(pane, holder, 2)

    def test_update_steps_without_a_server_do_nothing(self):
        self.assertIn("No session server is running", self.gft("internal", "update", "prepare"))
        self.assertIn("No session server is running", self.gft("internal", "update", "finish"))
        self.assertEqual(self.processes(), set())

    def test_update_steps_ignore_the_descriptor_a_crashed_server_left(self):
        # A server ended with the computer, or killed, keeps its descriptor.
        # The installer must not report a running Graffitty because of it.
        self.start_server()
        stale = self.descriptor.read_text()
        self.server.kill()
        self.server.wait(timeout=10)
        self.descriptor.write_text(stale)
        self.assertIn("No session server is running", self.gft("internal", "update", "prepare"))
        self.assertIn("No session server is running", self.gft("internal", "update", "finish"))

    def test_creation_and_close_commit_before_reply(self):
        self.start_server()
        owner = self.descriptor.with_name("server.owner.json")
        self.gft("session", "new", "-d", "-s", "one")
        state = json.loads(owner.read_text())
        self.assertEqual(len(state["sessions"]), 1)
        # Keep a second session open. The server exits when its last session
        # closes, and deletes this file when it exits.
        self.gft("session", "new", "-d", "-s", "two")
        kept = {session["id"] for session in json.loads(owner.read_text())["sessions"]} - {state["sessions"][0]["id"]}
        self.assertEqual(len(kept), 1)
        self.gft("session", "kill", "-t", "one")
        self.assertEqual({session["id"] for session in json.loads(owner.read_text())["sessions"]}, kept)
        self.gft("session", "kill", "-t", "two")
        self.wait(lambda: not owner.exists(), "the last session's server to clear its state")

    def test_creation_reports_persistence_failure(self):
        self.start_server()
        owner = self.descriptor.with_name("server.owner.json")
        owner.unlink()
        owner.mkdir()  # Atomic rename cannot replace a directory with a file.
        result = subprocess.run([self.cli, "session", "new", "-d", "-s", "one"],
                                env=self.env, cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertNotEqual(result.returncode, 0, "a non-recoverable pane must not be acknowledged")
        self.assertTrue(owner.is_dir())
        owner.rmdir()

    def test_server_shutdown_ends_programs_and_holders(self):
        pane, holder = self.started()
        self.server.send_signal(signal.SIGTERM)
        self.server.wait(timeout=20)
        self.wait(lambda: not alive(pane) and not alive(holder), "the program and holder to exit")

    def test_graph_read_inbox_hooks_and_session_end_lifecycle(self):
        with patch.object(sys, "path", [str(ROOT / "tests/server"), str(ROOT / "tests/support"), *sys.path]):
            from test_session_transfer import Peer

        self.start_server()
        self.new_pane("one")
        peer = Peer(json.loads(self.descriptor.read_text())["local"], "one")
        self.addCleanup(peer.socket.close)

        def rpc(pane, method, **params):
            reply = peer.action("rpc", pane, method=method, params=params)
            self.assertEqual(reply["type"], "ack", reply)
            return reply["result"]

        first = peer.topology["panes"][0]["id"]
        second = peer.action("create", first, kind="pane")["created"]
        self.assertNotEqual(first, second)
        first_key, second_key = f"t{first}", f"t{second}"

        rpc(first, "agent.event", provider="claude", event="SessionStart", integrated=True)
        rpc(second, "agent.event", provider="adapter", event="SessionStart", integrated=True)
        rpc(second, "agent.register", name="Receiver", inputs=[{"id": "in"}], outputs=[{"id": "reply"}])
        rpc(first, "graph.connect", **{"from": first_key, "to": second_key, "turn_completed": True})
        self.assertEqual(len(peer.sync()["graph"]["edges"]), 1)

        # Return connection uses its own port and edge, then disconnects cleanly.
        rpc(second, "graph.connect", **{"from": second_key, "to": first_key, "send": True})
        edges = peer.sync()["graph"]["edges"]
        self.assertEqual(len(edges), 2)
        self.assertEqual(
            {(e["from"], e["from_port"], e["to"], e["to_port"]) for e in edges},
            {
                (first_key, "turn_completed", second_key, "in"),
                (second_key, "reply", first_key, "in"),
            },
        )
        rpc(second, "graph.disconnect", **{"from": second_key, "to": first_key})
        self.assertEqual(len(peer.sync()["graph"]["edges"]), 1)

        rpc(first, "agent.event", provider="claude", event="UserPromptSubmit",
            session_id="smoke-session", integrated=True)
        rpc(second, "agent.event", provider="telegram", event="SessionStart")

        transcript = self.root / "graffitty-session-read.jsonl"
        transcript.write_text('{"message":{"role":"assistant","content":[{"text":"PRIVATE_HISTORY"}]}}\n')
        rpc(first, "agent.event", provider="claude", event="Ready", transcript_path=str(transcript))

        # Default graph.read returns metadata only and never leaks transcript content.
        reference = rpc(second, "graph.read", node=first_key)
        self.assertEqual(reference["sessions"][0]["path"], str(transcript))
        self.assertGreater(reference["size"], 0)
        self.assertNotIn("text", reference)
        self.assertNotIn("PRIVATE_HISTORY", json.dumps(reference))

        # Explicit offset opts into transcript content.
        chunk = rpc(second, "graph.read", node=first_key, offset=0)
        self.assertIn("PRIVATE_HISTORY", chunk["text"])

        # Stop routes one completion event and suppresses an identical duplicate Stop.
        rpc(first, "agent.event", provider="claude", event="Stop", text="APPROVED: test complete")
        events = rpc(second, "graph.inbox")["events"]
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0]["text"], "APPROVED: test complete")
        rpc(first, "agent.event", provider="claude", event="Stop", text="APPROVED: test complete")
        events = rpc(second, "graph.inbox")["events"]
        self.assertEqual(len(events), 1)

        # Disconnect revokes pending inbox notifications, denies graph.read with
        # connection_changed, and refreshes the next hook once.
        rpc(first, "graph.disconnect", **{"from": first_key, "to": second_key})
        self.assertEqual(rpc(second, "graph.inbox")["events"], [])
        denied = peer.action("rpc", second, method="graph.read", params={"node": first_key})
        self.assertEqual(denied["type"], "error", denied)
        self.assertEqual(denied["error"]["code"], "connection_changed")
        self.assertEqual(denied["error"]["adjacent"]["incoming"], [])

        refresh = rpc(second, "agent.event", provider="telegram", event="PreToolUse")
        self.assertTrue(refresh["graph_changed"])
        self.assertEqual(refresh["adjacent"]["incoming"], [])
        unchanged = rpc(second, "agent.event", provider="telegram", event="PostToolUse")
        self.assertFalse(unchanged["graph_changed"])

        # Reconnect refreshes the next hook and restores graph.read without restarting.
        rpc(first, "graph.connect", **{"from": first_key, "to": second_key, "turn_completed": True})
        reconnected = rpc(second, "agent.event", provider="telegram", event="PreToolUse")
        self.assertTrue(reconnected["graph_changed"])
        self.assertEqual(len(reconnected["adjacent"]["incoming"]), 1)
        restored = rpc(second, "graph.read", node=first_key)
        self.assertEqual(restored["sessions"][0]["path"], str(transcript))

        # A fresh Stop queues after reconnect, and disconnecting cancels the pending inbox notification.
        rpc(first, "agent.event", provider="claude", event="Stop", text="APPROVED: second turn")
        pending = rpc(second, "graph.inbox")["events"]
        self.assertEqual(len(pending), 1)
        self.assertEqual(pending[0]["text"], "APPROVED: second turn")
        rpc(first, "graph.disconnect", **{"from": first_key, "to": second_key})
        self.assertEqual(rpc(second, "graph.inbox")["events"], [])

        # SessionEnd propagates to the authoritative graph snapshot as offline.
        rpc(first, "agent.event", provider="claude", event="SessionEnd")
        node = next(n for n in peer.sync()["graph"]["nodes"] if n["node"] == first_key)
        self.assertEqual(node["status"], "offline")


if __name__ == "__main__":
    unittest.main()
