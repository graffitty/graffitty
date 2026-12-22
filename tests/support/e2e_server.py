"""A test owns one explicit private session server; frontends only attach to it."""
from __future__ import annotations
import json, os, pathlib, shutil, socket, struct, subprocess, sys, tempfile, time, uuid
from e2e_background import clear_background
ROOT = pathlib.Path(__file__).resolve().parents[2]
STOP_RPC_TIMEOUT = 10.0
STOP_WAIT_TIMEOUT = 10.0
TERMINATE_WAIT_TIMEOUT = 10.0
KILL_WAIT_TIMEOUT = 5.0
MAX_STOP_REPLY = 64 * 1024
_DARWIN_SOL_LOCAL = 0
_DARWIN_LOCAL_PEERPID = 0x002
_WIN_ERROR_BROKEN_PIPE = 109
_WIN_ERROR_PIPE_BUSY = 231


def _is_windows() -> bool:
    return os.name == 'nt'


def _unix_peer_pid(connection: socket.socket) -> int | None:
    """Return the kernel peer PID for a connected Unix stream socket, or None."""
    try:
        if sys.platform == 'darwin':
            sol_local = getattr(socket, 'SOL_LOCAL', _DARWIN_SOL_LOCAL)
            local_peerpid = getattr(socket, 'LOCAL_PEERPID', _DARWIN_LOCAL_PEERPID)
            raw = connection.getsockopt(sol_local, local_peerpid, struct.calcsize('i'))
            pid = struct.unpack('i', raw)[0]
            return pid if pid > 0 else None
        if sys.platform.startswith('linux'):
            so_peercred = getattr(socket, 'SO_PEERCRED', None)
            if so_peercred is None:
                return None
            raw = connection.getsockopt(socket.SOL_SOCKET, so_peercred, struct.calcsize('3i'))
            pid = struct.unpack('3i', raw)[0]
            return pid if pid > 0 else None
    except (OSError, struct.error):
        return None
    return None


def _read_unix_line(connection: socket.socket, deadline: float) -> bytes | None:
    buffer = bytearray()
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return None
        connection.settimeout(remaining)
        chunk = connection.recv(min(4096, MAX_STOP_REPLY - len(buffer)))
        if not chunk:
            return None
        buffer.extend(chunk)
        newline = buffer.find(b'\n')
        if newline != -1:
            return bytes(buffer[:newline])
        if len(buffer) >= MAX_STOP_REPLY:
            return None


def _windows_pipe_peer_pid(kernel32, handle) -> int | None:
    import ctypes
    pid = ctypes.c_ulong(0)
    if not kernel32.GetNamedPipeServerProcessId(handle, ctypes.byref(pid)) or pid.value <= 0:
        return None
    return int(pid.value)


def _read_windows_pipe_line(pipe, kernel32, handle, deadline: float) -> bytes | None:
    import ctypes
    buffer = bytearray()
    while True:
        available = ctypes.c_ulong(0)
        if not kernel32.PeekNamedPipe(handle, None, 0, None, ctypes.byref(available), None):
            error = ctypes.get_last_error()
            if error == _WIN_ERROR_BROKEN_PIPE:
                return None
            raise OSError(error, 'PeekNamedPipe failed')
        if available.value:
            chunk = pipe.read(min(int(available.value), MAX_STOP_REPLY - len(buffer)))
            if not chunk:
                return None
            buffer.extend(chunk)
            newline = buffer.find(b'\n')
            if newline != -1:
                return bytes(buffer[:newline])
            if len(buffer) >= MAX_STOP_REPLY:
                return None
            continue
        if time.monotonic() >= deadline:
            return None
        time.sleep(0.005)


def _write_all(pipe, payload: bytes) -> None:
    view = memoryview(payload)
    while view:
        written = pipe.write(view)
        if not written:
            raise EOFError('private pipe closed during write')
        view = view[written:]


def _open_windows_pipe(endpoint: str, process: subprocess.Popen, deadline: float):
    while True:
        if process.poll() is not None:
            return None
        try:
            return open(endpoint, 'r+b', buffering=0)
        except OSError as exc:
            if getattr(exc, 'winerror', None) == _WIN_ERROR_PIPE_BUSY and time.monotonic() < deadline:
                time.sleep(0.01)
                continue
            raise


def _stop_reply_accepted(line: bytes | None, request_id: str) -> bool:
    if not line:
        return False
    try:
        reply = json.loads(line.decode('utf-8'))
    except (UnicodeDecodeError, ValueError):
        return False
    if not isinstance(reply, dict) or reply.get('id') != request_id:
        return False
    result = reply.get('result')
    if isinstance(result, dict) and result.get('stopping') is True:
        return True
    error = reply.get('error')
    if isinstance(error, dict) and error.get('code') == 'server_closing':
        return True
    return False


