# /// script
# dependencies = ["websocket-client>=1.8,<2"]
# ///
"""Plant through a real isolated localhost sshd; never touches the user's server.
Requires OpenSSH client/server, ssh-keygen, and a unified gft build.
"""

import getpass
import json
import os
import shutil
import signal
import socket
import subprocess
import tempfile
import time
from pathlib import Path

import sys
sys.path[:0] = [str(Path(__file__).resolve().parents[2] / d) for d in ("tests/support",)]
from headless_remote_e2e import BINARY, ROOT
from private_session_e2e import PrivateClient


def desktop_handoff(tmp, home, env):
    """Run the CLI in a live local pane and select an existing session over SSH."""
    import shlex
    from contextlib import ExitStack
    from e2e_server import PrivateServer

    cli = Path(os.environ.get("GRAFFITTY_TEST_CLI", BINARY)).resolve()
    godot = os.environ.get("GRAFFITTY_TEST_GODOT") or shutil.which("godot")
    assert godot, "Godot is required for the desktop handoff"
    runtime = tmp / "headless-godot"
    runtime.write_text(f'#!/bin/sh\nexec {shlex.quote(godot)} --headless "$@"\n')
    runtime.chmod(0o700)
    env = {k: v for k, v in env.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
    env["GRAFFITTY_GODOT"] = str(runtime)
    remote_env = dict(env, HOME=str(home))
    for key, subdir in [("STATE", ".local/state"), ("DATA", ".local/share"),
                        ("CONFIG", ".config"), ("CACHE", ".cache")]:
        remote_env[f"XDG_{key}_HOME"] = str(home / subdir)
    binary = home / ".local/bin/gft"
    binary.parent.mkdir(parents=True)
    binary.symlink_to(cli)
    descriptor = home / ".local/state/graffitty/server.json"

    def sessions(settings):
        return json.loads(subprocess.check_output([cli, "session", "list", "--json"], env=settings))

    def wait(check, message):
        deadline = time.monotonic() + 45
        while not check():
            assert time.monotonic() < deadline, message
            time.sleep(.1)

    with ExitStack() as stack:
        remote_log = tmp / "remote-server.log"
        log = stack.enter_context(remote_log.open("w"))
        remote_shell = tmp / "pane-shell"
        remote_shell.write_text('#!/bin/sh\numask 077\n'
                                f'printf "%s\n%s\n" "$GRAFFITTY_SOCKET" "$GRAFFITTY_TOKEN" > "{tmp}/$GRAFFITTY_PANE.context"\n'
                                'exec /bin/sh\n')
        remote_shell.chmod(0o700)
        remote = subprocess.Popen([cli, "server", "--connection", descriptor, "--shell", remote_shell],
                                  env=remote_env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(lambda: remote.poll() is None and (remote.terminate(), remote.wait(10)))
        wait(descriptor.exists, "Remote owner did not start")
        remote_env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(descriptor)
        for _ in range(3):
            subprocess.run([cli, "session", "new", "-d"], env=remote_env, check=True)
        assert any(row["id"] == "$3" for row in sessions(remote_env))
        finished = tmp / "command-status"
        # Use the test's ssh config even if the login shell replaced PATH.
        command = (f'PATH={shlex.quote(str(tmp / "bin"))}:"$PATH" '
                   f'GRAFFITTY_GODOT={shlex.quote(str(runtime))} '
                   f"{shlex.quote(str(cli))} remote connect --workspace '$3' fixture")
        command += f'; echo $? > {shlex.quote(str(finished))}'
        start = tmp / "start-connect"
        shell = tmp / "test-shell"
        shell.write_text(f'#!/bin/sh\nwhile [ ! -f "{start}" ]; do sleep .1; done\n'
                         f'{{ {command}; }} >"{tmp / "remote-cli.log"}" 2>&1\nexec /bin/sh\n')
        shell.chmod(0o700)
        local = stack.enter_context(PrivateServer(env, tmp, str(shell)))
        # Pane shells discover the server through its standard state directory.
        state = Path(env["XDG_STATE_HOME"]) / "graffitty"
        state.parent.mkdir(parents=True, exist_ok=True)
        state.symlink_to(local.descriptor.parent, target_is_directory=True)
        app = subprocess.Popen([runtime, "--path", ROOT / "frontends/godot/project",
                                "res://scenes/terminal.tscn"], env=env)
        stack.callback(lambda: app.poll() is None and (app.terminate(), app.wait(10)))
        wait(lambda: any(row["attached"] for row in sessions(env)), "Local window did not open")
        original = sessions(env)
        start.touch()
        # Remote viewers claim the pane over the network. The session list's
        # attached flag tracks ownership of the local frontend API.
        wait(lambda: any('(network) shows' in line and '"t3"' in line
                         for line in remote_log.read_text().splitlines()),
             "Remote window did not display pane t3 in session $3")
        wait(finished.exists, "CLI did not return to its shell after handing off the window")
        assert finished.read_text().strip() == "0"
        saved = json.loads((state / "remote-connections.json").read_text())
        assert [row["url"] for row in saved] == ["ssh://fixture"]
        assert saved[0]["initial_session"] == "$3"
        # Count presented workspace windows in the process that accepted the handoff.
        app_record = next(path for path in (state / "dev-app.json", state / "app.json") if path.exists())
        def one_window():
            info = json.loads(app_record.read_text())
            with socket.socket(socket.AF_UNIX) as sock:
                sock.settimeout(5)
                sock.connect(info["socket"])
                sock.sendall(json.dumps({"version": 1, "id": 1, "token": info["token"],
                                         "method": "application.launch_info", "params": {}}).encode() + b"\n")
                reply = json.loads(sock.makefile("rb").readline())
            return reply.get("result", {}).get("window_count") == 1
        wait(one_window, "Remote session did not reuse the original window")
        assert {row["id"] for row in sessions(env)} == {row["id"] for row in original}, "Remote launch changed the local sessions"
        def close_shell(pane):
            endpoint, token = (tmp / f"{pane}.context").read_text().splitlines()
            pane_env = dict(remote_env, GRAFFITTY_SOCKET=endpoint, GRAFFITTY_TOKEN=token, GRAFFITTY_PANE=pane)
            subprocess.run([cli, "terminal", "press", "Ctrl+d"], env=pane_env, check=True)

        def showing(pane):
            return any("(network) shows" in line and f'"{pane}"' in line
                       for line in remote_log.read_text().splitlines())

        forward_pid = int((tmp / "forward-pid").read_text())
        os.kill(forward_pid, 0)
        close_shell("t3")
        wait(lambda: showing("t1") or showing("t2"), "Closing the remote shell did not present a surviving session")
        sibling = "t1" if showing("t1") else "t2"
        last = "t2" if sibling == "t1" else "t1"
        close_shell(sibling)
        wait(lambda: showing(last), "Second shell close did not present the last remote session")
        local_log = local.directory / "server.log"
        offset = len(local_log.read_bytes())
        close_shell(last)
        wait(lambda: '(local) shows Some(' in local_log.read_bytes()[offset:].decode(errors="replace"),
             "Closing the last remote shell did not restore the local workspace")
        wait(one_window, "Returned local workspace did not keep its original window")
        def tunnel_reaped():
            try:
                os.kill(forward_pid, 0)
                return False
            except ProcessLookupError:
                return True
        wait(tunnel_reaped, "Leaving the final remote session leaked the SSH forward")
        print("PASS SSH CLI returned, tunnel survived, Ctrl+D selected remote siblings and restored the local window")


def main():
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    # Keep the terminal holder socket under the macOS sockaddr_un path limit.
    with tempfile.TemporaryDirectory(prefix="gr-ssh-", dir="/tmp") as directory:
        tmp = Path(directory)
        home = tmp / "remote-home"
        home.mkdir()
        for name in ["host", "identity"]:
            subprocess.run(
                ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(tmp / name)],
                check=True,
            )
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
        listener.close()
        forced = tmp / "remote-shell"
        forced.write_text(
            f'#!/bin/sh\nexport HOME="{home}"\nexport SHELL=/bin/sh\n'
            f'export XDG_STATE_HOME="{home}/.local/state"\n'
            f'export XDG_CONFIG_HOME="{home}/.config"\n'
            f'export XDG_DATA_HOME="{home}/.local/share"\n'
            f'export XDG_CACHE_HOME="{home}/.cache"\n'
            'exec /bin/sh -c "$SSH_ORIGINAL_COMMAND"\n'
        )
        forced.chmod(0o700)
        config = tmp / "sshd_config"
        config.write_text(f"""Port {port}
ListenAddress 127.0.0.1
HostKey {tmp}/host
PidFile {tmp}/sshd.pid
AuthorizedKeysFile {tmp}/identity.pub
StrictModes no
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
AllowUsers {getpass.getuser()}
AllowTcpForwarding yes
ForceCommand {forced}
LogLevel ERROR
""")
        known = tmp / "known_hosts"
        known.write_text(f"[127.0.0.1]:{port} " + (tmp / "host.pub").read_text())
        client_config = tmp / "ssh_config"
        client_config.write_text(f"""Host fixture
  HostName 127.0.0.1
  Port {port}
  User {getpass.getuser()}
  IdentityFile {tmp}/identity
  IdentitiesOnly yes
  UserKnownHostsFile {known}
  StrictHostKeyChecking yes
  BatchMode yes
""")
        # Only supplies test SSH config; every command/tunnel is real OpenSSH.
        wrapper = tmp / "bin"
        wrapper.mkdir()
        (wrapper / "ssh").write_text(
            f'#!/bin/sh\nfor arg do if [ "$arg" = "-N" ]; then echo $$ > "{tmp}/forward-pid"; break; fi; done\n'
            f'exec /usr/bin/ssh -F "{client_config}" "$@"\n'
        )
        (wrapper / "ssh").chmod(0o700)
        log = (tmp / "sshd.log").open("w")
        daemon = subprocess.Popen([sshd, "-D", "-e", "-f", config], stderr=log)
        cli = None
        descriptor_path = home / ".local/state/graffitty/server.json"
        try:
            time.sleep(0.25)
            assert daemon.poll() is None, (tmp / "sshd.log").read_text()
            env = dict(os.environ, PATH=str(wrapper) + os.pathsep + os.environ["PATH"])
            for category, suffix in [("STATE", "state"), ("CONFIG", "config"), ("DATA", "data"), ("CACHE", "cache")]:
                env[f"XDG_{category}_HOME"] = str(tmp / f"local-{suffix}")
            if "--server-card" in sys.argv or "--sessions-connect" in sys.argv:
                from e2e_server import PrivateServer
                env = {key: value for key, value in env.items() if not key.startswith(("GRAFFITTY_", "GFT_"))}
                binary = home / ".local/bin/gft"
                binary.parent.mkdir(parents=True)
                binary.symlink_to(BINARY.resolve())
                if "--server-card" in sys.argv:
                    known.write_text("")
                    client_config.write_text(client_config.read_text().replace("StrictHostKeyChecking yes", "StrictHostKeyChecking ask"))
                    subprocess.run(["ssh-keygen", "-qp", "-P", "", "-N", "fixture-passphrase",
                                    "-f", str(tmp / "identity")], check=True, stdout=subprocess.DEVNULL)
                # Exercise a server password challenge through the same askpass IPC
                # as OpenSSH without changing the machine's account password.
                ssh = wrapper / "ssh"
                ssh.write_text(ssh.read_text().replace("exec /usr/bin/ssh", (
                    'if [ "$1" = "-N" ] && [ "${GFT_TEST_REQUIRE_PASSWORD:-yes}" = yes ]; then\n'
                    '  reply=$("$SSH_ASKPASS" "fixture account password:") || exit 1\n'
                    '  [ "$reply" = "fixture-password" ] || exit 1\n'
                    'fi\nexec /usr/bin/ssh'
                )))
                env["GFT_TEST_MIN_SSH_PROMPTS"] = "3"
                env["GFT_TEST_SSH_HOLD_SECONDS"] = "15"
                env["SSH_AUTH_SOCK"] = str(tmp / "unused-agent")
                with PrivateServer(env, tmp, "/bin/sh"):
                    if "--sessions-connect" in sys.argv:
                        for challenge in ("no", "yes"):
                            subprocess.run(["godot", "--headless", "--path", ROOT / "frontends/godot/project",
                                            "--script", "tests/sessions_ssh_connect.gd"],
                                           env=dict(env, GFT_TEST_REQUIRE_PASSWORD=challenge), timeout=65, check=True)
                        return
                    subprocess.run(["godot", "--headless", "--path", ROOT / "frontends/godot/project",
                                    "--script", "tests/ssh_server_card.gd"], env=env, timeout=75, check=True)
                return
            if "--desktop-handoff" in sys.argv:
                desktop_handoff(tmp, home, env)
                return
            env = {key: value for key, value in env.items() if not key.startswith(("GRAFFITTY_", "GFT_"))}
            cli_log = (tmp / "cli.log").open("w")
            out_path = tmp / "cli.out"
            with out_path.open("w") as out:
                cli = subprocess.Popen(
                    [
                        Path(
                            os.environ.get(
                                "GRAFFITTY_TEST_CLI",
                                ROOT / "target/debug/gft",
                            )
                        ),
                        "remote",
                        "connect",
                        "fixture",
                        "--workspace",
                        "ssh-test",
                        "--server-binary",
                        BINARY,
                        "--alias", "fixture", "--no-gui",
                    ],
                    env=env,
                    stdout=out,
                    stderr=cli_log,
                )
            for _ in range(300):
                if out_path.read_text().strip():
                    break
                assert cli.poll() is None, (tmp / "cli.log").read_text()
                time.sleep(0.05)
            connection_path = Path(out_path.read_text().strip())
            assert connection_path.is_file(), (tmp / "cli.log").read_text()
            binary = Path(os.environ.get("GRAFFITTY_TEST_CLI", BINARY)).resolve()
            remote_env = dict(env, GRAFFITTY_SERVER_DESCRIPTOR=str(descriptor_path))
            subprocess.run([binary, "session", "new", "-d", "-s", "ssh-test"], env=remote_env, check=True)
            server = json.loads(descriptor_path.read_text())
            private = PrivateClient(server["local"], "ssh-test")
            pane = private.topology["panes"][0]
            pid = pane["pid"]
            private.socket.close()
            target = f"fixture/t{pane['id']}"
            def command(*args):
                return subprocess.check_output([binary, "terminal", *args], env=env, text=True, timeout=10)
            command("send-text", "-t", target, "--text",
                    'printf "SSH_%s_OK\\n" PLANTED; "$GRAFFITTY_BIN" graph list && printf "GRAPH_%s_OK\\n" CLI', "--enter")
            deadline = time.monotonic() + 10
            while True:
                text = json.loads(command("get-text", "-t", target, "--json"))["result"]["text"]
                if "SSH_PLANTED_OK" in text and "GRAPH_CLI_OK" in text: break
                assert time.monotonic() < deadline, "Remote shell did not finish both commands"
                time.sleep(.05)
            cli.send_signal(signal.SIGINT)
            assert cli.wait(timeout=10) == 0
            assert not connection_path.exists(), "temporary token file must be removed"
            assert (home / ".local/share/graffitty/remote-build/gft").is_file()
            server = json.loads(descriptor_path.read_text())
            os.kill(server["pid"], 0)
            direct = PrivateClient(server["local"], "ssh-test")
            assert direct.topology["panes"][0]["pid"] == pid
            direct.socket.close()
            print(
                "PASS SSH upload, daemon startup, authenticated encrypted forwarding, cleanup, detached shell survival"
            )
        finally:
            if cli and cli.poll() is None:
                cli.terminate()
                cli.wait(timeout=10)
            if descriptor_path.exists():
                server = json.loads(descriptor_path.read_text())
                os.kill(server["pid"], signal.SIGTERM)
                for _ in range(100):
                    if not descriptor_path.exists():
                        break
                    time.sleep(0.05)
            daemon.terminate()
            daemon.wait(timeout=10)


if __name__ == "__main__":
    main()
