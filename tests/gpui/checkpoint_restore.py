"""End-to-end GPUI checkpoint restore, handover, camera, PTY receipt, and capability checks.

Covers assertions previously only in Godot `checkpoint_restore_smoke.gd` and
`checkpoint_restore_acceptance.gd`:
- Existing independent GPUI window coexists across a forwarded `--restore-checkpoint=`
  and keeps its live shell PID.
- Forged capability tokens are rejected with `unauthorized` on GPUI `app_socket`
  and `gft checkpoint save`.
- A 3-window restore opens exactly one new GPUI window while keeping the other
  two sessions windowless and listed in `gft session list --json`.
- Full field verification via `app_socket` `session.capture {layout: true}`:
  remapped active tab, per-tab IDs, titles, focused panes, and layout trees
  (`windows`, `shown`, `rect.rect2`, `physics`, `tiling_gap`, remapped
  `graph_visual` routes and preserved `reroutes`), pane IDs, live shell PIDs,
  pinned titles, `font_size`, restored graph (`run_messages` + remapped edges),
  and distinct per-tab first-window cameras (`overview`, `zoom`, `center`).
- Every restored pane's PTY runs a child receipt script confirming `parent == pid`,
  non-ASCII working directory (`private cwd 한글 Ω`), and positive grid size.
- Restored pane capability (`GRAFFITTY_SOCKET` / `GRAFFITTY_TOKEN`) succeeds for
  `gft checkpoint save --tag runtime` (verifying JSON receipt, saved file, and
  session/tab/pane counts) and `gft rpc session.capture`, while a forged token
  is rejected without writing checkpoint files.

Run on Unix with built binaries (or set `GRAFFITTY_TEST_GPUI` and `GRAFFITTY_TEST_SERVER`).
"""
from __future__ import annotations

import argparse
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shlex
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer

CHROMIUM_BASE = 1 << 32


def resolve_binary(env_key: str, name: str) -> Path:
    explicit = os.environ.get(env_key)
    if explicit:
        path = Path(explicit).expanduser().resolve()
        assert path.is_file(), f"{env_key} binary not found: {path}"
        return path
    for profile in ("debug", "release"):
        candidate = ROOT / "target" / profile / name
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(f"Build {name} or set {env_key} before running this harness")


def app_descriptor(server_dir: Path, pid: int) -> Path | None:
    for name in ("dev-app.json", "app.json"):
        path = server_dir / name
        if not path.is_file():
            continue
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if data.get("pid") == pid:
            return path
    return None


def app_rpc(descriptor_path: Path, method: str, params: dict, *, token: str | None = None) -> dict:
    data = json.loads(descriptor_path.read_text(encoding="utf-8"))
    payload = {
        "version": 1,
        "id": 1,
        "token": data["token"] if token is None else token,
        "method": method,
        "params": params,
    }
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(15)
        connection.connect(data["socket"])
        connection.sendall(json.dumps(payload).encode("utf-8") + b"\n")
        line = connection.makefile("rb").readline()
    assert line, f"app_socket closed without replying to {method}"
    return json.loads(line)


class LocalPeer:
    """Minimal stdlib AF_UNIX client for the framed local session protocol."""

    def __init__(self, descriptor: dict, workspace: str, timeout: float = 10.0) -> None:
        self.timeout = timeout
        self.sequence = 0
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.settimeout(timeout)
        self.socket.connect(descriptor["url"].removeprefix("ipc://"))
        try:
            self.send(
                {
                    "type": "auth_local",
                    "version": 1,
                    "token": descriptor["token"],
                    "workspace": workspace,
                    "new_session": False,
                    "workspace_fallback": False,
                    "features": [],
                }
            )
            self.until(lambda m: m.get("type") == "ready")
            self.until(lambda m: m.get("type") == "topology")
        except BaseException:
            self.socket.close()
            raise

    def send(self, value: dict) -> None:
        data = json.dumps(value).encode("utf-8")
        self.socket.sendall(b"\x01" + struct.pack("<I", len(data)) + data)

    def _read_exact(self, size: int) -> bytes:
        buf = bytearray()
        while len(buf) < size:
            chunk = self.socket.recv(size - len(buf))
            if not chunk:
                raise EOFError("private connection closed")
            buf.extend(chunk)
        return bytes(buf)

    def until(self, predicate) -> dict:
        deadline = time.monotonic() + max(10.0, self.timeout)
        while time.monotonic() < deadline:
            kind, size = struct.unpack("<BI", self._read_exact(5))
            assert size <= 8 * 1024 * 1024, size
            payload = self._read_exact(size)
            if kind == 1:
                message = json.loads(payload)
                if predicate(message):
                    return message
        raise AssertionError("private session response timeout")

    def action(self, action: str, session: int, **params) -> dict:
        self.sequence += 1
        req = self.sequence
        self.send({"type": action, "session": session, "request": req, **params})
        return self.until(lambda m: m.get("request") == req)

    def close(self) -> None:
        self.socket.close()

    def __enter__(self) -> LocalPeer:
        return self

    def __exit__(self, *_exc) -> None:
        self.close()


def remap_route(route: str, pane_map: dict[int, int]) -> str:
    ends = route.split(">")
    if len(ends) != 2:
        return route
    mapped = []
    for end in ends:
        if "/" in end:
            pane, port = end.split("/", 1)
            if pane.startswith("t") and pane[1:].isdigit():
                pane = f"t{pane_map[int(pane[1:])]}"
            mapped.append(f"{pane}/{port}")
        else:
            mapped.append(end)
    return ">".join(mapped)