def _send_verified_stop(process: subprocess.Popen, url: str, token: str, timeout: float = STOP_RPC_TIMEOUT) -> bool:
    """Ask one still-running owned server to stop after matching its kernel peer PID."""
    if process.poll() is not None:
        return False
    if not isinstance(url, str) or not url.startswith('ipc://') or not isinstance(token, str) or not token:
        return False
    endpoint = url.removeprefix('ipc://')
    if not endpoint:
        return False
    request_id = uuid.uuid4().hex
    payload = json.dumps(
        {
            'id': request_id,
            'version': 1,
            'token': token,
            'method': 'server.stop',
            'params': {'kill_sessions': True},
        },
        separators=(',', ':'),
    ).encode('utf-8') + b'\n'
    deadline = time.monotonic() + timeout
    expected_pid = process.pid
    try:
        if _is_windows():
            import ctypes, msvcrt
            pipe = _open_windows_pipe(endpoint, process, deadline)
            if pipe is None:
                return False
            try:
                handle = ctypes.c_void_p(msvcrt.get_osfhandle(pipe.fileno()))
                kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)
                kernel32.GetNamedPipeServerProcessId.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_ulong)]
                kernel32.GetNamedPipeServerProcessId.restype = ctypes.c_int
                kernel32.PeekNamedPipe.argtypes = [
                    ctypes.c_void_p,
                    ctypes.c_void_p,
                    ctypes.c_ulong,
                    ctypes.c_void_p,
                    ctypes.POINTER(ctypes.c_ulong),
                    ctypes.c_void_p,
                ]
                kernel32.PeekNamedPipe.restype = ctypes.c_int
                peer_pid = _windows_pipe_peer_pid(kernel32, handle)
                if peer_pid != expected_pid or process.poll() is not None:
                    return False
                _write_all(pipe, payload)
                line = _read_windows_pipe_line(pipe, kernel32, handle, deadline)
            finally:
                pipe.close()
        else:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return False
                connection.settimeout(remaining)
                connection.connect(endpoint)
                peer_pid = _unix_peer_pid(connection)
                if peer_pid != expected_pid or process.poll() is not None:
                    return False
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return False
                connection.settimeout(remaining)
                connection.sendall(payload)
                line = _read_unix_line(connection, deadline)
    except (OSError, EOFError, ValueError):
        return False
    return _stop_reply_accepted(line, request_id)


