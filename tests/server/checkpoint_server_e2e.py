#!/usr/bin/env python3
# /// script
# dependencies = ["websocket-client>=1.8,<2"]
# ///
"""Checkpoint RPCs on the selected server, through its real CLI (UI-21).

Two isolated private servers, A and B, each with its own XDG state inside
--evidence. Never attaches to an ambient or installed server.

1. Selected remote server: a network (loopback WebSocket) client of B saves.
   The file lands in B's history only; A's history is unchanged. B lists it,
   and restores it as a network document: prepared with `--remote` (no agent
   or node relaunch, no launcher folder kept).
2. Local trusted restore: a private-pipe client of A saves, lists and restores;
   saved shells are kept and the prepared launcher folder stays beside the
   checkpoint.
"""
import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/support")]
from e2e_server import PrivateServer
from private_session_e2e import local_socket

TIMEOUT = 150


class Pipe:
    """An authenticated private local client (the server sees a local socket)."""
    def __init__(self, local):
        self.socket = local_socket(local["url"], timeout=TIMEOUT)
        self.buffer = bytearray()
        self.sequence = 0
        self.send(dict(type="auth_local", version=1, token=local["token"], workspace="alpha", features=[]))

    def send(self, value):
        data = json.dumps(value).encode()
        self.socket.sendall(b"\x01" + struct.pack("<I", len(data)) + data)

    def exact(self, size):
        while len(self.buffer) < size:
            chunk = self.socket.recv(65536)
            if not chunk:
                raise EOFError("pipe closed")
            self.buffer.extend(chunk)
        data = bytes(self.buffer[:size])
        del self.buffer[:size]
        return data

    def message(self):
        kind, size = struct.unpack("<BI", self.exact(5))
        body = self.exact(size)
        return json.loads(body) if kind == 1 else None

    def close(self):
        self.socket.close()


class Network:
    """A loopback WebSocket client: the server treats it as a network client."""
    def __init__(self, url, token):
        import websocket
        self.socket = websocket.create_connection(url, timeout=TIMEOUT)
        self.sequence = 0
        self.send(dict(type="auth_local", version=1, token=token, workspace="alpha", features=[]))

    def send(self, value):
        self.socket.send(json.dumps(value))

    def message(self):
        packet = self.socket.recv()
        return json.loads(packet) if isinstance(packet, str) else None

    def close(self):
        self.socket.close()


def request(client, kind, **values):
    client.sequence += 1
    number = client.sequence
    client.send(dict(type=kind, request=number, **values))
    deadline = time.monotonic() + TIMEOUT
    while time.monotonic() < deadline:
        message = client.message()
        if isinstance(message, dict) and message.get("request") == number:
            return message
    raise TimeoutError(kind)


def isolated(directory):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
    if os.environ.get("GRAFFITTY_TEST_SERVER"):
        env["GRAFFITTY_TEST_SERVER"] = os.environ["GRAFFITTY_TEST_SERVER"]
    for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
        env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
    return env


def history_files(directory):
    return sorted(str(path) for path in directory.rglob("checkpoint-*.json"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--shell", default="cmd.exe" if os.name == "nt" else "/bin/sh")
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=False)
    checks = []

    def check(ok, label, detail=""):
        checks.append({"ok": bool(ok), "check": label, "detail": str(detail)[:600]})
        print(("PASS " if ok else "FAIL ") + label + (f": {str(detail)[:600]}" if detail and not ok else ""))
        return ok

    home_a, home_b = evidence / "server-a", evidence / "server-b"
    home_a.mkdir()
    home_b.mkdir()
    env_a, env_b = isolated(home_a), isolated(home_b)
    with PrivateServer(env_a, home_a, args.shell, listen="127.0.0.1:0") as a, \
            PrivateServer(env_b, home_b, args.shell, listen="127.0.0.1:0") as b:
        for owner, env, home in ((a, env_a, home_a), (b, env_b, home_b)):
            subprocess.run([str(owner.binary), "session", "new", "-d", "-s", "alpha", "-c", str(home)],
                           env=env, check=True, timeout=30)
        desc_a = json.loads(a.descriptor.read_text())
        desc_b = json.loads(b.descriptor.read_text())

        # 1. The selected remote server B, over the network.
        before_a = history_files(home_a)
        remote = Network(desc_b["url"], desc_b["local"]["token"])
        saved = request(remote, "checkpoint_save", shown=[])
        receipt = saved.get("receipt") or {}
        # Paths are sent back exactly as the server reported them.
        raw = str(receipt.get("path", ""))
        path = Path(raw)
        check(saved.get("type") == "ack" and path.is_file(), "Network save on B writes a checkpoint file", json.dumps(saved))
        check(home_b in path.resolve().parents, "The file is in B's own history", path)
        check(history_files(home_a) == before_a, "A's history is unchanged by B's save", history_files(home_a))
        listed = request(remote, "checkpoint_info", history_only=True)
        manual = listed.get("manual") or []
        check(listed.get("type") == "ack" and manual and manual[0].get("path") == raw, "B lists the saved file first", json.dumps(listed))
        refused = request(remote, "checkpoint_restore", tag="manual", path=str(home_a / "x.json"))
        check(refused.get("type") == "error" and (refused.get("error") or {}).get("code") == "not_found",
              "B refuses a path its history does not list", json.dumps(refused))
        restored = request(remote, "checkpoint_restore", tag="manual", path=raw)
        document = restored.get("document") or {}
        panes = [p for w in document.get("windows", []) for p in w.get("panes", [])]
        check(restored.get("type") == "ack" and document.get("version") == 1 and panes, "B restores its own checkpoint for the network client", json.dumps(restored))
        check(not any(k in p for p in panes for k in ("node", "agent", "restore_shell")),
              "A network restore relaunches no agent or node", json.dumps(panes))
        check(not list(path.parent.glob("restore-*")), "A network restore keeps no launcher folder", list(path.parent.glob("restore-*")))
        check("receipt" not in document, "The server's receipt path is not handed to the client")
        remote.close()

        # 2. Local trusted restore on A, over its private pipe.
        local = Pipe(desc_a["local"])
        saved = request(local, "checkpoint_save", shown=[])
        receipt = saved.get("receipt") or {}
        # Paths are sent back exactly as the server reported them.
        raw = str(receipt.get("path", ""))
        path = Path(raw)
        check(saved.get("type") == "ack" and path.is_file() and home_a in path.resolve().parents, "Local save on A writes into A's history", json.dumps(saved))
        restored = request(local, "checkpoint_restore", tag="manual", path=raw)
        document = restored.get("document") or {}
        panes = [p for w in document.get("windows", []) for p in w.get("panes", [])]
        check(restored.get("type") == "ack" and panes and all("shell" in p for p in panes),
              "A local restore is trusted: saved shells are kept", json.dumps(restored))
        prepared = sorted(path.parent.glob("restore-*"))
        check(prepared and (prepared[-1] / "layout.json").is_file(), "A local restore keeps its prepared launcher folder", prepared)
        local.close()
    (evidence / "checkpoint-summary.json").write_text(json.dumps(checks, indent=2) + "\n")
    failed = [c for c in checks if not c["ok"]]
    print("CHECKPOINT_SERVER_%s %d/%d" % ("FAIL" if failed else "PASS", len(checks) - len(failed), len(checks)))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
