"""What the Windows cases share: PowerShell in a pane, the server's named pipe,
loaded DLLs, and the window messages Windows itself would send."""
import ctypes
from ctypes import wintypes as w
from contextlib import contextmanager
import json
import os
import shutil
from pathlib import Path

from harness import Test

VERSIONS = {"powershell.exe": "5.1.", "pwsh.exe": "7."}
STILL = '[effects]\nprofile = "off"\n'
kernel = ctypes.WinDLL("kernel32", use_last_error=True)
user = ctypes.WinDLL("user32", use_last_error=True)


def done(value):
    if not value:
        raise ctypes.WinError(ctypes.get_last_error())
    return value


def config(integration=True):
    return f"[terminal]\nshell_integration = {str(integration).lower()}\n"


def server(shell, integration=True):
    """A server whose panes run `shell`, without the PC owner's profile."""
    return f'[terminal]\nshell = ["{shell}", "-NoLogo", "-NoProfile"]\nshell_integration = {str(integration).lower()}\n'


def program(t, name):
    """A program's full path. The panes' PATH is read again for the private
    home, where programs of this person's own are missing."""
    path = shutil.which(name)
    t.need(path, f"{name} is installed")
    return path


def quote(value):
    """A PowerShell literal."""
    return "'" + str(value).replace("'", "''") + "'"


def shows(t, text, message, pane=None, seconds=20, quiet=False):
    """Wait for terminal text, also where it wrapped."""
    pane = pane or t.state()["pane"]
    whole = lambda: t.text(pane, scrollback=True).replace("\n", "")
    return t.wait(lambda: text in whole(), message, seconds, quiet)


@contextmanager
def another(t, name, **setup):
    """A second private app and server. Its checks count for this case."""
    other = Test(f"{t.name}: {name}", t.folder / name, False, **setup)
    other.checks, other.allowed, other.note = t.checks, t.allowed, t.note
    with other:
        yield other


class Pipe:
    """Requests to the server from a pane's own shell, over its named pipe."""
    def __init__(self, t):
        self.t, self.env = t, {}

    def rpc(self, pane, method, params=None):
        if pane not in self.env:
            path = self.t.home / f"env-{pane}"
            self.t.type_into(pane, f"gci env:GRAFFITTY_* | % {{ $_.Name + '=' + $_.Value }} | Set-Content -Encoding utf8 '{path}.new'; mv '{path}.new' '{path}'; clear")
            self.t.wait(path.is_file, "The shell lists its environment", 20, quiet=True)
            self.env[pane] = dict(line.split("=", 1) for line in path.read_text("utf-8-sig").splitlines())
        env = self.env[pane]
        def connect():
            try:
                return open(env["GRAFFITTY_SOCKET"].removeprefix("ipc://"), "r+b", buffering=0)
            except OSError:  # Another client is just connecting.
                return None
        with self.t.wait(connect, "The server takes a request", quiet=True) as pipe:
            pipe.write(json.dumps({"id": "e2e", "version": 1, "token": env["GRAFFITTY_TOKEN"], "method": method, "params": params or {}}).encode() + b"\n")
            line = b""
            while not line.endswith(b"\n"):
                line += pipe.read(65536)
        return json.loads(line)

    def ask(self, pane, method, params=None):
        reply = self.rpc(pane, method, params)
        self.t.need("error" not in reply, f"{method} succeeds" + (f" ({reply['error']})" if "error" in reply else ""))
        return reply["result"]


# --- processes ------------------------------------------------------------

class Entry(ctypes.Structure):  # PROCESSENTRY32W
    _fields_ = [("size", w.DWORD), ("usage", w.DWORD), ("pid", w.DWORD), ("heap", ctypes.c_size_t), ("module", w.DWORD),
                ("threads", w.DWORD), ("parent", w.DWORD), ("priority", w.LONG), ("flags", w.DWORD), ("name", w.WCHAR * 260)]


def processes():
    """Every process: its number, its parent's and its program."""
    kernel.CreateToolhelp32Snapshot.restype = w.HANDLE
    kernel.Process32FirstW.argtypes = kernel.Process32NextW.argtypes = [w.HANDLE, ctypes.POINTER(Entry)]
    kernel.CloseHandle.argtypes = [w.HANDLE]
    snapshot, entry, found = kernel.CreateToolhelp32Snapshot(2, 0), Entry(ctypes.sizeof(Entry)), []
    more = kernel.Process32FirstW(snapshot, ctypes.byref(entry))
    while more:
        found.append((entry.pid, entry.parent, entry.name.lower()))
        more = kernel.Process32NextW(snapshot, ctypes.byref(entry))
    kernel.CloseHandle(snapshot)
    return found