class PrivateServer:
    def __init__(self, env: dict[str, str], directory: pathlib.Path, shell: str | None, startup_timeout: float = 15, *, listen: str | None = None, config: pathlib.Path | None = None):
        self.config = config
        self.listen = listen
        self.startup_timeout = startup_timeout
        self.env, self.directory, self.shell = env, pathlib.Path(directory).resolve()/'session-owner', shell
        self.process = None; self.log = None; self.short = None; self.linked = False
        self._stop_target: tuple[int, str, str] | None = None
    def __enter__(self):
        if os.name == 'nt':
            # XDG_DATA_HOME isolates app state, not the installed mise tools
            # used by a real PowerShell profile. Otherwise profile activation
            # downloads another toolchain into every disposable test home.
            self.env.setdefault('MISE_DATA_DIR', os.environ.get('MISE_DATA_DIR',
                str(pathlib.Path(os.environ['LOCALAPPDATA']) / 'mise')))
        # Holder sockets sit beside the descriptor (`server.holder.<8
        # hex>.sock`), and a Unix socket path is limited to 104 bytes on macOS
        # and 108 on Linux and Windows. The product keeps that layout and
        # reports a state directory that is too deep.
        #
        # A short private path keeps holder sockets addressable while the
        # evidence directory remains available to the test.
        if len(os.fsencode(self.directory/'server.holder.00000000.sock')) >= 104:
            self.short = pathlib.Path(tempfile.mkdtemp(prefix='gft-e2e-', dir=None if os.name == 'nt' else '/tmp')).resolve()
            socket_dir = self.short/'s' if os.name == 'nt' else self.short
            if len(os.fsencode(socket_dir/'server.holder.00000000.sock')) >= 104:
                self.short.rmdir()
                raise RuntimeError(f'The temporary directory is too deep for a holder socket: {self.short}')
            self.directory.parent.mkdir(parents=True, exist_ok=True)
            if os.name == 'nt':
                # Keep the log on its final volume. Windows processes can hold
                # inherited log handles after exit, preventing a cross-drive move.
                import _winapi
                self.directory.mkdir(exist_ok=False)
                _winapi.CreateJunction(str(self.directory), str(socket_dir))
            else:
                self.directory.symlink_to(self.short, target_is_directory=True)
            self.linked = True
            self.descriptor = socket_dir/'server.json'
        else:
            self.directory.mkdir(parents=True, exist_ok=False)
            self.descriptor = self.directory/'server.json'
        explicit = os.environ.get('GRAFFITTY_TEST_SERVER')
        suffix = '.exe' if os.name == 'nt' else ''
        candidates = [pathlib.Path(explicit)] if explicit else [ROOT/'target/debug'/('gft'+suffix), ROOT/'target/release'/('gft'+suffix)]
        self.binary = next((p.resolve() for p in candidates if p.is_file()), None)
        if self.binary is None: raise RuntimeError('Build gft before running frontend E2E tests')
        self.env.setdefault("GRAFFITTY_BIN", str(self.binary))
        self.env.update(GRAFFITTY_SERVER=str(self.binary), GRAFFITTY_SERVER_DESCRIPTOR=str(self.descriptor))
        self.log = (self.directory/'server.log').open('wb')
        try:
            # The guard belongs to the Godot frontend. Inheriting it in the
            # owner also injects it into PTY programs, including Apple binaries
            # whose arm64e architecture cannot load the arm64 test library.
            owner_env = self.env.copy()
            clear_background(owner_env)
            command = [str(self.binary),"server", '--connection',str(self.descriptor),
                       '--auth-file',str(self.directory/'auth.json')]
            if self.config is not None: command += ['--config', str(self.config)]
            if self.listen is not None: command += ['--listen', self.listen]
            if self.shell is not None: command += ['--shell', self.shell]
            self.process = subprocess.Popen(command,
                env=owner_env,stdin=subprocess.DEVNULL,stdout=self.log,stderr=subprocess.STDOUT)
            deadline=time.monotonic()+self.startup_timeout
            while time.monotonic()<deadline:
                if self.process.poll() is not None: raise RuntimeError('Private E2E server exited; inspect '+str(self.directory/'server.log'))
                if self.descriptor.exists():
                    try:
                        descriptor = json.loads(self.descriptor.read_text())
                        local = descriptor.get('local') if isinstance(descriptor, dict) else None
                        pid = descriptor.get('pid') if isinstance(descriptor, dict) else None
                        local_url = local.get('url') if isinstance(local, dict) else None
                        local_token = local.get('token') if isinstance(local, dict) else None
                        if (
                            not isinstance(pid, bool)
                            and pid is not None
                            and int(pid) == self.process.pid
                            and isinstance(local_url, str)
                            and local_url
                        ):
                            if local_url.startswith('ipc://') and isinstance(local_token, str) and local_token:
                                self._stop_target = (self.process.pid, local_url, local_token)
                            self.identity = {'pid': self.process.pid, 'binary': str(self.binary), 'descriptor': str(self.descriptor)}
                            (self.directory/'owner.json').write_text(json.dumps(self.identity, indent=2)+'\n')
                            return self
                    except (OSError, ValueError, KeyError, TypeError): pass
                time.sleep(.02)
            raise RuntimeError('Private E2E session descriptor did not become ready')
        except BaseException:
            self.__exit__(None,None,None)
            raise
    def _request_graceful_stop(self) -> bool:
        if self.process is None or self.process.poll() is not None or self._stop_target is None:
            return False
        expected_pid, url, token = self._stop_target
        if self.process.pid != expected_pid:
            return False
        return _send_verified_stop(self.process, url, token, timeout=STOP_RPC_TIMEOUT)
    def __exit__(self, *_):
        # Popen retains the actual owned child handle, avoiding PID-reuse and
        # descriptor-discovery races. Never stop a server found in ambient state.
        if self.process is not None:
            if self.process.poll() is None:
                if self._request_graceful_stop():
                    try:
                        self.process.wait(timeout=STOP_WAIT_TIMEOUT)
                    except subprocess.TimeoutExpired:
                        pass
                if self.process.poll() is None:
                    if _is_windows():
                        # TerminateProcess on only the server skips PTY teardown
                        # and leaves its shells/providers holding the private home.
                        subprocess.run(['taskkill.exe', '/PID', str(self.process.pid), '/T', '/F'],
                                       capture_output=True, timeout=15)
                        wait_timeout = KILL_WAIT_TIMEOUT
                    else:
                        self.process.terminate()
                        wait_timeout = TERMINATE_WAIT_TIMEOUT
                    try:
                        self.process.wait(timeout=wait_timeout)
                    except subprocess.TimeoutExpired:
                        self.process.kill()
                        self.process.wait(timeout=KILL_WAIT_TIMEOUT)
            (self.directory/'cleanup.json').write_text(json.dumps({'owned_pid':self.process.pid,
                'exit_code':self.process.returncode,'stopped':True},indent=2)+'\n')
        if self.log is not None:self.log.close()
        if self.short is not None and self.linked:
            if os.name == 'nt':
                self.descriptor.parent.rmdir()  # Remove only the junction.
                self.short.rmdir()
            else:
                self.directory.unlink()
                shutil.move(str(self.short), str(self.directory))
