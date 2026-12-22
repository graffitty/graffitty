"""Launch the actual Rust restore path against a private session server and live PTYs."""

import contextlib
import functools
import http.server
import sys
import json
import os
import shlex
import shutil
import signal
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
class RestoreRuntime(unittest.TestCase):
    def runtime(self, root):
        (root / "tools").mkdir()
        binary = Path(os.environ.get("GRAFFITTY_TEST_CLI", ROOT / "target/debug/gft")).resolve()
        return binary, root / "runtime.log"

    def environment(self, root, binary):
        env = {key: value for key, value in os.environ.items() if not key.startswith(("GRAFFITTY_",))}
        env.pop("CODEX_THREAD_ID", None)
        if os.environ.get("GRAFFITTY_CHROMIUM_HOST"):
            env["GRAFFITTY_CHROMIUM_HOST"] = os.environ["GRAFFITTY_CHROMIUM_HOST"]
        env["PATH"] = str(root / "tools") + os.pathsep + env.get("PATH", "")
        env["GRAFFITTY_CHECKPOINT_DIR"] = str(root / "state")
        env["GRAFFITTY_BIN"] = str(binary)
        for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
            env[f"XDG_{kind}_HOME"] = str(root / kind.lower())
        return env

    def test_a_failed_restore_reports_its_reason_at_once(self):
        with tempfile.TemporaryDirectory(prefix="alm-restore-failure-") as tmp, contextlib.ExitStack() as owners:
            root = Path(tmp).resolve()
            binary, log = self.runtime(root)
            fixture = json.loads((ROOT / "tests/fixtures/checkpoint-layout.json").read_text())
            fixture["windows"] = fixture["windows"][:1]
            tree_root = root / "tree"
            tree_root.mkdir()
            fixture["windows"][0]["panes"][1]["filetree"] = {"owner": fixture["windows"][0]["panes"][0]["id"], "root": str(tree_root)}
            checkpoint = root / "checkpoint.json"
            checkpoint.write_text(json.dumps(fixture))
            env = self.environment(root, binary)
            # The filetree cannot start, so the import stops there.
            env["GRAFFITTY_SERVER__FILETREE__COMMAND"] = json.dumps([str(root / "missing-nvim")])
            owners.enter_context(PrivateServer(env, root, "/bin/sh"))
            started = time.monotonic()
            result = subprocess.run([str(binary), "checkpoint", "restore", "--checkpoint", str(checkpoint)],
                                    env=env, capture_output=True, text=True, timeout=65)
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertLess(time.monotonic() - started, 30, "A failed import reports at once rather than timing out")
            self.assertIn("restore failed", result.stderr, log.read_text() if log.exists() else "")
            self.assertTrue(result.stderr.split("restore failed: ", 1)[1].strip())

    @unittest.skipUnless(Path("/bin/zsh").exists(), "uses zsh startup files")
    def test_detached_restore_uses_shell_path_and_preserves_explicit_names(self):
        with tempfile.TemporaryDirectory(prefix="gft-restore-") as tmp:
            root = Path(tmp).resolve()
            binary, _ = self.runtime(root)
            env = self.environment(root, binary)
            env.update(HOME=str(root), ZDOTDIR=str(root), PATH="/usr/bin:/bin")
            (root / ".zshrc").write_text('export PATH="$HOME/tools:$PATH"\nexport CODEX_HOME=wrong\n')
            agent = root / "tools/codex"
            agent.write_text('#!/bin/sh\nprintf "%s\\n" "$@" "$CODEX_HOME" > "$HOME/agent.log"\n')
            agent.chmod(0o700)
            fixture = json.loads((ROOT / "tests/fixtures/checkpoint-layout.json").read_text())
            first, second = fixture["windows"]
            second["session_name"] = "research"
            session = "22222222-2222-4222-8222-222222222222"
            first["panes"][0].update(shell={"program": "/bin/zsh", "args": [], "login": True},
                agent={"kind": "codex", "session_id": session, "executable": "codex", "env": {"CODEX_HOME": str(root / "account")}})
            history = root / "state" / "manual".encode().hex()
            history.mkdir(parents=True, mode=0o700)
            checkpoint = history / "checkpoint-00000000000000000001-runtime.json"
            checkpoint.write_text(json.dumps(fixture))
            def cli(*args):
                result = subprocess.run([binary, *args], env=env, text=True, capture_output=True, timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                return json.loads(result.stdout)
            with PrivateServer(env, root, "/bin/sh"):
                result = cli("checkpoint", "restore", "--checkpoint", str(checkpoint))
                sessions = cli("session", "list", "--json")
                self.assertEqual(len(result["sessions"]), 2)
                self.assertEqual(len(sessions), 2)
                self.assertFalse(any(s["attached"] for s in sessions))
                names = {s["id"]: s["name"] for s in sessions}
                self.assertIsNone(names[result["sessions"][0]])
                self.assertEqual(names[result["sessions"][1]], "research")
                deadline = time.monotonic() + 5
                while not (root / "agent.log").exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertEqual((root / "agent.log").read_text().splitlines(), ["resume", session, str(root / "account")])

    @unittest.skipIf(os.name == "nt", "uses /bin/sh panes")
    def test_saved_automatic_name_is_a_label_and_restore_recomputes_it(self):
        with tempfile.TemporaryDirectory(prefix="gft-auto-name-") as tmp:
            root = Path(tmp).resolve()
            binary, _ = self.runtime(root)
            env = self.environment(root, binary)
            env.update(HOME=str(root), ZDOTDIR=str(root))
            alpha, beta = root / "alpha", root / "beta"
            alpha.mkdir()
            beta.mkdir()
            def cli(*args):
                result = subprocess.run([binary, *args], env=env, text=True, capture_output=True, timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stdout
            def listed(ready):
                # session.list recomputes automatic names from pane cwds at most every 500 ms.
                deadline = time.monotonic() + 10
                while True:
                    sessions = json.loads(cli("session", "list", "--json"))
                    if ready(sessions): return sessions
                    self.assertLess(time.monotonic(), deadline, sessions)
                    time.sleep(0.1)
            with PrivateServer(env, root / "saved", "/bin/sh"):
                cli("session", "new", "-d", "-c", str(alpha))
                cli("session", "new", "-d", "-s", "research", "-c", str(beta))
                sessions = listed(lambda s: any(x["name"] is None and x["automatic_name"] for x in s))
                computed = next(x["automatic_name"] for x in sessions if x["name"] is None)
                self.assertEqual(computed, "alpha")
                path = Path(json.loads(cli("checkpoint", "save"))["path"])
                document = json.loads(path.read_text())
                windows = document["windows"]
                auto = next(w for w in windows if w["session_name"] is None)
                manual = next(w for w in windows if w["session_name"] == "research")
                self.assertEqual(auto["automatic_name"], computed)
                self.assertIsNone(manual.get("automatic_name"))
            # The saved label is display-only: an edited one must not name anything.
            auto["automatic_name"] = "SENTINEL-NOT-A-NAME"
            path.write_text(json.dumps(document))
            with PrivateServer(env, root / "restored", "/bin/sh"):
                result = json.loads(cli("checkpoint", "restore", "--checkpoint", str(path)))
                self.assertEqual(len(result["sessions"]), 2)
                sessions = listed(lambda s: any(x["name"] is None and x["automatic_name"] for x in s))
                self.assertEqual(sorted((x["name"] or "") for x in sessions), ["", "research"])
                restored = next(x for x in sessions if x["name"] is None)
                self.assertEqual(restored["automatic_name"], "alpha")
                self.assertNotIn("SENTINEL-NOT-A-NAME", json.dumps(sessions))

    def test_cli_restores_all_windows_tabs_and_panes_and_reports_ready(self):
        with tempfile.TemporaryDirectory(prefix="alm-restore-runtime-") as tmp, contextlib.ExitStack() as owners:
            root = Path(tmp).resolve()
            binary, log = self.runtime(root)
            # Prove the exact root ID, cwd and provider account reach the process.
            provider = root / "account"
            provider.mkdir()
            agent_log = root / "resumed.txt"
            agent = root / "codex"
            agent.write_text(
                '#!/bin/sh\nprintf \'%s\\n\' "$@" "$PWD" "$CODEX_HOME" > '
                + shlex.quote(str(agent_log))
                + "\nsleep 5\n"
            )
            agent.chmod(0o700)
            fixture = json.loads(
                (ROOT / "tests/fixtures/checkpoint-layout.json").read_text()
            )
            # Freeze pane physics so the assertion compares restored positions,
            # not the result of the first second of intentional simulation.
            for window in fixture["windows"]:
                for tab in window["tabs"]:
                    tab["tree"]["physics"] = False
                    tab["tree"]["tiling_gap"] = 8.0
                    tab["graph_visual"] = {"reroutes": {}, "routes": {}, "serial": 0}
            fixture["windows"][0]["panes"][0]["agent"] = {
                "kind": "codex",
                "session_id": "22222222-2222-4222-8222-222222222222",
                "executable": str(agent),
                "env": {"CODEX_HOME": str(provider)},
            }
            # Recreate a connected filetree from just owner/root metadata. The
            # stand-in records its launch and keeps a real PTY alive without
            # downloading Neovim plugins during this test.
            tree_root = root / "tree root"
            tree_root.mkdir()
            tree_log = root / "filetree.txt"
            nvim = root / "nvim"
            nvim.write_text("#!/bin/sh\ncd -- \"$GRAFFITTY_FILETREE_ROOT\"\nprintf '%s\\n' \"$GRAFFITTY_FILETREE_OWNER\" \"$PWD\" > "
                            + shlex.quote(str(tree_log)) + '\nexec /bin/cat\n')
            nvim.chmod(0o700)
            fixture["windows"][0]["panes"][1]["filetree"] = {"owner": fixture["windows"][0]["panes"][0]["id"], "root": str(tree_root)}
            ports = {"inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "send"}]}
            fixture["windows"][1]["graph"] = {
                "nodes": [{"node": f"t{i}", "manifest": ports} for i in (10, 11)],
                "edges": [{"from": "t10", "to": "t11", "from_port": "out", "to_port": "in",
                           "muted": True, "contains": "keep", "outcome": "success", "stop_at": 4102444800}],
                "run_messages": 42,
            }
            fixture["windows"][1]["tabs"][0]["graph_visual"] = {
                "reroutes": {"r1": {"position": {"vec2": [650, 120]}}},
                "routes": {"t10/out>t11/in": ["r1"]},
            }
            # Chromiums reopen from their pages and profile: one beside its
            # owner, one alone in a tab of the other window, without an owner,
            # from a profile template.
            pages = root / "pages"
            pages.mkdir()
            for name in ("first", "second", "third"):
                (pages / f"{name}.html").write_text(f"<title>{name}</title>{name}")
            handler = type("Quiet", (http.server.SimpleHTTPRequestHandler,), {"log_message": lambda *_: None})
            web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(handler, directory=str(pages)))
            threading.Thread(target=web.serve_forever, daemon=True).start()
            owners.callback(web.server_close)
            owners.callback(web.shutdown)
            base = f"http://127.0.0.1:{web.server_address[1]}"
            template = root / "profile template"
            (template / "Default").mkdir(parents=True)
            chromium = 1 << 32  # Chromium IDs follow every terminal ID.
            fixture["windows"][0]["chromiums"] = [{"id": chromium + 20, "owner": fixture["windows"][0]["panes"][0]["id"], "title": "Docs", "profile": "",
                                                  "urls": [base + "/second.html", base + "/first.html"]}]
            fixture["windows"][0]["tabs"][0]["tree"]["windows"].append(
                {"pane": "c20", "shown": True, "rect": {"rect2": [920, 80, 420, 500]}})
            fixture["windows"][1]["chromiums"] = [{"id": chromium + 21, "owner": None, "title": "", "profile_template": str(template),
                                                  "urls": [base + "/third.html"]}]
            fixture["windows"][1]["tabs"].append({"id": 21, "focused": "c21",
                "tree": {"windows": [{"pane": "c21", "shown": True, "rect": {"rect2": [20, 80, 600, 400]}}],
                         "physics": False, "tiling_gap": 8.0},
                "graph_visual": {"reroutes": {}, "routes": {}, "serial": 0}})
            # A third saved session: restore opens no window for it, yet it
            # keeps both tabs, the one it shows, and the wire inside a tab.
            def third_tab(tab, panes):
                return {"id": tab, "title": f"Third {tab}", "focused": f"t{panes[-1]}",
                        "tree": {"windows": [{"pane": f"t{pane}", "shown": True, "rect": {"rect2": [20 + 450 * i, 80, 400, 400]}}
                                             for i, pane in enumerate(panes)], "physics": False, "tiling_gap": 8.0},
                        "graph_visual": {"reroutes": {}, "routes": {}, "serial": 0}}
            fixture["windows"].append({"active": 32, "position": [180, 140], "size": [900, 640], "mode": 0, "plugin": "",
                "panes": [{"id": i, "pid": -1, "cwd": "/tmp", "title": f"Pane {i}", "font_size": 15} for i in (30, 31, 32)],
                "tabs": [third_tab(30, [30, 31]), third_tab(32, [32])],
                "chromiums": [],
                "graph": {"nodes": [{"node": f"t{i}", "manifest": ports} for i in (30, 31)],
                          "edges": [{"from": "t30", "to": "t31", "from_port": "out", "to_port": "in", "outcome": "success"}],
                          "run_messages": 7}})
            # An opted-in node relaunches with its command, directory,
            # environment and reported state.
            node_log = root / "node.txt"
            node = root / "fake-node"
            node.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\" \"$PWD\" \"$MODE\" > " + shlex.quote(str(node_log))
                            + "\ncat \"$GRAFFITTY_NODE_STATE\" >> " + shlex.quote(str(node_log)) + "\nsleep 5\n")
            node.chmod(0o700)
            node_dir = root / "node dir"
            node_dir.mkdir()
            fixture["windows"][0]["panes"][2]["node"] = {"command": [str(node), "--strict"], "cwd": str(node_dir),
                                                         "env": {"MODE": "judge"}, "state": {"cursor": 3}}
            # Only checkpoints in the private history relaunch node commands.
            history = root / "state" / "manual".encode().hex()
            history.mkdir(parents=True, mode=0o700)
            checkpoint = history / "checkpoint-00000000000000000001-runtime.json"
            checkpoint.write_text(json.dumps(fixture))
            env = self.environment(root, binary)
            env["GRAFFITTY_SERVER__FILETREE__COMMAND"] = json.dumps([str(nvim)])
            owners.enter_context(PrivateServer(env, root, "/bin/sh"))
            result = subprocess.run(
                [str(binary), "checkpoint", "restore", "--checkpoint", str(checkpoint)],
                env=env,
                capture_output=True,
                text=True,
                timeout=65,
            )
            self.assertEqual(
                result.returncode,
                0,
                result.stderr + (log.read_text() if log.exists() else ""),
            )
            self.assertEqual(len(json.loads(result.stdout)["sessions"]), 3)
            # Nothing live had these IDs, so every pane, chromium and filetree kept its own.
            self.assertEqual(json.loads(result.stdout)["renumbered"], {}, result.stdout)
            listed = subprocess.run([str(binary), "session", "list", "--json"], env=env, capture_output=True, text=True, timeout=10)
            self.assertEqual(listed.returncode, 0, listed.stderr)
            self.assertEqual(len(json.loads(listed.stdout)), 3, listed.stdout)
            self.assertFalse(any(s["attached"] for s in json.loads(listed.stdout)))
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and len(node_log.read_text().splitlines() if node_log.exists() else []) < 4:
                time.sleep(0.1)
            self.assertEqual(node_log.read_text().splitlines(), ["--strict", str(node_dir), "judge", '{"cursor":3}'])

            self.assertEqual(tree_log.read_text().splitlines()[1], str(tree_root))
            self.assertTrue(tree_log.read_text().splitlines()[0].startswith("t"))
            self.assertEqual(
                agent_log.read_text().splitlines(),
                [
                    "resume",
                    "22222222-2222-4222-8222-222222222222",
                    # A symlinked directory keeps the path as saved in PWD.
                    "/tmp",
                    str(provider),
                ],
            )
