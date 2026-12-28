"""Tests: terminals survive when systemd runs the session server as a service.

systemd ends every process in a service's group when the server leaves. Each
test runs a private server as a user service, then updates, restarts,
stops or crashes it. The same program must still run, show its earlier output
and receive input, and systemd must still run the server.

Set GRAFFITTY_TEST_PEER_CLI to an older release's gft to test upgrading from it.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_terminal_holder as holder_tests
from test_terminal_holder import CLI, alive, parent


def systemctl(*args, check=True):
    return subprocess.run(["systemctl", "--user", *args], capture_output=True, text=True, check=check, timeout=60).stdout.strip()


def user_systemd():
    if not sys.platform.startswith("linux") or not shutil.which("busctl"):
        return False
    return subprocess.run(["systemctl", "--user", "show", "--property=Version"], capture_output=True).returncode == 0


def service_group(pid):
    return Path(f"/proc/{pid}/cgroup").read_text().strip()


@unittest.skipUnless(CLI.exists() and user_systemd(), "Requires Linux, a user systemd and a built gft")
class SystemdServiceTests(holder_tests.TerminalHolderTests):
    # Only the setup is shared; the holder tests run in their own class.
    for _name in [name for name in dir(holder_tests.TerminalHolderTests) if name.startswith("test_")]:
        locals()[_name] = None
    del _name

    restart = "always"

    def start_server(self):
        self.unit = f"{self.root.name}.service"
        self.fragment = Path(os.environ["XDG_RUNTIME_DIR"]) / "systemd/user" / self.unit
        self.fragment.parent.mkdir(parents=True, exist_ok=True)
        environment = "".join(f'Environment="{key}={value}"\n' for key, value in self.env.items()
                              if key.startswith(("XDG_CONFIG", "XDG_STATE", "XDG_DATA", "XDG_CACHE", "GRAFFITTY_"))
                              or key in ("SHELL", "HOLD_DIR", "PATH"))
        # A long restart delay: an update must not wait for it.
        self.fragment.write_text(
            f"[Service]\n{environment}WorkingDirectory={self.root}\nStandardError=append:{self.root}/server.log\n"
            f"ExecStart={self.cli} server --connection {self.descriptor} --auth-file {self.root}/auth.json"
            f" --shell {self.env['SHELL']}\nRestart={self.restart}\nRestartSec=20\n")
        systemctl("daemon-reload")
        systemctl("start", self.unit)
        self.wait(lambda: self.server_pid() == self.main_pid() != 0, "the service's server")

    def main_pid(self):
        return int(systemctl("show", self.unit, "--property=MainPID", "--value") or 0)

    def stop_everything(self):
        if getattr(self, "unit", None):
            systemctl("stop", self.unit, check=False)
            systemctl("reset-failed", self.unit, check=False)
            self.fragment.unlink()
            systemctl("daemon-reload")
        for leftover in self.processes():
            try:
                os.kill(leftover, signal.SIGKILL)
            except ProcessLookupError:
                pass

    def assert_served(self, first):
        """systemd, not a holder or gft, runs the next server."""
        self.wait(lambda: self.server_pid() not in (None, first) and self.server_pid() == self.main_pid(),
                  "systemd to run the next server")
        self.wait(lambda: self.gft("session", "list", check=False), "the next server to answer")
        time.sleep(1)  # Longer than the holder's restart delay.
        self.assertEqual(systemctl("show", self.unit, "--property=ActiveState", "--value"), "active")
        self.assertEqual(self.server_pid(), self.main_pid())

    def test_restart_keeps_terminals_without_waiting_for_the_restart_delay(self):
        pane, holder = self.started()
        self.assertNotIn(self.unit, service_group(holder))
        self.assertNotIn(self.unit, service_group(pane))
        for rounds in (1, 2):
            first = self.server_pid()
            started = time.monotonic()
            self.assertIn("1 terminal(s) kept", self.gft("server", "restart"))
            self.assertLess(time.monotonic() - started, 15)
            self.assert_served(first)
            self.assert_kept(pane, holder, rounds)

    def test_restart_from_inside_a_terminal(self):
        pane, holder = self.started()
        first = self.server_pid()
        self.assertIn("1 terminal(s) kept", self.gft("server", "restart", pane=pane))
        self.assert_served(first)
        self.assert_kept(pane, holder, 1)

    def test_systemctl_restart_and_stop_keep_terminals(self):
        pane, holder = self.started()
        first = self.server_pid()
        systemctl("restart", self.unit)
        self.assert_served(first)
        self.assert_kept(pane, holder, 1)
        server = self.server_pid()
        systemctl("stop", self.unit)
        time.sleep(1.5)
        self.assertFalse(alive(server))
        self.assertIsNone(self.server_pid(), "a stopped service stays stopped")
        self.assertTrue(alive(pane) and alive(holder))
        systemctl("start", self.unit)
        self.assert_served(server)
        self.assert_kept(pane, holder, 2)

    def test_crashed_server_comes_back_through_systemd(self):
        pane, holder = self.started()
        first = self.server_pid()
        os.kill(first, signal.SIGKILL)
        time.sleep(1.5)
        self.assertTrue(alive(pane) and alive(holder))
        self.assertIn(self.server_pid(), (None, first), "the holder leaves the restart to systemd")
        self.assert_served(first)
        self.assert_kept(pane, holder, 1)

    def test_service_without_automatic_restart_is_started_again(self):
        self.restart = "no"
        pane, holder = self.started()
        first = self.server_pid()
        self.assertIn("1 terminal(s) kept", self.gft("server", "restart"))
        self.assert_served(first)
        self.assert_kept(pane, holder, 1)

    @unittest.skipUnless(os.environ.get("GRAFFITTY_TEST_PEER_CLI"), "requires an older release's gft")
    def test_update_from_an_older_release_keeps_terminals(self):
        self.cli = self.root / "installation/tools/gft"
        self.cli.parent.mkdir(parents=True)
        shutil.copy(os.environ["GRAFFITTY_TEST_PEER_CLI"], self.cli)
        pane, holder = self.started()
        self.assertIn(self.unit, service_group(holder), "older releases stay in the service's group")
        first = self.server_pid()
        staged = self.cli.with_suffix(".new")
        shutil.copy(CLI, staged)
        os.replace(staged, self.cli)
        self.assertIn("1 terminal(s) kept", self.gft("internal", "update", "finish", pane=pane))
        self.assert_served(first)
        self.assert_kept(pane, holder, 1)
        self.assertFalse(self.descriptor.with_suffix(".update.json").exists())
        newer = self.new_pane("two")
        self.assertNotIn(self.unit, service_group(parent(newer)))
        self.assertIn("already runs this version", self.gft("internal", "update", "finish"))
        # The next restart keeps both the old release's holder and the new one.
        second = self.server_pid()
        self.assertIn("2 terminal(s) kept", self.gft("server", "restart"))
        self.assert_served(second)
        self.assert_kept(pane, holder, 2)


    @unittest.skipUnless(os.environ.get("GRAFFITTY_TEST_PEER_CLI"), "requires an older release's gft")
    def test_update_stops_before_the_server_when_terminals_cannot_be_moved(self):
        self.cli = Path(os.environ["GRAFFITTY_TEST_PEER_CLI"])
        pane, holder = self.started()
        first = self.server_pid()
        broken = self.root / "broken/busctl"
        broken.parent.mkdir()
        broken.write_text("#!/bin/sh\necho refused >&2\nexit 1\n")
        broken.chmod(0o755)
        self.cli = CLI
        env = dict(self.env, PATH=f"{broken.parent}:{self.env['PATH']}")
        result = subprocess.run([CLI, "server", "restart"], env=env, capture_output=True, text=True, timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("terminals keep running", result.stderr)
        self.assertEqual(self.server_pid(), first)
        self.assert_kept(pane, holder, 1)


if __name__ == "__main__":
    unittest.main()
