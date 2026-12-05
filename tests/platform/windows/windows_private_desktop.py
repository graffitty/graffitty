"""Run an owned child on a private Windows window station (separate clipboard)."""
import ctypes as c
from ctypes import wintypes as w
import msvcrt
import os
from pathlib import Path
import re
import subprocess
import uuid


class STARTUPINFO(c.Structure):
    _fields_ = [('cb', w.DWORD), ('lpReserved', w.LPWSTR), ('lpDesktop', w.LPWSTR),
                ('lpTitle', w.LPWSTR), ('dwX', w.DWORD), ('dwY', w.DWORD),
                ('dwXSize', w.DWORD), ('dwYSize', w.DWORD), ('dwXCountChars', w.DWORD),
                ('dwYCountChars', w.DWORD), ('dwFillAttribute', w.DWORD), ('dwFlags', w.DWORD),
                ('wShowWindow', w.WORD), ('cbReserved2', w.WORD), ('lpReserved2', c.POINTER(c.c_byte)),
                ('hStdInput', w.HANDLE), ('hStdOutput', w.HANDLE), ('hStdError', w.HANDLE)]


class PROCESS_INFORMATION(c.Structure):
    _fields_ = [('hProcess', w.HANDLE), ('hThread', w.HANDLE), ('dwProcessId', w.DWORD), ('dwThreadId', w.DWORD)]


def create_station(user):
    name = 'GraffittyPrivate-' + uuid.uuid4().hex
    user.CreateWindowStationW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID]
    user.CreateWindowStationW.restype = w.HANDLE
    station = user.CreateWindowStationW(name, 1, 0xf037f, None)  # CWF_CREATE_ONLY
    if not station:
        code = c.get_last_error()
        if code == 5:
            raise PermissionError("Creating a named private window station requires elevation. "
                                  "Run windows_private_desktop.py in an elevated console and use "
                                  "its GRAFFITTY_TEST_WINDOW_STATION in the normal test shell.")
        raise c.WinError(code)
    return name, station


def run(command, *, env, cwd, log: Path, timeout=90):
    """No fallback to the interactive station; isolation failure aborts the run."""
    if os.name != 'nt':
        raise RuntimeError('Private Windows desktop required')
    user = c.WinDLL('user32', use_last_error=True)
    kernel = c.WinDLL('kernel32', use_last_error=True)
    user.GetProcessWindowStation.restype = w.HANDLE
    user.OpenWindowStationW.argtypes = [w.LPCWSTR, w.BOOL, w.DWORD]
    user.OpenWindowStationW.restype = w.HANDLE
    user.SetProcessWindowStation.argtypes = [w.HANDLE]
    user.CreateDesktopW.argtypes = [w.LPCWSTR, w.LPCWSTR, w.LPVOID, w.DWORD, w.DWORD, w.LPVOID]
    user.CreateDesktopW.restype = w.HANDLE
    user.CloseDesktop.argtypes = [w.HANDLE]
    user.CloseWindowStation.argtypes = [w.HANDLE]
    kernel.CreateProcessW.argtypes = [w.LPCWSTR, w.LPWSTR, w.LPVOID, w.LPVOID, w.BOOL,
                                     w.DWORD, w.LPVOID, w.LPCWSTR, c.POINTER(STARTUPINFO), c.POINTER(PROCESS_INFORMATION)]
    kernel.CloseHandle.argtypes = [w.HANDLE]
    kernel.WaitForSingleObject.argtypes = [w.HANDLE, w.DWORD]
    kernel.GetExitCodeProcess.argtypes = [w.HANDLE, c.POINTER(w.DWORD)]
    kernel.TerminateProcess.argtypes = [w.HANDLE, w.UINT]

    def checked(result, operation='Windows API'):
        if not result:
            raise OSError(f'{operation}: {c.WinError(c.get_last_error())}')
        return result

    original = checked(user.GetProcessWindowStation(), 'GetProcessWindowStation')
    name = os.environ.get('GRAFFITTY_TEST_WINDOW_STATION')
    if name:
        if not re.fullmatch(r'GraffittyPrivate-[0-9a-f]{32}', name):
            raise ValueError('Expected the private station name from windows_private_desktop.py')
        station = checked(user.OpenWindowStationW(name, False, 0x37f), 'OpenWindowStationW')
    else:
        name, station = create_station(user)
    desktop_name = 'Fixture-' + uuid.uuid4().hex
    desktop = None
    process = PROCESS_INFORMATION()
    try:
        checked(user.SetProcessWindowStation(station), 'SetProcessWindowStation(private)')
        try:
            desktop = checked(user.CreateDesktopW(desktop_name, None, None, 0, 0xf01ff, None), 'CreateDesktopW')
        finally:
            checked(user.SetProcessWindowStation(original), 'SetProcessWindowStation(restore)')
        with open(log, 'wb') as output, open(os.devnull, 'rb') as stdin:
            for stream in (output, stdin):
                os.set_inheritable(stream.fileno(), True)
            startup = STARTUPINFO()
            startup.cb = c.sizeof(startup)
            startup.lpDesktop = name + '\\' + desktop_name
            startup.dwFlags = 0x100 | 1
            startup.wShowWindow = 0
            startup.hStdInput = msvcrt.get_osfhandle(stdin.fileno())
            startup.hStdOutput = startup.hStdError = msvcrt.get_osfhandle(output.fileno())
            environment = c.create_unicode_buffer('\0'.join(f'{key}={value}' for key, value in sorted(env.items())) + '\0\0')
            argv = c.create_unicode_buffer(subprocess.list2cmdline([str(part) for part in command]))
            checked(kernel.CreateProcessW(None, argv, None, None, True, 0x400,
                                           environment, str(cwd), c.byref(startup), c.byref(process)), 'CreateProcessW(private desktop)')
            wait = kernel.WaitForSingleObject(process.hProcess, int(timeout * 1000))
            if wait == 258:
                kernel.TerminateProcess(process.hProcess, 1)
                kernel.WaitForSingleObject(process.hProcess, 5000)
                raise subprocess.TimeoutExpired(command, timeout)
            if wait != 0:
                raise c.WinError(c.get_last_error())
            code = w.DWORD()
            checked(kernel.GetExitCodeProcess(process.hProcess, c.byref(code)))
            return {'exit_code': code.value, 'pid': process.dwProcessId,
                    'window_station': name, 'desktop': desktop_name, 'private_clipboard': True,
                    'elevated': bool(c.WinDLL('shell32').IsUserAnAdmin())}
    finally:
        for handle in (process.hThread, process.hProcess):
            if handle:
                kernel.CloseHandle(handle)
        if desktop:
            user.CloseDesktop(desktop)
        user.CloseWindowStation(station)


if __name__ == '__main__':
    user = c.WinDLL('user32', use_last_error=True)
    user.CloseWindowStation.argtypes = [w.HANDLE]
    name, station = create_station(user)
    try:
        print(f"$env:GRAFFITTY_TEST_WINDOW_STATION = '{name}'", flush=True)
        input("Run one test suite in a normal PowerShell with that variable. Press Enter after it finishes. ")
    finally:
        user.CloseWindowStation(station)
