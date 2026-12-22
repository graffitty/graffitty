"""The same newline-delimited, authenticated local RPC used by the Rust SDK."""
import asyncio
import ipaddress
import json
import os
import threading
import time
from urllib.parse import urlsplit
from uuid import uuid4

MAX_REQUEST = 4 * 1024 * 1024
MAX_MESSAGE = MAX_REQUEST + 68 * 1024
_WINDOWS_PIPE_PREFIX = "\\\\.\\pipe\\"


def _wait_overlapped(winapi, ov, err: int, deadline: float, stop: threading.Event) -> tuple[int, int]:
    completed = False
    try:
        if err == winapi.ERROR_IO_PENDING:
            while True:
                if stop.is_set():
                    raise InterruptedError("Windows named pipe request cancelled")
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError("Windows named pipe I/O timed out")
                wait_ms = max(1, min(50, int(remaining * 1000)))
                result = winapi.WaitForSingleObject(ov.event, wait_ms)
                if result == winapi.WAIT_OBJECT_0:
                    break
                if result != winapi.WAIT_TIMEOUT:
                    raise OSError(f"WaitForSingleObject failed: {result}")
        completed = True
        return ov.GetOverlappedResult(True)
    finally:
        if not completed:
            ov.cancel()
            try:
                ov.GetOverlappedResult(True)
            except OSError:
                pass


def _exchange_windows_pipe(
    pipe: str, data: bytes, timeout: float, stop: threading.Event, *, winapi=None
) -> bytes:
    if winapi is None:
        import _winapi as winapi
    deadline = time.monotonic() + timeout
    sem_timeout = getattr(winapi, "ERROR_SEM_TIMEOUT", 121)
    broken_pipe = getattr(winapi, "ERROR_BROKEN_PIPE", 109)
    while True:
        if stop.is_set():
            raise InterruptedError("Windows named pipe request cancelled")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("Timed out opening Windows named pipe")
        try:
            handle = winapi.CreateFile(
                pipe,
                winapi.GENERIC_READ | winapi.GENERIC_WRITE,
                0,
                winapi.NULL,
                winapi.OPEN_EXISTING,
                winapi.FILE_FLAG_OVERLAPPED,
                winapi.NULL,
            )
            break
        except OSError as error:
            if getattr(error, "winerror", None) != winapi.ERROR_PIPE_BUSY:
                raise
            wait_ms = max(1, min(50, int(remaining * 1000)))
            try:
                winapi.WaitNamedPipe(pipe, wait_ms)
            except OSError as wait_error:
                if getattr(wait_error, "winerror", None) != sem_timeout:
                    raise
    try:
        offset = 0
        while offset < len(data):
            chunk = data[offset:offset + 65536]
            ov, err = winapi.WriteFile(handle, chunk, overlapped=True)
            written, _ = _wait_overlapped(winapi, ov, err, deadline, stop)
            if written <= 0:
                raise OSError("Windows named pipe closed during write")
            offset += written
        response = bytearray()
        while True:
            remaining_bytes = MAX_MESSAGE + 1 - len(response)
            if remaining_bytes <= 0:
                raise ValueError("Oversized API response")
            try:
                ov, err = winapi.ReadFile(handle, min(65536, remaining_bytes), overlapped=True)
                nread, _ = _wait_overlapped(winapi, ov, err, deadline, stop)
            except BrokenPipeError:
                break
            except OSError as error:
                if getattr(error, "winerror", None) == broken_pipe:
                    break
                raise
            if nread == 0:
                break
            chunk = ov.getbuffer()
            newline = chunk.find(b"\n")
            if newline != -1:
                response.extend(chunk[:newline + 1])
                break
            response.extend(chunk)
        return bytes(response)
    finally:
        winapi.CloseHandle(handle)


class TruncatedReplyError(ConnectionError):
    """The host closed the connection before finishing its reply."""


class GraphError(RuntimeError):
    def __init__(self, method, error):
        self.method = method
        self.code = error.get("code", "unknown")
        super().__init__(f"{method}: {error.get('message', 'Host rejected request')}")


class Client:
    def __init__(self, endpoint: str | None = None, token: str | None = None, *, timeout: float = 5):
        self.endpoint = endpoint if endpoint is not None else os.environ.get("GRAFFITTY_SOCKET", "")
        self._token = token if token is not None else os.environ.get("GRAFFITTY_TOKEN", "")
        self.timeout = timeout
        if not self.endpoint or not self._token:
            raise ValueError("Run inside a Graffitty pane (GRAFFITTY_SOCKET/TOKEN required)")
        if timeout <= 0:
            raise ValueError("timeout must be positive")

    async def _call_windows_pipe(self, data: bytes) -> bytes:
        pipe = self.endpoint.removeprefix("ipc://")
        if not pipe.startswith(_WINDOWS_PIPE_PREFIX) or len(pipe) <= len(_WINDOWS_PIPE_PREFIX):
            raise ValueError("Invalid Windows graph IPC endpoint")
        stop = threading.Event()
        try:
            return await asyncio.to_thread(_exchange_windows_pipe, pipe, data, self.timeout, stop)
        finally:
            stop.set()

    async def call(self, method: str, params: dict) -> dict:
        if not isinstance(params, dict):
            raise TypeError("Expected a JSON object")
        request = dict(id=str(uuid4()), version=1, token=self._token, method=method, params=params)
        data = (json.dumps(request, ensure_ascii=False, allow_nan=False) + "\n").encode()
        if len(data) > MAX_REQUEST:
            raise ValueError(f"API request exceeds {MAX_REQUEST} bytes; send a file path instead")
        async with asyncio.timeout(self.timeout):
            if os.name == "nt" and self.endpoint.startswith("ipc://"):
                line = await self._call_windows_pipe(data)
            else:
                if self.endpoint.startswith("tcp://"):
                    address = urlsplit(self.endpoint)
                    if not address.hostname or not ipaddress.ip_address(address.hostname).is_loopback:
                        raise ValueError("Graph TCP endpoint must be a loopback IP address")
                    if address.port is None or address.path or address.query or address.fragment or address.username:
                        raise ValueError("Invalid graph TCP endpoint")
                    reader, writer = await asyncio.open_connection(address.hostname, address.port, limit=MAX_MESSAGE)
                else:
                    reader, writer = await asyncio.open_unix_connection(self.endpoint.removeprefix("ipc://"), limit=MAX_MESSAGE)
                try:
                    writer.write(data)
                    await writer.drain()
                    line = await reader.readline()
                finally:
                    writer.close()
                    await writer.wait_closed()
            if len(line) > MAX_MESSAGE:
                raise ValueError("Oversized API response")
            if not line.endswith(b"\n"):
                raise TruncatedReplyError("Connection closed before the API response ended")
            reply = json.loads(line)
            if not isinstance(reply, dict) or reply.get("id") != request["id"]:
                raise ValueError("Mismatched API response ID")
        if not isinstance(reply, dict) or (("result" in reply) == ("error" in reply)):
            raise ValueError("Invalid API response")
        if "error" in reply:
            raise GraphError(method, reply["error"])
        return reply["result"]
