"""Unit checks for PrivateServer graceful teardown: never spawn servers or touch ambient state."""
import ctypes
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

sys.path[:0] = [str(Path(__file__).resolve().parents[2] / "tests/support")]
import e2e_server


class FakeProcess:
    def __init__(self, pid: int = 4242, returncode: int | None = None, *, exit_on_wait: bool = True,
                 wait_timeouts: int = 0, poll_sequence: list[int | None] | None = None):
        self.pid = pid
        self.returncode = returncode
        self.exit_on_wait = exit_on_wait
        self.wait_timeouts = wait_timeouts
        self.poll_sequence = list(poll_sequence) if poll_sequence is not None else None
        self.wait_calls: list[float | None] = []
        self.terminated = 0
        self.killed = 0

    def poll(self):
        if self.poll_sequence is not None and self.poll_sequence:
            value = self.poll_sequence.pop(0)
            self.returncode = value
            return value
        return self.returncode

    def wait(self, timeout=None):
        self.wait_calls.append(timeout)
        if self.wait_timeouts > 0:
            self.wait_timeouts -= 1
            raise subprocess.TimeoutExpired(cmd=["gft"], timeout=timeout)
        if self.exit_on_wait and self.returncode is None:
            self.returncode = 0
        return self.returncode

    def terminate(self):
        self.terminated += 1

    def kill(self):
        self.killed += 1
        self.returncode = -9


class FakeUnixSocket:
    def __init__(self, peer_raw: bytes | None, reply_builder=None, getsockopt_error: OSError | None = None):
        self.peer_raw = peer_raw
        self.reply_builder = reply_builder
        self.getsockopt_error = getsockopt_error
        self.connected: str | None = None
        self.sent: list[bytes] = []
        self.getsockopt_calls: list[tuple[int, int, int]] = []
        self.closed = False
        self._reply_chunks: list[bytes] = []

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        self.closed = True

    def settimeout(self, _timeout):
        pass

    def connect(self, endpoint):
        self.connected = endpoint

    def getsockopt(self, level, optname, buflen=0):
        self.getsockopt_calls.append((level, optname, buflen))
        if self.getsockopt_error is not None:
            raise self.getsockopt_error
        return self.peer_raw

    def sendall(self, data: bytes):
        self.sent.append(data)
        if self.reply_builder is not None:
            reply = self.reply_builder(data)
            if isinstance(reply, bytes):
                self._reply_chunks = [reply]
            elif reply is not None:
                self._reply_chunks = list(reply)

    def recv(self, size: int) -> bytes:
        if not self._reply_chunks:
            return b""
        chunk = self._reply_chunks.pop(0)
        if len(chunk) > size:
            self._reply_chunks.insert(0, chunk[size:])
            return chunk[:size]
        return chunk


class FakeWindowsPipe:
    def __init__(self, reply_builder=None):
        self.reply_builder = reply_builder
        self.written = bytearray()
        self.pending = bytearray()
        self.closed = False

    def fileno(self) -> int:
        return 7

    def write(self, data) -> int:
        raw = bytes(data)
        self.written.extend(raw)
        if self.reply_builder is not None:
            reply = self.reply_builder(raw)
            if reply:
                self.pending.extend(reply)
        return len(raw)

    def read(self, size: int) -> bytes:
        chunk = bytes(self.pending[:size])
        del self.pending[:size]
        return chunk

    def close(self):
        self.closed = True


def _stopping_reply(payload: bytes, *, result=None, error=None, reply_id=None) -> bytes:
    request = json.loads(payload.decode("utf-8"))
    body = {"id": request["id"] if reply_id is None else reply_id, "version": 1}
    if error is not None:
        body["error"] = error
    else:
        body["result"] = {"stopping": True} if result is None else result
    return (json.dumps(body) + "\n").encode("utf-8")


def _temp_root():
    short = "/tmp" if os.name == "posix" and Path("/tmp").is_dir() else None
    return tempfile.TemporaryDirectory(prefix="gft-u-", dir=short)


