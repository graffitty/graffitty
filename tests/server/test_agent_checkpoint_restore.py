"""Verify that restored Codex and Claude stand-ins survive the next save.

Restores a synthetic checkpoint into a private session server. The resumed
Codex stand-in must show as a Codex node, and the next save must keep the
same conversation and provider home. A pane with an unresolved conversation
comes back as a plain shell. No provider, network or installed app is used.
"""

import contextlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from private_session_e2e import PrivateClient

SESSION = "33333333-3333-4333-8333-333333333333"


@unittest.skipIf(os.name == "nt", "uses /bin/sh panes and POSIX process discovery")
class AgentCheckpointRestore(unittest.TestCase):
    def environment(self, root, binary):
        # Desktop launchers can omit /usr/sbin. Discovery must still find lsof on macOS.
        env = {"HOME": str(root), "PATH": os.pathsep.join([str(root / "tools"), "/bin", "/usr/bin"])}
        env["GRAFFITTY_CHECKPOINT_DIR"] = str(root / "state")
        env["GRAFFITTY_BIN"] = str(binary)
        # Only the explicit save below may write history.
        env["GRAFFITTY_SERVER__CHECKPOINTS__ENABLED"] = "false"
        for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
            env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
        return env

    def restore(self, owners, root, binary, fixture):
        # Only a checkpoint from the private history resumes conversations.
        history = root / "state" / "manual".encode().hex()
        history.mkdir(parents=True, mode=0o700)
        checkpoint = history / "checkpoint-00000000000000000001-agents.json"
        checkpoint.write_text(json.dumps(fixture))

        env = self.environment(root, binary)
        def cli(*args, timeout=30):
            result = subprocess.run([str(binary), *args], env=env, capture_output=True, text=True, timeout=timeout)
            self.assertEqual(result.returncode, 0, result.stderr)
            return result
        owner = owners.enter_context(PrivateServer(env, root, "/bin/sh"))
        restored = cli("checkpoint", "restore", "--checkpoint", str(checkpoint), timeout=65)
        receipt = json.loads(restored.stdout)
        self.assertEqual(receipt["renumbered"], {}, restored.stdout)
        return owner, cli, restored, receipt

    def providers(self, owners, owner, receipt, kind):
        client = PrivateClient(json.loads(owner.descriptor.read_text())["local"], receipt["sessions"][0])
        owners.callback(client.socket.close)
        providers = {}
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            listed = client.action("rpc", 1, method="graph.list", params={})
            providers = {n["node"]: n.get("provider") for n in listed.get("result", {}).get("nodes", [])}
            if providers.get("t1") == kind:
                break
            time.sleep(0.25)
        self.assertEqual(providers.get("t1"), kind, providers)
        return providers

    def test_a_restored_agent_shows_as_its_provider_and_saves_the_same_conversation(self):
        if not Path("/bin/cat").is_file():
            self.skipTest("requires /bin/cat")
        with tempfile.TemporaryDirectory(prefix="gft-agent-restore-") as tmp, contextlib.ExitStack() as owners:
            root = Path(tmp).resolve()
            binary = Path(os.environ.get("GRAFFITTY_TEST_CLI", ROOT / "target/debug/gft")).resolve()
            (root / "tools").mkdir()
            work = root / "work"
            work.mkdir()
            # The provider home holds the exact rollout of the saved conversation.
            account = root / "account"
            rollout = account / "sessions" / f"rollout-restored-{SESSION}.jsonl"
            rollout.parent.mkdir(parents=True)
            rollout.write_text(json.dumps({"type": "session_meta", "payload": {"id": SESSION, "session_id": SESSION}}) + "\n")
            # A Codex image that stays in the foreground holding the rollout,
            # as the real TUI does. The wrapper records how restore resumed it.
            image = root / "provider" / "codex"
            image.parent.mkdir()
            shutil.copyfile("/bin/cat", image)
            image.chmod(0o700)
            log = root / "resumed.txt"
            wrapper = root / "tools" / "codex"
            wrapper.write_text(
                "#!/bin/sh\n"
                '[ "$1" = resume ] || exit 64\n'
                f"printf '%s\\n' \"$@\" \"$CODEX_HOME\" > '{log}'\n"
                f"exec '{image}' 3< \"$CODEX_HOME/sessions/rollout-restored-$2.jsonl\"\n"
            )
            wrapper.chmod(0o700)

            shell = {"program": "/bin/sh", "args": [], "login": False}
            def pane(id, **extra):
                return {"id": id, "pid": -1, "cwd": str(work), "title": f"Pane {id}", "font_size": 15, "shell": shell, **extra}
            fixture = {"version": 1, "windows": [{
                "session_name": "agents", "active": 1, "position": [0, 0], "size": [1000, 700], "mode": 0, "plugin": "",
                "panes": [
                    pane(1, agent={"kind": "codex", "session_id": SESSION, "executable": str(wrapper),
                                   "env": {"CODEX_HOME": str(account)}}),
                    # Discovery saw an agent but never proved its conversation.
                    pane(2, agent={"kind": "codex", "session_id": None, "executable": str(wrapper), "env": {}}),
                ],
                "tabs": [{"id": 1, "title": "Agents", "focused": "t1",
                          "tree": {"windows": [{"pane": "t1", "shown": True, "rect": {"rect2": [20, 80, 420, 500]}},
                                               {"pane": "t2", "shown": True, "rect": {"rect2": [470, 80, 420, 500]}}],
                                   "physics": False, "tiling_gap": 8.0},
                          "graph_visual": {"reroutes": {}, "routes": {}, "serial": 0}}],
                "chromiums": [],
            }]}
            owner, cli, restored, receipt = self.restore(owners, root, binary, fixture)
            self.assertIn("pane 2: agent session unresolved; restoring a shell", restored.stderr)

            # Relaunch: the exact conversation in its own provider home.
            deadline = time.monotonic() + 10
            while not log.exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertTrue(log.exists(), "The restored pane never resumed its agent")
            self.assertEqual(log.read_text().splitlines(), ["resume", SESSION, str(account)])

            # Showing: the live graph finds the resumed process as Codex. The
            # checkpoint itself carries no node identity to display.
            providers = self.providers(owners, owner, receipt, "codex")
            self.assertNotEqual(providers.get("t2"), "codex", "An unresolved conversation restores a shell")

            # Round trip: the next save captures the same conversation again.
            saved = json.loads(cli("checkpoint", "save").stdout)
            self.assertEqual(saved["agents"], 1, saved)
            panes = {p["id"]: p for p in json.loads(Path(saved["path"]).read_text())["windows"][0]["panes"]}
            agent = panes[1]["agent"]
            self.assertEqual((agent["kind"], agent["session_id"]), ("codex", SESSION), agent)
            self.assertEqual(agent["env"], {"CODEX_HOME": str(account)}, agent)
            self.assertTrue(Path(agent["executable"]).is_absolute() and Path(agent["executable"]).name == "codex", agent)
            self.assertNotIn("agent", panes[2], "The shell pane saves no agent")

    def test_a_restored_claude_shows_as_claude_and_saves_the_same_conversation(self):
        if not Path("/bin/cat").is_file():
            self.skipTest("requires /bin/cat")
        with tempfile.TemporaryDirectory(prefix="gft-claude-restore-") as tmp, contextlib.ExitStack() as owners:
            root = Path(tmp).resolve()
            binary = Path(os.environ.get("GRAFFITTY_TEST_CLI", ROOT / "target/debug/gft")).resolve()
            (root / "tools").mkdir()
            work = root / "work"
            work.mkdir()
            # The conversation's own configuration; the default one stays empty.
            account = root / "claude-account"
            account.mkdir()
            # A copy, because macOS withholds a platform binary's environment.
            image = root / "provider" / "claude"
            image.parent.mkdir()
            shutil.copyfile("/bin/cat", image)
            image.chmod(0o700)
            log, pidfile = root / "resumed.txt", root / "claude.pid"
            # One local stand-in for both roles, never a real provider:
            # - `--resume <id>` records how restore resumed it, then becomes the
            #   foreground `claude` image with the same PID.
            # - `agents --json` lists that PID's conversation, only in the
            #   configuration it runs in, as `claude agents` does.
            wrapper = root / "tools" / "claude"
            wrapper.write_text(
                "#!/bin/sh\n"
                'if [ "$*" = "agents --json" ]; then\n'
                f"  pid=$(cat '{pidfile}' 2>/dev/null) || {{ echo '[]'; exit 0; }}\n"
                '  case "$CLAUDE_CONFIG_DIR" in\n'
                f"    '{account}') printf '[{{\"kind\":\"interactive\",\"pid\":%s,\"sessionId\":\"{SESSION}\"}}]\\n' \"$pid\";;\n"
                "    *) echo '[]';;\n"
                "  esac\n"
                "  exit 0\n"
                "fi\n"
                '[ "$1" = --resume ] || exit 64\n'
                f"printf '%s\\n' \"$@\" \"$CLAUDE_CONFIG_DIR\" > '{log}'\n"
                f"echo $$ > '{pidfile}'\n"
                f"exec '{image}'\n"
            )
            wrapper.chmod(0o700)

            shell = {"program": "/bin/sh", "args": [], "login": False}
            fixture = {"version": 1, "windows": [{
                "session_name": "claude", "active": 1, "position": [0, 0], "size": [1000, 700], "mode": 0, "plugin": "",
                "panes": [{"id": 1, "pid": -1, "cwd": str(work), "title": "Claude", "font_size": 15, "shell": shell,
                           "agent": {"kind": "claude", "session_id": SESSION, "executable": str(wrapper),
                                     "env": {"CLAUDE_CONFIG_DIR": str(account)}}}],
                "tabs": [{"id": 1, "title": "Claude", "focused": "t1",
                          "tree": {"windows": [{"pane": "t1", "shown": True, "rect": {"rect2": [20, 80, 420, 500]}}],
                                   "physics": False, "tiling_gap": 8.0},
                          "graph_visual": {"reroutes": {}, "routes": {}, "serial": 0}}],
                "chromiums": [],
            }]}
            owner, cli, restored, receipt = self.restore(owners, root, binary, fixture)

            # Relaunch: the exact conversation in its own configuration.
            deadline = time.monotonic() + 10
            while not (log.exists() and pidfile.exists()) and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertTrue(log.exists() and pidfile.exists(), "The restored pane never resumed Claude")
            self.assertEqual(log.read_text().splitlines(), ["--resume", SESSION, str(account)])

            # Showing: the live graph finds the resumed process as Claude.
            providers = self.providers(owners, owner, receipt, "claude")

            # Round trip: the next save asks the stand-in, in the saved
            # configuration, and keeps the same conversation.
            saved = json.loads(cli("checkpoint", "save").stdout)
            self.assertEqual(saved["agents"], 1, saved)
            agent = json.loads(Path(saved["path"]).read_text())["windows"][0]["panes"][0]["agent"]
            self.assertEqual((agent["kind"], agent["session_id"]), ("claude", SESSION), agent)
            self.assertEqual(agent["env"], {"CLAUDE_CONFIG_DIR": str(account)}, agent)
            self.assertEqual(agent["pid"], int(pidfile.read_text()), agent)
            self.assertTrue(Path(agent["executable"]).is_absolute() and Path(agent["executable"]).name == "claude", agent)


if __name__ == "__main__":
    unittest.main()