def build_three_window_fixture(cwd: Path) -> dict:
    fixture = json.loads((ROOT / "tests/fixtures/checkpoint-layout.json").read_text(encoding="utf-8"))
    ports = {"inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "send"}]}
    third = {
        "active": 32,
        "position": [180, 140],
        "size": [900, 640],
        "mode": 0,
        "plugin": "flat-2d",
        "panes": [
            {"id": i, "pid": -1, "cwd": str(cwd), "title": f"Pane {i}", "font_size": 15}
            for i in (30, 31, 32)
        ],
        "tabs": [
            {
                "id": 30,
                "title": "Third Pair",
                "focused": "t31",
                "tree": {
                    "windows": [
                        {"pane": "t30", "shown": True, "rect": {"rect2": [20, 80, 400, 400]}},
                        {"pane": "t31", "shown": True, "rect": {"rect2": [470, 80, 400, 400]}},
                    ],
                    "physics": False,
                    "tiling_gap": 8.0,
                },
                "graph_visual": {"reroutes": {}, "routes": {}, "serial": 0},
            },
            {
                "id": 32,
                "title": "Third Solo",
                "focused": "t32",
                "tree": {
                    "windows": [
                        {"pane": "t32", "shown": True, "rect": {"rect2": [20, 80, 400, 400]}},
                    ],
                    "physics": False,
                    "tiling_gap": 8.0,
                },
                "graph_visual": {"reroutes": {}, "routes": {}, "serial": 0},
            },
        ],
        "chromiums": [],
        "graph": {
            "nodes": [{"node": f"t{i}", "manifest": ports} for i in (30, 31)],
            "edges": [
                {
                    "from": "t30",
                    "to": "t31",
                    "from_port": "out",
                    "to_port": "in",
                    "outcome": "success",
                }
            ],
            "run_messages": 7,
        },
    }
    fixture["windows"].append(third)
    for window_index, window in enumerate(fixture["windows"]):
        window["plugin"] = "flat-2d"
        for index, pane in enumerate(window["panes"]):
            pane["cwd"] = str(cwd)
            pane["font_size"] = 16 + index * 2
        for tab_index, tab in enumerate(window["tabs"]):
            tab["tree"]["physics"] = False
            tab["tree"]["tiling_gap"] = 8.0
            tab["graph_visual"] = {"reroutes": {}, "routes": {}, "serial": 0}
            tab["navigation"] = {
                "overview": True,
                "pan_only": False,
                "center": [
                    460.0 - tab_index * 760.0 + window_index * 40.0,
                    340.0 - tab_index * 90.0 + window_index * 20.0,
                ],
                "zoom": round(0.8 + tab_index * 0.45 + window_index * 0.1, 2),
            }
    fixture["windows"][2]["tabs"][0]["graph_visual"] = {
        "reroutes": {"r1": {"position": {"vec2": [260.0, 220.0]}}},
        "routes": {"t30/out>t31/in": ["r1"]},
        "serial": 0,
    }
    return fixture


def chromium_address(chromium_id: int) -> str:
    return f"c{chromium_id - CHROMIUM_BASE}" if chromium_id > CHROMIUM_BASE else f"c{chromium_id}"


def peer_rpc(peer: LocalPeer, pane_id: int, method: str, params: dict) -> dict:
    reply = peer.action("rpc", pane_id, method=method, params=params)
    assert reply.get("type") == "ack", f"{method} failed: {reply}"
    return reply["result"]


def peer_chromium_command(
    peer: LocalPeer,
    pane_id: int,
    target: str,
    action: str,
    args: dict,
    timeout: float = 15.0,
) -> dict:
    ticket = peer_rpc(
        peer,
        pane_id,
        "chromium.command",
        {"chromium": target, "action": action, "args": args},
    )["ticket"]
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = peer_rpc(peer, pane_id, "chromium.result", {"chromium": target, "ticket": ticket})
        if result is not None:
            return result
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for chromium.command {action} on {target}")


def peer_cdp_eval(
    peer: LocalPeer,
    pane_id: int,
    target: str,
    expression: str,
    timeout: float = 15.0,
    *,
    allow_error: bool = False,
):
    result = peer_chromium_command(
        peer,
        pane_id,
        target,
        "cdp",
        {
            "method": "Runtime.evaluate",
            "params": {"expression": expression, "returnByValue": True},
        },
        timeout=timeout,
    )
    if "error" in result:
        if allow_error:
            return None, result["error"]
        raise AssertionError(f"CDP error: {result}")
    value = result.get("result", {}).get("result", {}).get("value")
    if allow_error:
        return value, None
    return value


def resolve_chromium_host() -> Path:
    host_bin = os.environ.get("GRAFFITTY_CHROMIUM_HOST")
    if not host_bin or not Path(host_bin).is_file() or not os.access(host_bin, os.X_OK):
        raise SystemExit("Set GRAFFITTY_CHROMIUM_HOST to the Chromium host executable for --with-chromium")
    return Path(host_bin).resolve()


def start_checkpoint_site() -> tuple[ThreadingHTTPServer, str]:
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            path = urlsplit(self.path).path
            if path == "/first.html":
                title = "first"
            elif path == "/second.html":
                title = "second"
            else:
                self.send_response(404)
                self.end_headers()
                return
            body = f"<!doctype html><html><head><title>{title}</title></head><body>{title}</body></html>".encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, _format: str, *_args) -> None:
            return

    httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    return httpd, f"http://127.0.0.1:{httpd.server_address[1]}"