class PrivateServerTeardownTests(unittest.TestCase):
    def test_snapshot_ignores_disk_mutation_and_ambient_env_on_graceful_stop(self):
        with _temp_root() as tmp:
            root = Path(tmp)
            binary = root / "gft"
            binary.write_bytes(b"")
            process = FakeProcess(pid=4242)
            fake_socket = FakeUnixSocket(
                struct.pack("i", 4242),
                reply_builder=lambda data: [
                    _stopping_reply(data)[:16],
                    _stopping_reply(data)[16:],
                ],
            )

            def fake_popen(command, **_kwargs):
                descriptor = Path(command[command.index("--connection") + 1])
                descriptor.write_text(json.dumps({
                    "pid": 4242,
                    "url": "ws://127.0.0.1:45678",
                    "token": "remote-token",
                    "local": {"url": "ipc:///tmp/owned.sock", "token": "owned-token", "protocol": 1},
                    "remote": {"url": "ws://127.0.0.1:45678", "token": "remote-token", "protocol": 1, "pid": 4242},
                }))
                return process

            env = {"GRAFFITTY_SERVER_DESCRIPTOR": "/tmp/ambient-before.json"}
            with (
                patch.dict(os.environ, {"GRAFFITTY_TEST_SERVER": str(binary),
                                        "GRAFFITTY_SERVER_DESCRIPTOR": "/tmp/ambient.json"}, clear=False),
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "darwin"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.subprocess, "Popen", side_effect=fake_popen),
                patch.object(e2e_server.subprocess, "run") as run_mock,
                patch.object(e2e_server.socket, "socket", return_value=fake_socket),
            ):
                with e2e_server.PrivateServer(env, root, "/bin/sh", listen="127.0.0.1:0") as owner:
                    # Mutate disk descriptor, env, and external attributes after startup.
                    owner.descriptor.write_text(json.dumps({
                        "pid": 9999,
                        "local": {"url": "ipc:///tmp/foreign.sock", "token": "foreign-token"},
                    }))
                    owner.env["GRAFFITTY_SERVER_DESCRIPTOR"] = "/tmp/ambient-after.json"
                    owner.local = {"url": "ipc:///tmp/mutated.sock", "token": "mutated-token"}

            self.assertEqual(fake_socket.connected, "/tmp/owned.sock")
            self.assertEqual(len(fake_socket.sent), 1)
            self.assertTrue(fake_socket.sent[0].endswith(b"\n"))
            request = json.loads(fake_socket.sent[0].decode("utf-8"))
            self.assertEqual(request["version"], 1)
            self.assertEqual(request["token"], "owned-token")
            self.assertEqual(request["method"], "server.stop")
            self.assertEqual(request["params"], {"kill_sessions": True})
            self.assertEqual(process.wait_calls, [e2e_server.STOP_WAIT_TIMEOUT])
            self.assertEqual(process.terminated, 0)
            self.assertEqual(process.killed, 0)
            run_mock.assert_not_called()
            cleanup = json.loads((owner.directory / "cleanup.json").read_text())
            self.assertEqual(cleanup, {"owned_pid": 4242, "exit_code": 0, "stopped": True})

    def test_peer_pid_mismatch_never_sends_stop_and_falls_back_to_terminate(self):
        with _temp_root() as tmp:
            owner = e2e_server.PrivateServer({}, Path(tmp), "/bin/sh")
            owner.directory.mkdir(parents=True, exist_ok=True)
            process = FakeProcess(pid=4242)
            owner.process = process
            owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            fake_socket = FakeUnixSocket(struct.pack("i", 9999))

            with (
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "darwin"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.socket, "socket", return_value=fake_socket),
            ):
                owner.__exit__(None, None, None)

            self.assertEqual(fake_socket.connected, "/tmp/owned.sock")
            self.assertEqual(fake_socket.sent, [])
            self.assertTrue(fake_socket.closed)
            self.assertEqual(process.terminated, 1)
            self.assertEqual(process.killed, 0)
            self.assertEqual(process.wait_calls, [e2e_server.TERMINATE_WAIT_TIMEOUT])

    def test_linux_so_peercred_and_server_closing_reply(self):
        with _temp_root() as tmp:
            owner = e2e_server.PrivateServer({}, Path(tmp), "/bin/sh")
            owner.directory.mkdir(parents=True, exist_ok=True)
            process = FakeProcess(pid=4242)
            owner.process = process
            owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            fake_socket = FakeUnixSocket(
                struct.pack("3i", 4242, 1000, 1000),
                reply_builder=lambda data: _stopping_reply(
                    data, error={"code": "server_closing", "message": "Server is closing"}
                ),
            )

            with (
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "linux"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.socket, "SO_PEERCRED", 17, create=True),
                patch.object(e2e_server.socket, "socket", return_value=fake_socket),
            ):
                owner.__exit__(None, None, None)

            self.assertEqual(len(fake_socket.sent), 1)
            self.assertEqual(process.wait_calls, [e2e_server.STOP_WAIT_TIMEOUT])
            self.assertEqual(process.terminated, 0)
            self.assertEqual(process.killed, 0)

    def test_unsupported_platform_skips_stop_and_escalates_terminate_to_kill(self):
        with _temp_root() as tmp:
            owner = e2e_server.PrivateServer({}, Path(tmp), "/bin/sh")
            owner.directory.mkdir(parents=True, exist_ok=True)
            process = FakeProcess(pid=4242, wait_timeouts=1)
            owner.process = process
            owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            fake_socket = FakeUnixSocket(struct.pack("i", 4242))

            with (
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "freebsd14"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.socket, "socket", return_value=fake_socket),
            ):
                owner.__exit__(None, None, None)

            self.assertEqual(fake_socket.sent, [])
            self.assertEqual(process.terminated, 1)
            self.assertEqual(process.killed, 1)
            self.assertEqual(
                process.wait_calls,
                [e2e_server.TERMINATE_WAIT_TIMEOUT, e2e_server.KILL_WAIT_TIMEOUT],
            )

    def test_exited_or_unowned_process_never_sends_stop_or_signals(self):
        with _temp_root() as tmp:
            # Already exited owned process (e.g. natural shutdown).
            owner = e2e_server.PrivateServer({}, Path(tmp) / "exited", "/bin/sh")
            owner.directory.mkdir(parents=True, exist_ok=True)
            exited = FakeProcess(pid=4242, returncode=0)
            owner.process = exited
            owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            with (
                patch.object(e2e_server.socket, "socket") as sock_mock,
                patch.object(e2e_server.subprocess, "run") as run_mock,
            ):
                owner.__exit__(None, None, None)
            sock_mock.assert_not_called()
            run_mock.assert_not_called()
            self.assertEqual(exited.terminated, 0)
            self.assertEqual(exited.killed, 0)

            # Owned process exits between peer PID check and sendall.
            raced_owner = e2e_server.PrivateServer({}, Path(tmp) / "raced", "/bin/sh")
            raced_owner.directory.mkdir(parents=True, exist_ok=True)
            # poll() calls: __exit__ outer, _request_graceful_stop, _send_verified_stop entry,
            # post-peer-PID check (exited!), post-stop fallback check.
            raced = FakeProcess(pid=4242, poll_sequence=[None, None, None, 0, 0])
            raced_owner.process = raced
            raced_owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            raced_socket = FakeUnixSocket(struct.pack("i", 4242))
            with (
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "darwin"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.socket, "socket", return_value=raced_socket),
            ):
                raced_owner.__exit__(None, None, None)
            self.assertEqual(raced_socket.sent, [])
            self.assertEqual(raced.terminated, 0)
            self.assertEqual(raced.killed, 0)

            # Unowned / never-spawned instance never acts on any server.
            unowned = e2e_server.PrivateServer({}, Path(tmp) / "unowned", "/bin/sh")
            unowned._stop_target = (4242, "ipc:///tmp/ambient.sock", "ambient-token")
            with (
                patch.object(e2e_server.socket, "socket") as sock_mock,
                patch.object(e2e_server.subprocess, "run") as run_mock,
            ):
                unowned.__exit__(None, None, None)
            sock_mock.assert_not_called()
            run_mock.assert_not_called()
            self.assertFalse((unowned.directory / "cleanup.json").exists())

    def test_windows_named_pipe_verified_stop_and_taskkill_fallback(self):
        def make_kernel32(pipe: FakeWindowsPipe, reported_pid: int):
            def get_pid(_handle, pid_ptr):
                pid_ptr._obj.value = reported_pid
                return 1

            def peek_pipe(_handle, _buf, _size, _read, avail_ptr, _left):
                avail_ptr._obj.value = len(pipe.pending)
                return 1

            return types.SimpleNamespace(
                GetNamedPipeServerProcessId=get_pid,
                PeekNamedPipe=peek_pipe,
            )

        fake_msvcrt = types.SimpleNamespace(get_osfhandle=lambda _fd: 0x1234)

        with _temp_root() as tmp:
            # Matching Windows named pipe server PID -> graceful stop, no taskkill.
            owner = e2e_server.PrivateServer({}, Path(tmp) / "win-ok", "pwsh.exe")
            owner.directory.mkdir(parents=True, exist_ok=True)
            process = FakeProcess(pid=4242)
            owner.process = process
            owner._stop_target = (4242, r"ipc://\\.\pipe\graffitty-owned", "owned-token")
            pipe = FakeWindowsPipe(reply_builder=_stopping_reply)
            kernel32 = make_kernel32(pipe, 4242)

            with (
                patch.object(e2e_server, "_is_windows", return_value=True),
                patch.dict(sys.modules, {"msvcrt": fake_msvcrt}),
                patch.object(ctypes, "WinDLL", return_value=kernel32, create=True),
                patch.object(ctypes, "get_last_error", return_value=0, create=True),
                patch.object(e2e_server, "_open_windows_pipe", return_value=pipe),
                patch.object(e2e_server.subprocess, "run") as run_mock,
            ):
                owner.__exit__(None, None, None)

            request = json.loads(pipe.written.decode("utf-8"))
            self.assertEqual(request["method"], "server.stop")
            self.assertEqual(request["params"], {"kill_sessions": True})
            self.assertEqual(request["token"], "owned-token")
            self.assertTrue(pipe.closed)
            self.assertEqual(process.wait_calls, [e2e_server.STOP_WAIT_TIMEOUT])
            run_mock.assert_not_called()

            # Mismatched pipe server PID -> never write, fall back to taskkill /T /F.
            mismatch_owner = e2e_server.PrivateServer({}, Path(tmp) / "win-mismatch", "pwsh.exe")
            mismatch_owner.directory.mkdir(parents=True, exist_ok=True)
            mismatch_proc = FakeProcess(pid=4242)
            mismatch_owner.process = mismatch_proc
            mismatch_owner._stop_target = (4242, r"ipc://\\.\pipe\graffitty-owned", "owned-token")
            mismatch_pipe = FakeWindowsPipe()
            mismatch_kernel = make_kernel32(mismatch_pipe, 7777)

            with (
                patch.object(e2e_server, "_is_windows", return_value=True),
                patch.dict(sys.modules, {"msvcrt": fake_msvcrt}),
                patch.object(ctypes, "WinDLL", return_value=mismatch_kernel, create=True),
                patch.object(ctypes, "get_last_error", return_value=0, create=True),
                patch.object(e2e_server, "_open_windows_pipe", return_value=mismatch_pipe),
                patch.object(e2e_server.subprocess, "run") as run_mock,
            ):
                mismatch_owner.__exit__(None, None, None)

            self.assertEqual(bytes(mismatch_pipe.written), b"")
            self.assertTrue(mismatch_pipe.closed)
            run_mock.assert_called_once_with(
                ["taskkill.exe", "/PID", "4242", "/T", "/F"],
                capture_output=True,
                timeout=15,
            )
            self.assertEqual(mismatch_proc.wait_calls, [e2e_server.KILL_WAIT_TIMEOUT])

    def test_non_ipc_or_rejected_reply_falls_back_safely(self):
        process = FakeProcess(pid=4242)
        with (
            patch.object(e2e_server.socket, "socket") as sock_mock,
            patch.object(e2e_server, "_open_windows_pipe") as pipe_mock,
        ):
            self.assertFalse(e2e_server._send_verified_stop(process, "ws://127.0.0.1:8080", "tok"))
            self.assertFalse(e2e_server._send_verified_stop(process, "ipc:///tmp/owned.sock", ""))
            self.assertFalse(e2e_server._send_verified_stop(process, "ipc://", "tok"))
        sock_mock.assert_not_called()
        pipe_mock.assert_not_called()

        with _temp_root() as tmp:
            owner = e2e_server.PrivateServer({}, Path(tmp), "/bin/sh")
            owner.directory.mkdir(parents=True, exist_ok=True)
            owner.process = process
            owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            rejected_socket = FakeUnixSocket(
                struct.pack("i", 4242),
                reply_builder=lambda data: _stopping_reply(
                    data, error={"code": "forbidden", "message": "Local server capability required"}
                ),
            )
            with (
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "darwin"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.socket, "socket", return_value=rejected_socket),
            ):
                owner.__exit__(None, None, None)
            self.assertEqual(process.terminated, 1)
            self.assertEqual(process.wait_calls, [e2e_server.TERMINATE_WAIT_TIMEOUT])

    def test_graceful_stop_timeout_falls_back_to_terminate(self):
        with _temp_root() as tmp:
            owner = e2e_server.PrivateServer({}, Path(tmp), "/bin/sh")
            owner.directory.mkdir(parents=True, exist_ok=True)
            process = FakeProcess(pid=4242, wait_timeouts=1)
            owner.process = process
            owner._stop_target = (4242, "ipc:///tmp/owned.sock", "owned-token")
            fake_socket = FakeUnixSocket(struct.pack("i", 4242), reply_builder=_stopping_reply)
            with (
                patch.object(e2e_server, "_is_windows", return_value=False),
                patch.object(e2e_server.sys, "platform", "darwin"),
                patch.object(e2e_server.socket, "AF_UNIX", 1, create=True),
                patch.object(e2e_server.socket, "socket", return_value=fake_socket),
            ):
                owner.__exit__(None, None, None)
            self.assertEqual(len(fake_socket.sent), 1)
            self.assertEqual(process.terminated, 1)
            self.assertEqual(process.killed, 0)
            self.assertEqual(
                process.wait_calls,
                [e2e_server.STOP_WAIT_TIMEOUT, e2e_server.TERMINATE_WAIT_TIMEOUT],
            )


if __name__ == "__main__":
    unittest.main()