def loaded(pid, dll):
    """Where a process loaded a DLL from, or None."""
    kernel.OpenProcess.restype = w.HANDLE
    kernel.OpenProcess.argtypes = [w.DWORD, w.BOOL, w.DWORD]
    kernel.K32EnumProcessModulesEx.argtypes = [w.HANDLE, w.LPVOID, w.DWORD, w.LPDWORD, w.DWORD]
    kernel.K32GetModuleFileNameExW.argtypes = [w.HANDLE, w.HMODULE, w.LPWSTR, w.DWORD]
    kernel.CloseHandle.argtypes = [w.HANDLE]
    process = done(kernel.OpenProcess(0x410, False, pid))
    try:
        modules, needed, path = (w.HMODULE * 1024)(), w.DWORD(), ctypes.create_unicode_buffer(32768)
        done(kernel.K32EnumProcessModulesEx(process, modules, ctypes.sizeof(modules), ctypes.byref(needed), 3))
        for module in modules[:needed.value // ctypes.sizeof(w.HMODULE)]:
            kernel.K32GetModuleFileNameExW(process, module, path, len(path))
            if Path(path.value).name.lower() == dll:
                return Path(path.value)
    finally:
        kernel.CloseHandle(process)


def file_version(path):
    version = ctypes.WinDLL("version")
    version.GetFileVersionInfoSizeW.argtypes = [w.LPCWSTR, w.LPVOID]
    version.GetFileVersionInfoW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID]
    version.VerQueryValueW.argtypes = [w.LPVOID, w.LPCWSTR, ctypes.POINTER(w.LPVOID), ctypes.POINTER(w.UINT)]
    data = ctypes.create_string_buffer(version.GetFileVersionInfoSizeW(str(path), None))
    fixed, length = w.LPVOID(), w.UINT()
    version.GetFileVersionInfoW(str(path), 0, len(data), data)
    done(version.VerQueryValueW(data, "\\", ctypes.byref(fixed), ctypes.byref(length)))
    words = ctypes.cast(fixed, ctypes.POINTER(w.DWORD))
    return words[2] >> 16, words[2] & 0xffff


def check_conpty(t):
    """The private server's shells run in the ConPTY that Graffitty ships, not in Windows' own."""
    ancestors, pid = [], t.pid(t.state()["pane"])
    parents = {p: (parent, name) for p, parent, name in processes()}
    while pid in parents and len(ancestors) < 8:
        ancestors.append((pid, parents[pid][1]))
        pid = parents[pid][0]
    holder = next((p for p, name in ancestors if name == "gft.exe"), None)
    t.need(holder, f"A Graffitty process holds the shell ({', '.join(name for _, name in ancestors)})")
    dll = loaded(holder, "conpty.dll")
    from harness import GFT
    t.check(dll and dll.parent == GFT.parent.resolve(), f"It loaded the conpty.dll beside gft.exe ({dll and dll.name})")
    t.check(dll and file_version(dll) == (1, 25), f"ConPTY is version 1.25 ({dll and file_version(dll)})")
    consoles = [p for p, parent, name in processes() if parent == holder and name == "openconsole.exe"]
    t.check(consoles, "Its OpenConsole.exe runs the console")


# --- the app's window, as Windows sees it ---------------------------------

def window(t):
    """The app's main window. This process shares its hidden desktop."""
    found, name = [], ctypes.create_unicode_buffer(256)

    @ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def each(handle, _):
        pid = w.DWORD()
        user.GetWindowThreadProcessId(w.HWND(handle), ctypes.byref(pid))
        user.GetClassNameW(w.HWND(handle), name, 256)
        if pid.value == t.process.pid and name.value == "Zed::Window":
            box = frame(handle)
            found.append((box[2] * box[3], handle))
        return True
    user.EnumDesktopWindows(None, each, 0)
    t.need(found, "The app has a window on the hidden desktop")
    return w.HWND(max(found)[1])


def frame(handle):
    box = w.RECT()
    user.GetWindowRect(w.HWND(handle) if isinstance(handle, int) else handle, ctypes.byref(box))
    return box.left, box.top, box.right - box.left, box.bottom - box.top


def command(handle, name):
    """A window command, as the title bar's menu sends it."""
    codes = {"maximize": 0xF030, "restore": 0xF120, "minimize": 0xF020}
    done(user.PostMessageW(handle, 0x112, codes[name], 0))


def move(handle, x, y, width=None, height=None):
    keep_size = 1 if width is None else 0
    done(user.SetWindowPos(handle, None, x, y, width or 0, height or 0, keep_size | 0x4 | 0x10 | 0x4000))


def set_scale(t, handle, scale):
    """Tell the app that its display now scales by `scale`, as Windows does when
    a window reaches such a display: WM_DPICHANGED with a window that much larger."""
    x, y, width, height = frame(handle)
    grow = scale / t.state()["scale"]
    box = w.RECT(x, y, x + round(width * grow), y + round(height * grow))
    user.SendMessageW.argtypes = [w.HWND, w.UINT, ctypes.c_size_t, w.LPVOID]
    dpi = round(96 * scale)
    # Windows itself carries the frame over to the app.
    user.SendMessageW(handle, 0x2E0, dpi | dpi << 16, ctypes.byref(box))
    t.wait(lambda: abs(t.state()["scale"] - scale) < .01, f"The app draws at {scale:.0%}")
    t.settle()


def cell(t, pane, column, row):
    """Where a cell's position is in the window; fractions are inside it."""
    left, top, _, _ = t.find(f"terminal-surface-{pane}").bounds
    state = t.state()
    size, scale = state["metadata"][str(pane)]["font_metrics"], state["view"]["scale"]
    return left + column * size["width"] * scale, top + row * size["height"] * scale