def run_chromium_restore(gpui: Path, cli: Path, host_bin: Path | None = None) -> None:
    """Verify real Chromium multi-tab + persistent profile restore across a server replacement.

    Covers assertions from `chromium_checkpoint_restore.gd` / `linux_chromium_checkpoint_restore.gd`:
    - Multi-window Chromium save with 2 tabs (`/second.html` selected, `/first.html` background),
      per-window persistent `profile` directories, `localStorage` state, and unsaved JS marker.
    - Full server termination and replacement with a fresh server PID.
    - `graffitty-gpui --restore-checkpoint=` restores every Chromium window, selected tab
      (`document.title == "second"`), clean JS memory (`unsavedCheckpointMarker === undefined`),
      and per-window persistent `localStorage` (`checkpoint-window == str(index)`).
    - Re-saving via `gft checkpoint save --input` preserves the restored `chromiums` list.
    """
    resolved_host = host_bin if host_bin is not None else resolve_chromium_host()

    with tempfile.TemporaryDirectory(prefix="gft-gpui-chromium-restore-", dir="/tmp") as tmp, ExitStack() as stack:
        root = Path(tmp).resolve()
        httpd, site = start_checkpoint_site()
        stack.callback(httpd.shutdown)
        stack.callback(httpd.server_close)

        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("GRAFFITTY_", "GFT_", "XDG_", "CODEX_", "CLAUDE_"))
        }
        env.update(
            HOME=str(root),
            SHELL="/bin/sh",
            LANG="en_US.UTF-8",
            GRAFFITTY_CHROMIUM_HOST=str(resolved_host),
            GRAFFITTY_CHECKPOINT_DIR=str(root / "checkpoints"),
            GRAFFITTY_BIN=str(cli),
        )
        for kind in ("CONFIG", "STATE", "DATA", "CACHE"):
            folder = root / kind.lower()
            folder.mkdir(parents=True, exist_ok=True)
            env[f"XDG_{kind}_HOME"] = str(folder)

        config = root / "config/graffitty/client.toml"
        config.parent.mkdir(parents=True, exist_ok=True)
        config.write_text(
            '[world]\npath = "flat-2d"\n[power]\nenabled = false\n[effects]\nprofile = "off"\n',
            encoding="utf-8",
        )

        profiles_root = root / "profiles"
        profiles_root.mkdir()
        saved_path = root / "saved-chromium.json"

        # Phase 1: create two sessions on the first server, seed persistent profiles & tabs, save checkpoint.
        before_dir = root / "before"
        before_dir.mkdir()
        with PrivateServer(env, before_dir, "/bin/sh") as before_server:
            before_desc = json.loads(before_server.descriptor.read_text(encoding="utf-8"))
            before_log = root / "gpui-before.log"
            with before_log.open("w", encoding="utf-8") as log:
                before_gpui = subprocess.Popen(
                    [str(gpui), f"--session-connection={before_server.descriptor}", f"--cwd={root}"],
                    env=env,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                )
                try:
                    deadline = time.monotonic() + 35.0
                    before_app = None
                    while before_app is None:
                        assert before_gpui.poll() is None, before_log.read_text(encoding="utf-8")
                        before_app = app_descriptor(before_server.descriptor.parent, before_gpui.pid)
                        if before_app is None:
                            assert time.monotonic() < deadline, "Before GPUI did not publish app descriptor"
                            time.sleep(0.1)

                    def wait_initial():
                        cap = app_rpc(before_app, "session.capture", {"layout": True}).get("result")
                        if cap and cap.get("windows") and cap["windows"][0].get("panes"):
                            return cap
                        return None

                    initial = None
                    while initial is None:
                        assert before_gpui.poll() is None, before_log.read_text(encoding="utf-8")
                        initial = wait_initial()
                        if initial is None:
                            assert time.monotonic() < deadline, "Before GPUI did not capture initial session"
                            time.sleep(0.1)

                    # Create a second detached session on the first server to verify multi-window profile isolation.
                    created = subprocess.run(
                        [str(cli), "session", "new", "-d"],
                        env=dict(env, GRAFFITTY_SERVER_DESCRIPTOR=str(before_server.descriptor)),
                        capture_output=True,
                        text=True,
                        timeout=15,
                        check=True,
                    )
                    second_ws = created.stdout.strip()
                    assert second_ws, f"gft session new -d returned empty id: {created.stdout!r}"
                    workspaces = [initial["windows"][0]["workspace"], second_ws]

                    expected_urls: dict[int, list[str]] = {}
                    expected_profiles: dict[int, str] = {}
                    for index, workspace in enumerate(workspaces):
                        profile_dir = profiles_root / str(index)
                        profile_dir.mkdir(parents=True, exist_ok=True)
                        expected_profiles[index] = str(profile_dir)
                        first_url = f"{site}/first.html?window={index}"
                        second_url = f"{site}/second.html?window={index}"
                        expected_urls[index] = [second_url, first_url]
                        with LocalPeer(before_desc["local"], workspace=workspace) as peer:
                            cap_before = app_rpc(before_app, "session.capture", {"layout": True})["result"]
                            win_info = next(w for w in cap_before["windows"] if w["workspace"] == workspace)
                            pane_id = int(win_info["panes"][0]["id"])
                            target = peer_rpc(
                                peer,
                                pane_id,
                                "chromium.create",
                                {"url": first_url, "profile": str(profile_dir)},
                            )["chromium"]
                            tab_result = peer_chromium_command(
                                peer,
                                pane_id,
                                target,
                                "tab-new",
                                {"url": second_url},
                                timeout=30.0,
                            )
                            assert "error" not in tab_result, f"tab-new failed: {tab_result}"
                            eval_deadline = time.monotonic() + 30.0
                            title = None
                            last_error = None
                            while True:
                                remaining = max(1.0, eval_deadline - time.monotonic())
                                title, last_error = peer_cdp_eval(
                                    peer,
                                    pane_id,
                                    target,
                                    "document.title",
                                    timeout=min(15.0, remaining),
                                    allow_error=True,
                                )
                                if last_error is None and title == "second":
                                    break
                                assert time.monotonic() < eval_deadline, (
                                    f"Selected page did not load: title={title!r} error={last_error!r}"
                                )
                                time.sleep(0.1)
                            stored = peer_cdp_eval(
                                peer,
                                pane_id,
                                target,
                                f"localStorage.setItem('checkpoint-window', '{index}'); "
                                "window.unsavedCheckpointMarker = 42; "
                                "localStorage.getItem('checkpoint-window')",
                            )
                            assert stored == str(index), f"Failed to seed localStorage: {stored!r}"

                    # Wait until session.capture reports both windows with expected Chromium URLs and profiles.
                    cap_deadline = time.monotonic() + 30.0
                    saved_doc = None
                    while time.monotonic() < cap_deadline:
                        doc = app_rpc(before_app, "session.capture", {"layout": True}).get("result")
                        if not doc:
                            time.sleep(0.1)
                            continue
                        by_ws = {w["workspace"]: w for w in doc.get("windows", [])}
                        if all(
                            ws in by_ws
                            and len(by_ws[ws].get("chromiums", [])) == 1
                            and by_ws[ws]["chromiums"][0].get("urls") == expected_urls[i]
                            and by_ws[ws]["chromiums"][0].get("profile") == expected_profiles[i]
                            for i, ws in enumerate(workspaces)
                        ):
                            saved_doc = {
                                "version": 1,
                                "windows": [by_ws[ws] for ws in workspaces],
                            }
                            break
                        time.sleep(0.15)
                    assert saved_doc is not None, "Before capture did not match expected Chromium state"
                    saved_path.write_text(json.dumps(saved_doc), encoding="utf-8")
                finally:
                    if before_gpui.poll() is None:
                        before_gpui.terminate()
                        try:
                            before_gpui.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            before_gpui.kill()
                            before_gpui.wait(timeout=10)

        # Phase 2: prepare checkpoint and restore onto a brand-new replacement server.
        prepared_run = subprocess.run(
            [str(cli), "checkpoint", "restore", "--checkpoint", str(saved_path), "--prepare-only"],
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
        prepared_path = Path(json.loads(prepared_run.stdout)["prepared"])
        receipt_path = prepared_path.parent / "ready.json"

        after_dir = root / "after"
        after_dir.mkdir()
        after_server = stack.enter_context(PrivateServer(env, after_dir, "/bin/sh"))
        after_desc = json.loads(after_server.descriptor.read_text(encoding="utf-8"))
        after_log = root / "gpui-after.log"
        after_log_file = stack.enter_context(after_log.open("w", encoding="utf-8"))
        after_gpui = subprocess.Popen(
            [
                str(gpui),
                f"--session-connection={after_server.descriptor}",
                f"--restore-checkpoint={prepared_path}",
            ],
            env=env,
            stdout=after_log_file,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

        def cleanup_after() -> None:
            if after_gpui.poll() is None:
                after_gpui.terminate()
                try:
                    after_gpui.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    after_gpui.kill()
                    after_gpui.wait(timeout=10)

        stack.callback(cleanup_after)

        def until_after(predicate, message: str, timeout: float = 60.0):
            deadline = time.monotonic() + timeout
            while True:
                assert after_gpui.poll() is None, f"Restored GPUI exited early:\n{after_log.read_text(encoding='utf-8')}"
                value = predicate()
                if value:
                    return value
                assert time.monotonic() < deadline, f"{message}\n{after_log.read_text(encoding='utf-8')}"
                time.sleep(0.1)

        until_after(lambda: receipt_path.is_file(), "Chromium restore did not write ready.json")
        receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        assert receipt.get("ok") is True, receipt
        restored_sessions = receipt["sessions"]
        assert len(restored_sessions) == 2, receipt

        after_app = until_after(
            lambda: app_descriptor(after_server.descriptor.parent, after_gpui.pid),
            "Restored GPUI did not publish app descriptor",
        )

        def restored_chromium_capture():
            result = app_rpc(after_app, "session.capture", {"layout": True}).get("result")
            if not result:
                return None
            by_ws = {w["workspace"]: w for w in result.get("windows", [])}
            if any(ws not in by_ws for ws in restored_sessions):
                return None
            for idx, ws in enumerate(restored_sessions):
                chromes = by_ws[ws].get("chromiums", [])
                if len(chromes) != 1 or chromes[0].get("urls") != expected_urls[idx]:
                    return None
            return by_ws

        restored_by_ws = until_after(
            restored_chromium_capture,
            "Restored Chromium tabs/URLs did not appear in session.capture",
        )

        # Verify selected tab title, absence of pre-crash JS marker, and persistent localStorage via CDP.
        for index, session_id in enumerate(restored_sessions):
            win = restored_by_ws[session_id]
            chrome = win["chromiums"][0]
            assert chrome.get("profile") == expected_profiles[index], chrome
            assert chrome.get("owner") is not None, chrome
            owner_pane = int(chrome["owner"])
            target = chromium_address(int(chrome["id"]))
            with LocalPeer(after_desc["local"], workspace=session_id) as peer:
                cdp_deadline = time.monotonic() + 30.0
                observed = None
                last_value = None
                last_error = None
                while time.monotonic() < cdp_deadline:
                    remaining = max(1.0, cdp_deadline - time.monotonic())
                    value, last_error = peer_cdp_eval(
                        peer,
                        owner_pane,
                        target,
                        "({title:document.title, "
                        "fresh:typeof window.unsavedCheckpointMarker==='undefined', "
                        "stored:localStorage.getItem('checkpoint-window')})",
                        timeout=min(15.0, remaining),
                        allow_error=True,
                    )
                    last_value = value
                    if last_error is None and isinstance(value, dict) and value.get("title") == "second":
                        observed = value
                        break
                    time.sleep(0.1)
                assert observed is not None, (
                    f"Window {index} Chromium did not finish loading 'second': "
                    f"value={last_value!r} error={last_error!r}"
                )
                assert observed.get("title") == "second", observed
                assert observed.get("fresh") is True, observed
                assert observed.get("stored") == str(index), observed

        # Re-save restored snapshot via `gft checkpoint save --input` and verify chromiums round-trip.
        restored_snapshot_path = root / "restored-snapshot.json"
        restored_snapshot = {"version": 1, "windows": [restored_by_ws[ws] for ws in restored_sessions]}
        restored_snapshot_path.write_text(json.dumps(restored_snapshot), encoding="utf-8")
        resaved_run = subprocess.run(
            [str(cli), "checkpoint", "save", "--input", str(restored_snapshot_path)],
            env=dict(env, GRAFFITTY_SERVER_DESCRIPTOR=str(after_server.descriptor)),
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
        resaved_path = Path(json.loads(resaved_run.stdout)["path"])
        resaved_doc = json.loads(resaved_path.read_text(encoding="utf-8"))
        assert len(resaved_doc["windows"]) == 2, resaved_doc
        for index in range(2):
            assert resaved_doc["windows"][index]["chromiums"] == restored_snapshot["windows"][index]["chromiums"]

        print("GPUI Chromium checkpoint restore harness passed")


def main() -> None:
    if sys.platform == "win32":
        raise SystemExit("tests/gpui/checkpoint_restore.py currently targets Unix sockets")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--with-chromium",
        action="store_true",
        help="Also run real Chromium multi-tab/profile/CDP restore across server replacement",
    )
    args = parser.parse_args()
    gpui = resolve_binary("GRAFFITTY_TEST_GPUI", "graffitty-gpui")
    cli = resolve_binary("GRAFFITTY_TEST_SERVER", "gft")
    chromium_host = resolve_chromium_host() if args.with_chromium else None

    with tempfile.TemporaryDirectory(prefix="gft-gpui-restore-", dir="/tmp") as tmp, ExitStack() as stack:
        root = Path(tmp).resolve()
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("GRAFFITTY_", "GFT_", "XDG_", "CODEX_", "CLAUDE_"))
        }
        env.update(HOME=str(root), SHELL="/bin/sh", LANG="en_US.UTF-8")
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            folder = root / kind.lower()
            folder.mkdir(parents=True, exist_ok=True)
            env[f"XDG_{kind}_HOME"] = str(folder)
        env["GRAFFITTY_CHECKPOINT_DIR"] = str(root / "checkpoints")
        env["GRAFFITTY_BIN"] = str(cli)

        config = root / "config/graffitty/client.toml"
        config.parent.mkdir(parents=True, exist_ok=True)
        config.write_text(
            '[world]\npath = "flat-2d"\n[power]\nenabled = false\n[effects]\nprofile = "off"\n',
            encoding="utf-8",
        )

        cwd = root / "private cwd 한글 Ω"
        cwd.mkdir()
        receipt_script = root / "receipt.py"
        receipt_script.write_text(
            "import json, os, sys\n"
            "from pathlib import Path\n"
            "size = os.get_terminal_size()\n"
            "tmp = Path(sys.argv[1] + '.tmp')\n"
            "tmp.write_text(json.dumps({\n"
            "    'parent': os.getppid(),\n"
            "    'cwd': os.getcwd(),\n"
            "    'columns': size.columns,\n"
            "    'rows': size.lines,\n"
            "    'socket': os.environ.get('GRAFFITTY_SOCKET', ''),\n"
            "    'token': os.environ.get('GRAFFITTY_TOKEN', ''),\n"
            "}), encoding='utf-8')\n"
            "os.replace(tmp, sys.argv[1])\n",
            encoding="utf-8",
        )

        server = stack.enter_context(PrivateServer(env, root, "/bin/sh"))
        log_path = root / "gpui.log"
        log = stack.enter_context(log_path.open("w", encoding="utf-8"))
        primary_cmd = [
            str(gpui),
            f"--session-connection={server.descriptor}",
            f"--cwd={cwd}",
        ]
        primary = subprocess.Popen(
            primary_cmd,
            env=env,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

        def cleanup_primary() -> None:
            if primary.poll() is None:
                primary.terminate()
                try:
                    primary.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    primary.kill()
                    primary.wait(timeout=10)

        stack.callback(cleanup_primary)

        def until(predicate, message: str, timeout: float = 35.0):
            deadline = time.monotonic() + timeout
            while True:
                assert primary.poll() is None, f"GPUI exited early:\n{log_path.read_text(encoding='utf-8')}"
                value = predicate()
                if value:
                    return value
                assert time.monotonic() < deadline, f"{message}\n{log_path.read_text(encoding='utf-8')}"
                time.sleep(0.1)

        descriptor_path = until(
            lambda: app_descriptor(server.descriptor.parent, primary.pid),
            "Primary GPUI did not publish app descriptor",
        )
        assert descriptor_path.stat().st_mode & 0o777 == 0o600, "app descriptor permissions must be 0600"

        # Forged capability token on app_socket must be rejected with unauthorized.
        for method, params in (
            ("application.launch_info", {}),
            ("session.capture", {"layout": True}),
        ):
            denied = app_rpc(descriptor_path, method, params, token="invalid-acceptance-capability")
            assert denied.get("error", {}).get("code") == "unauthorized", denied

        until(
            lambda: app_rpc(descriptor_path, "application.launch_info", {})
            .get("result", {})
            .get("window_count")
            == 1,
            "Primary independent window did not open",
        )
        def initial_window():
            reply = app_rpc(descriptor_path, "session.capture", {"layout": True}).get("result")
            if (
                reply
                and len(reply.get("windows", [])) == 1
                and reply["windows"][0]["panes"]
                and int(reply["windows"][0]["panes"][0]["pid"]) > 0
            ):
                return reply
            return None

        initial_capture = until(
            initial_window,
            "Initial independent window did not capture a live shell PID",
        )
        independent_session = initial_capture["windows"][0]["workspace"]
        independent_pid = int(initial_capture["windows"][0]["panes"][0]["pid"])
        os.kill(independent_pid, 0)

        # Prepare and forward a 3-window checkpoint restore to the running GPUI app.
        fixture = build_three_window_fixture(cwd)
        checkpoint_path = root / "three-window.json"
        checkpoint_path.write_text(json.dumps(fixture), encoding="utf-8")
        prepared_run = subprocess.run(
            [str(cli), "checkpoint", "restore", "--checkpoint", str(checkpoint_path), "--prepare-only"],
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
        prepared_path = Path(json.loads(prepared_run.stdout)["prepared"])
        receipt_path = prepared_path.parent / "ready.json"

        forwarded = subprocess.run(
            [
                str(gpui),
                f"--session-connection={server.descriptor}",
                f"--restore-checkpoint={prepared_path}",
            ],
            env=env,
            capture_output=True,
            text=True,
            timeout=60,
        )
        assert forwarded.returncode == 0, forwarded.stdout + forwarded.stderr
        assert "already running" in forwarded.stdout, forwarded.stdout

        until(lambda: receipt_path.is_file(), "Forwarded restore did not write ready.json", timeout=60)
        receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        assert receipt.get("ok") is True, receipt
        restored_sessions = receipt["sessions"]
        assert len(restored_sessions) == 3, receipt
        pane_map = {int(k): int(v) for k, v in receipt["panes"].items()}
        tab_map = {int(k): int(v) for k, v in receipt["tabs"].items()}
        expected_shown_active = tab_map[int(fixture["windows"][0]["active"])]
        expected_active_nav = next(
            tab["navigation"]
            for tab in fixture["windows"][0]["tabs"]
            if int(tab["id"]) == int(fixture["windows"][0]["active"])
        )

        # Exactly one new GPUI window opens; all 4 sessions (including 2 windowless) exist.
        until(
            lambda: app_rpc(descriptor_path, "application.launch_info", {})
            .get("result", {})
            .get("window_count")
            == 2,
            "Restore did not open exactly one new GPUI window",
        )
        listed_run = subprocess.run(
            [str(cli), "session", "list", "--json"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
            check=True,
        )
        listed_ids = {row["id"] for row in json.loads(listed_run.stdout)}
        assert independent_session in listed_ids, listed_ids
        for session_id in restored_sessions:
            assert session_id in listed_ids, f"Restored session {session_id} missing from session.list: {listed_ids}"

        # Wait until the shown restored window renders and applies its saved navigation.
        def restored_capture():
            result = app_rpc(descriptor_path, "session.capture", {"layout": True}).get("result")
            if not result:
                return None
            by_ws = {w["workspace"]: w for w in result.get("windows", [])}
            if independent_session not in by_ws or any(s not in by_ws for s in restored_sessions):
                return None
            shown = by_ws[restored_sessions[0]]
            shown_tabs = shown.get("tabs", [])
            if not shown_tabs or not all(isinstance(tab.get("navigation"), dict) for tab in shown_tabs):
                return None
            active_tab = next((tab for tab in shown_tabs if int(tab["id"]) == expected_shown_active), None)
            if active_tab is None:
                return None
            active_nav = active_tab["navigation"]
            if active_nav.get("overview") is not expected_active_nav["overview"]:
                return None
            if abs(float(active_nav.get("zoom", 0.0)) - float(expected_active_nav["zoom"])) > 0.0001:
                return None
            return by_ws

        by_ws = until(restored_capture, "Restored windows/navigation did not appear in session.capture", timeout=30)

        # Independent window keeps its live shell PID unchanged.
        independent_after = by_ws[independent_session]
        assert int(independent_after["panes"][0]["pid"]) == independent_pid
        os.kill(independent_pid, 0)

        verified_routes = 0
        verified_reroutes = 0
        for index, (session_id, saved_win) in enumerate(zip(restored_sessions, fixture["windows"])):
            actual = by_ws[session_id]
            assert int(actual["active"]) == tab_map[int(saved_win["active"])], (index, actual, saved_win)
            assert len(actual["tabs"]) == len(saved_win["tabs"]), (index, actual["tabs"])
            actual_tabs_by_id = {int(t["id"]): t for t in actual["tabs"]}
            assert [int(t["id"]) for t in actual["tabs"]] == [
                tab_map[int(t["id"])] for t in saved_win["tabs"]
            ], (index, actual["tabs"], saved_win["tabs"])
            for saved_tab in saved_win["tabs"]:
                restored_tab_id = tab_map[int(saved_tab["id"])]
                actual_tab = actual_tabs_by_id[restored_tab_id]
                assert str(actual_tab.get("title", "")) == str(saved_tab.get("title", "")), (
                    index,
                    actual_tab,
                    saved_tab,
                )
                expected_focused = f"t{pane_map[int(saved_tab['focused'][1:])]}"
                assert actual_tab.get("focused") == expected_focused, (index, actual_tab, saved_tab)
                saved_tree = saved_tab["tree"]
                actual_tree = actual_tab["tree"]
                assert bool(actual_tree.get("physics", True)) is bool(saved_tree.get("physics", True)), (
                    index,
                    actual_tree,
                    saved_tree,
                )
                assert abs(float(actual_tree["tiling_gap"]) - float(saved_tree["tiling_gap"])) <= 1e-4, (
                    index,
                    actual_tree,
                    saved_tree,
                )
                saved_windows = [saved_tree] if "pane" in saved_tree else saved_tree["windows"]
                actual_windows = [actual_tree] if "pane" in actual_tree else actual_tree["windows"]
                assert len(actual_windows) == len(saved_windows), (index, actual_windows, saved_windows)
                for actual_item, saved_item in zip(actual_windows, saved_windows):
                    expected_pane = f"t{pane_map[int(saved_item['pane'][1:])]}"
                    assert actual_item["pane"] == expected_pane, (index, actual_item, saved_item)
                    assert bool(actual_item.get("shown", True)) is bool(saved_item.get("shown", True)), (
                        index,
                        actual_item,
                        saved_item,
                    )
                    actual_rect = [float(v) for v in actual_item["rect"]["rect2"]]
                    saved_rect = [float(v) for v in saved_item["rect"]["rect2"]]
                    assert len(actual_rect) == 4 and all(
                        abs(a - b) <= 1e-4 for a, b in zip(actual_rect, saved_rect)
                    ), (index, actual_rect, saved_rect)
                actual_visual = actual_tab.get("graph_visual", {})
                saved_visual = saved_tab.get("graph_visual", {})
                expected_routes = {}
                for saved_route, via in saved_visual.get("routes", {}).items():
                    mapped_route = remap_route(saved_route, pane_map)
                    assert mapped_route != saved_route, (index, saved_route, mapped_route, pane_map)
                    expected_routes[mapped_route] = list(via)
                assert actual_visual.get("routes", {}) == expected_routes, (
                    index,
                    actual_visual,
                    expected_routes,
                )
                actual_reroutes = actual_visual.get("reroutes", {})
                saved_reroutes = saved_visual.get("reroutes", {})
                assert set(actual_reroutes) == set(saved_reroutes), (
                    index,
                    actual_reroutes,
                    saved_reroutes,
                )
                for reroute_id, saved_reroute in saved_reroutes.items():
                    actual_pos = [float(v) for v in actual_reroutes[reroute_id]["position"]["vec2"]]
                    saved_pos = [float(v) for v in saved_reroute["position"]["vec2"]]
                    assert len(actual_pos) == 2 and all(
                        abs(a - b) <= 1e-4 for a, b in zip(actual_pos, saved_pos)
                    ), (index, reroute_id, actual_pos, saved_pos)
                verified_routes += len(expected_routes)
                verified_reroutes += len(saved_reroutes)
            assert len(actual["panes"]) == len(saved_win["panes"]), (index, actual["panes"])
            panes_by_id = {int(p["id"]): p for p in actual["panes"]}
            for saved_pane in saved_win["panes"]:
                restored_id = pane_map[int(saved_pane["id"])]
                pane = panes_by_id[restored_id]
                assert int(pane["pid"]) > 0, pane
                os.kill(int(pane["pid"]), 0)
                assert str(pane["title"]) == str(saved_pane["title"]), (pane, saved_pane)
                assert int(pane["font_size"]) == int(saved_pane["font_size"]), (pane, saved_pane)
            if index == 0:
                saved_navs = [
                    (
                        tab["navigation"]["overview"],
                        tab["navigation"]["pan_only"],
                        float(tab["navigation"]["zoom"]),
                        tuple(float(v) for v in tab["navigation"]["center"]),
                    )
                    for tab in saved_win["tabs"]
                ]
                assert len(saved_navs) >= 2 and len(set(saved_navs)) == len(saved_navs), saved_navs
                for saved_tab in saved_win["tabs"]:
                    restored_tab_id = tab_map[int(saved_tab["id"])]
                    nav = actual_tabs_by_id[restored_tab_id]["navigation"]
                    expected_nav = saved_tab["navigation"]
                    assert nav["overview"] is expected_nav["overview"], (restored_tab_id, nav, expected_nav)
                    assert nav["pan_only"] is expected_nav["pan_only"], (restored_tab_id, nav, expected_nav)
                    assert abs(float(nav["zoom"]) - float(expected_nav["zoom"])) <= 0.0001, (
                        restored_tab_id,
                        nav,
                        expected_nav,
                    )
                    assert abs(float(nav["center"][0]) - float(expected_nav["center"][0])) <= 0.01, (
                        restored_tab_id,
                        nav,
                        expected_nav,
                    )
                    assert abs(float(nav["center"][1]) - float(expected_nav["center"][1])) <= 0.01, (
                        restored_tab_id,
                        nav,
                        expected_nav,
                    )
            if "graph" in saved_win:
                actual_graph = actual["graph"]
                saved_graph = saved_win["graph"]
                assert int(actual_graph["run_messages"]) == int(saved_graph["run_messages"]), actual_graph
                assert len(actual_graph["edges"]) == len(saved_graph["edges"]), actual_graph
                for saved_edge in saved_graph["edges"]:
                    expected_from = f"t{pane_map[int(saved_edge['from'][1:])]}"
                    expected_to = f"t{pane_map[int(saved_edge['to'][1:])]}"
                    matches = [
                        e
                        for e in actual_graph["edges"]
                        if e["from"] == expected_from and e["to"] == expected_to
                    ]
                    assert len(matches) == 1, (saved_edge, actual_graph["edges"])
                    assert matches[0]["from_port"] == saved_edge["from_port"]
                    assert matches[0]["to_port"] == saved_edge["to_port"]
                    assert matches[0]["outcome"] == saved_edge["outcome"]

        assert verified_routes > 0 and verified_reroutes > 0, (verified_routes, verified_reroutes)

        # Exercise every restored pane's live PTY: verify parent PID, non-ASCII cwd, grid size,
        # and collect real pane capability env vars from the first restored pane.
        server_desc = json.loads(server.descriptor.read_text(encoding="utf-8"))
        evidence_dir = root / "receipts"
        evidence_dir.mkdir()
        expected_panes: list[tuple[int, int, Path]] = []
        for session_id in restored_sessions:
            with LocalPeer(server_desc["local"], workspace=session_id) as peer:
                for pane in by_ws[session_id]["panes"]:
                    pane_id = int(pane["id"])
                    out_file = evidence_dir / f"pane-{pane_id}.json"
                    cmd = (
                        f"{shlex.quote(sys.executable)} {shlex.quote(str(receipt_script))} "
                        f"{shlex.quote(str(out_file))}\n"
                    )
                    reply = peer.action("text", pane_id, text=cmd)
                    assert reply["type"] == "ack", reply
                    expected_panes.append((pane_id, int(pane["pid"]), out_file))

        until(
            lambda: all(path.is_file() and path.stat().st_size > 0 for _, _, path in expected_panes),
            "Restored panes did not produce PTY child receipts",
            timeout=20,
        )
        pane_socket = ""
        pane_token = ""
        for pane_id, pane_pid, out_file in expected_panes:
            data = json.loads(out_file.read_text(encoding="utf-8"))
            assert int(data["parent"]) == pane_pid, (pane_id, pane_pid, data)
            assert Path(data["cwd"]).resolve() == cwd.resolve(), (pane_id, data)
            assert int(data["columns"]) > 0 and int(data["rows"]) > 0, (pane_id, data)
            if not pane_socket and data["socket"] and data["token"]:
                pane_socket = data["socket"]
                pane_token = data["token"]
        assert pane_socket and pane_token, "Restored pane did not expose GRAFFITTY_SOCKET/GRAFFITTY_TOKEN"

        # Real pane capability saves a checkpoint and answers `gft rpc session.capture`.
        checkpoint_dir = Path(env["GRAFFITTY_CHECKPOINT_DIR"])
        runtime_dir = checkpoint_dir / "runtime".encode("utf-8").hex()
        invalid_dir = checkpoint_dir / "invalid".encode("utf-8").hex()
        expected_windows = 1 + len(fixture["windows"])
        expected_tabs = len(initial_capture["windows"][0]["tabs"]) + sum(
            len(window["tabs"]) for window in fixture["windows"]
        )
        expected_panes = len(initial_capture["windows"][0]["panes"]) + sum(
            len(window["panes"]) for window in fixture["windows"]
        )

        cap_env = dict(env, GRAFFITTY_SOCKET=pane_socket, GRAFFITTY_TOKEN=pane_token)
        saved_run = subprocess.run(
            [str(cli), "checkpoint", "save", "--tag", "runtime"],
            env=cap_env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert saved_run.returncode == 0, saved_run.stdout + saved_run.stderr
        saved_receipt = json.loads(saved_run.stdout)
        assert saved_receipt.get("windows") == expected_windows, saved_receipt
        assert saved_receipt.get("tabs") == expected_tabs, saved_receipt
        assert saved_receipt.get("panes") == expected_panes, saved_receipt
        saved_path = Path(saved_receipt["path"])
        assert saved_path.is_file(), saved_receipt
        assert saved_path.parent.resolve() == runtime_dir.resolve(), (saved_path, runtime_dir)
        assert saved_path.stat().st_mode & 0o777 == 0o600, saved_path
        saved_doc = json.loads(saved_path.read_text(encoding="utf-8"))
        assert saved_doc.get("version") == 1, saved_doc
        assert saved_doc.get("tag") == "runtime", saved_doc
        assert len(saved_doc.get("windows", [])) == expected_windows, saved_doc
        assert {w["workspace"] for w in saved_doc["windows"]} == {independent_session, *restored_sessions}, saved_doc
        assert sum(len(w.get("tabs", [])) for w in saved_doc["windows"]) == expected_tabs, saved_doc
        assert sum(len(w.get("panes", [])) for w in saved_doc["windows"]) == expected_panes, saved_doc

        capture_run = subprocess.run(
            [str(cli), "rpc", "session.capture"],
            env=cap_env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert capture_run.returncode == 0, capture_run.stdout + capture_run.stderr
        captured_text = json.loads(capture_run.stdout)
        assert captured_text.get("version") == 1, captured_text
        assert isinstance(captured_text.get("result", {}).get("text"), str), captured_text

        # Forged GRAFFITTY_TOKEN must be rejected with unauthorized and leave no checkpoint files.
        assert not invalid_dir.exists(), invalid_dir
        runtime_entries_before = sorted(p.name for p in runtime_dir.iterdir())
        bad_env = dict(env, GRAFFITTY_SOCKET=pane_socket, GRAFFITTY_TOKEN="invalid-acceptance-capability")
        rejected = subprocess.run(
            [str(cli), "checkpoint", "save", "--tag", "invalid"],
            env=bad_env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert rejected.returncode != 0, rejected.stdout + rejected.stderr
        assert "unauthorized" in (rejected.stdout + rejected.stderr), rejected.stdout + rejected.stderr
        assert not invalid_dir.exists(), list(invalid_dir.iterdir())
        assert sorted(p.name for p in runtime_dir.iterdir()) == runtime_entries_before

        print("GPUI checkpoint restore harness passed")

    if chromium_host is not None:
        run_chromium_restore(gpui, cli, chromium_host)


if __name__ == "__main__":
    main()
