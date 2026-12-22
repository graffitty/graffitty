import asyncio
import json
import time

import pytest

from graffitty_graph_protocol import Client, GraphError, TruncatedReplyError
from graffitty_graph_protocol.client import MAX_REQUEST


@pytest.mark.parametrize("mode", ["ok", "error", "wrong_id", "incomplete", "timeout"])
def test_rpc_validation(mode):
    async def check():
        requests = []
        async def handle(reader, writer):
            request = json.loads(await reader.readline())
            requests.append(request)
            try:
                if mode == "timeout":
                    await reader.read()
                    return
                reply = {"id": "wrong" if mode == "wrong_id" else request["id"], "result": {"ok": True}}
                if mode == "error":
                    reply = {"id": request["id"], "error": {"code": "denied", "message": "Permission denied"}}
                writer.write((json.dumps(reply) + ("" if mode == "incomplete" else "\n")).encode())
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()
        server = await asyncio.start_server(handle, "127.0.0.1", 0)
        async with server:
            client = Client(f"tcp://127.0.0.1:{server.sockets[0].getsockname()[1]}", "private-token", timeout=.1)
            assert "private-token" not in repr(client)
            if mode == "ok":
                assert await client.call("agent.heartbeat", {}) == {"ok": True}
            else:
                expected = {"error": GraphError, "timeout": TimeoutError, "incomplete": TruncatedReplyError}
                with pytest.raises(expected.get(mode, ValueError)):
                    await client.call("agent.heartbeat", {})
            assert requests[0]["token"] == "private-token"
            assert requests[0]["version"] == 1
    asyncio.run(check())


def test_size_and_remote_endpoint_rejected_without_connecting():
    async def check():
        with pytest.raises(ValueError, match="exceeds"):
            await Client("/missing", "test").call("graph.emit", {"text": "x" * MAX_REQUEST})
        with pytest.raises(ValueError, match="loopback"):
            await Client("tcp://192.0.2.1:123", "test").call("graph.inbox", {})
    asyncio.run(check())


class _FakeOverlapped:
    def __init__(self, *, transferred=0, buf=b"", pending=False, hang=False):
        self.event = object()
        self._transferred = transferred
        self._buf = buf
        self.pending = pending
        self.hang = hang
        self.cancelled = False

    def cancel(self):
        self.cancelled = True

    def GetOverlappedResult(self, wait):
        if self.cancelled:
            err = OSError("operation aborted")
            err.winerror = 995
            raise err
        return self._transferred, 0

    def getbuffer(self):
        return self._buf


class _FakeWinApi:
    GENERIC_READ = 0x80000000
    GENERIC_WRITE = 0x40000000
    NULL = 0
    OPEN_EXISTING = 3
    FILE_FLAG_OVERLAPPED = 0x40000000
    ERROR_PIPE_BUSY = 231
    ERROR_IO_PENDING = 997
    ERROR_SEM_TIMEOUT = 121
    ERROR_BROKEN_PIPE = 109
    WAIT_OBJECT_0 = 0
    WAIT_TIMEOUT = 258

    def __init__(self, *, busy_once=False, hang_read=False):
        self.busy_once = busy_once
        self.hang_read = hang_read
        self.waited_pipes = []
        self.written = bytearray()
        self.closed = []
        self.overlapped = []
        self._reply_chunks = None

    def CreateFile(self, path, access, share, sa, disposition, flags, template):
        assert path == r"\\.\pipe\graffitty-test"
        if self.busy_once:
            self.busy_once = False
            err = OSError("pipe busy")
            err.winerror = self.ERROR_PIPE_BUSY
            raise err
        return 42

    def WaitNamedPipe(self, path, timeout_ms):
        self.waited_pipes.append((path, timeout_ms))

    def WriteFile(self, handle, chunk, overlapped=False):
        assert handle == 42 and overlapped is True
        self.written.extend(chunk)
        ov = _FakeOverlapped(transferred=len(chunk), pending=True)
        self.overlapped.append(ov)
        return ov, self.ERROR_IO_PENDING

    def ReadFile(self, handle, size, overlapped=False):
        assert handle == 42 and overlapped is True
        if self.hang_read:
            ov = _FakeOverlapped(pending=True, hang=True)
            self.overlapped.append(ov)
            return ov, self.ERROR_IO_PENDING
        if self._reply_chunks is None:
            request = json.loads(self.written.decode())
            reply = (json.dumps({"id": request["id"], "result": {"size": len(request["params"]["blob"])}}) + "\n").encode()
            mid = len(reply) // 2
            self._reply_chunks = [reply[:mid], reply[mid:]]
        chunk = self._reply_chunks.pop(0) if self._reply_chunks else b""
        ov = _FakeOverlapped(transferred=len(chunk), buf=chunk, pending=True)
        self.overlapped.append(ov)
        return ov, self.ERROR_IO_PENDING

    def WaitForSingleObject(self, event, timeout_ms):
        ov = next(item for item in self.overlapped if item.event is event)
        if ov.hang:
            time.sleep(min(timeout_ms / 1000, 0.005))
            return self.WAIT_TIMEOUT
        return self.WAIT_OBJECT_0

    def CloseHandle(self, handle):
        self.closed.append(handle)


def test_windows_ipc_pipe_handles_large_payload_without_subprocess(monkeypatch):
    from graffitty_graph_protocol import client as client_mod

    winapi = _FakeWinApi(busy_once=True)
    real_exchange = client_mod._exchange_windows_pipe
    monkeypatch.setattr(client_mod.os, "name", "nt")
    monkeypatch.setattr(
        client_mod,
        "_exchange_windows_pipe",
        lambda pipe, data, timeout, stop: real_exchange(pipe, data, timeout, stop, winapi=winapi),
    )

    async def check():
        payload = "x" * (64 * 1024)  # Exceeds Windows' 32,767-char CreateProcessW command-line limit.
        result = await Client(r"ipc://\\.\pipe\graffitty-test", "pipe-token").call(
            "agent.checkpoint", {"blob": payload}
        )
        assert result == {"size": 64 * 1024}

    asyncio.run(check())
    assert len(winapi.waited_pipes) == 1
    assert winapi.closed == [42]
    sent = json.loads(winapi.written.decode())
    assert sent["token"] == "pipe-token"
    assert sent["method"] == "agent.checkpoint"


def test_windows_ipc_pipe_rejects_non_pipe_and_cancels_on_timeout(monkeypatch):
    from graffitty_graph_protocol import client as client_mod

    winapi = _FakeWinApi(hang_read=True)
    real_exchange = client_mod._exchange_windows_pipe
    monkeypatch.setattr(client_mod.os, "name", "nt")
    monkeypatch.setattr(
        client_mod,
        "_exchange_windows_pipe",
        lambda pipe, data, timeout, stop: real_exchange(pipe, data, timeout, stop, winapi=winapi),
    )

    async def check():
        with pytest.raises(ValueError, match="Windows graph IPC"):
            await Client(r"ipc://C:\temp\not-a-pipe", "pipe-token").call("agent.heartbeat", {})
        with pytest.raises(TimeoutError):
            await Client(r"ipc://\\.\pipe\graffitty-test", "pipe-token", timeout=0.05).call("agent.heartbeat", {})

    asyncio.run(check())
    assert any(ov.cancelled for ov in winapi.overlapped if ov.hang)
    assert winapi.closed == [42]
