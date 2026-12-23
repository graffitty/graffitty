"""Windows only: run a case where no screen shows it.

A case gets a window station of its own. Windows never shows one, and gives it
its own clipboard, so nothing the case starts can open a window on the desktop,
take the focus or read the person's clipboard. A job ends everything it started
when the case ends, however it ends."""
import ctypes
from ctypes import wintypes as w
import os
import subprocess
import sys

kernel = ctypes.WinDLL("kernel32", use_last_error=True)
user = ctypes.WinDLL("user32", use_last_error=True)
advapi = ctypes.WinDLL("advapi32", use_last_error=True)
ALL_ACCESS = 0x10000000  # GENERIC_ALL
STATION = "graffitty-e2e-"
kernel.CreateJobObjectW.restype = kernel.GetCurrentProcess.restype = w.HANDLE
kernel.CreateJobObjectW.argtypes = [w.LPVOID, w.LPCWSTR]
kernel.SetInformationJobObject.argtypes = [w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD]
kernel.AssignProcessToJobObject.argtypes = [w.HANDLE, w.HANDLE]
kernel.WaitForSingleObject.argtypes = [w.HANDLE, w.DWORD]
kernel.GetExitCodeProcess.argtypes = [w.HANDLE, w.LPDWORD]
user.GetProcessWindowStation.restype = user.CreateWindowStationW.restype = user.CreateDesktopW.restype = w.HANDLE
user.CreateWindowStationW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID]
user.CreateDesktopW.argtypes = [w.LPCWSTR, w.LPVOID, w.LPVOID, w.DWORD, w.DWORD, w.LPVOID]
user.SetProcessWindowStation.argtypes = [w.HANDLE]
user.GetUserObjectInformationW.argtypes = [w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD, w.LPDWORD]


def done(value):
    if not value:
        raise ctypes.WinError(ctypes.get_last_error())
    return value


def end_together():
    """Everything started from now on ends with this process."""
    limits = (ctypes.c_ulonglong * 18)()  # JOBOBJECT_EXTENDED_LIMIT_INFORMATION
    limits[2] = 0x2000  # LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    job = done(kernel.CreateJobObjectW(None, None))  # Never closed: the process's end does it.
    done(kernel.SetInformationJobObject(job, 9, limits, ctypes.sizeof(limits)))
    done(kernel.AssignProcessToJobObject(job, kernel.GetCurrentProcess()))


class Security(ctypes.Structure):  # SECURITY_ATTRIBUTES
    _fields_ = [("size", w.DWORD), ("descriptor", w.LPVOID), ("inherit", w.BOOL)]


class StartupInfo(ctypes.Structure):
    _fields_ = [("cb", w.DWORD), *((n, w.LPWSTR) for n in ("reserved", "desktop", "title")),
                *((n, w.DWORD) for n in ("x", "y", "cx", "cy", "columns", "rows", "fill", "flags")), ("show", w.WORD),
                ("reserved2", w.WORD), ("reserved3", w.LPVOID), ("stdin", w.HANDLE), ("stdout", w.HANDLE), ("stderr", w.HANDLE)]


class ProcessInfo(ctypes.Structure):
    _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]


def hidden():
    """Whether this process runs on a case's window station."""
    station, name, flags = user.GetProcessWindowStation(), ctypes.create_unicode_buffer(256), (w.DWORD * 3)()
    done(user.GetUserObjectInformationW(station, 2, name, ctypes.sizeof(name), None))
    done(user.GetUserObjectInformationW(station, 1, flags, ctypes.sizeof(flags), None))  # USEROBJECTFLAGS
    if name.value.startswith(STATION) and flags[2] & 1:  # WSF_VISIBLE
        sys.exit("The case's window station is visible")
    return name.value.startswith(STATION)


def elevated():
    return bool(ctypes.windll.shell32.IsUserAnAdmin())


def run_hidden(command, normal_user):
    """Run a command on a window station of its own, and return its exit code.
    Only a command started there passes it on to everything it starts."""
    end_together()
    # Chromium's sandboxed processes have fewer rights than this person: some are
    # only Everyone or an app package, at the lowest integrity level.
    security, descriptor = Security(ctypes.sizeof(Security)), w.LPVOID()
    advapi.ConvertStringSecurityDescriptorToSecurityDescriptorW.argtypes = [w.LPCWSTR, w.DWORD, ctypes.POINTER(w.LPVOID), w.LPVOID]
    done(advapi.ConvertStringSecurityDescriptorToSecurityDescriptorW("D:(A;;GA;;;WD)(A;;GA;;;RC)(A;;GA;;;AC)(A;;GA;;;S-1-15-2-2)S:(ML;;NW;;;S-1-16-0)", 1, ctypes.byref(descriptor), None))
    security.descriptor = descriptor
    before, name = user.GetProcessWindowStation(), f"{STATION}{os.getpid()}"
    station = user.CreateWindowStationW(name, 0, ALL_ACCESS, ctypes.byref(security))
    if not station:
        sys.exit("The cases need a login with administrator rights: only those may name a window station")
    done(user.SetProcessWindowStation(station))
    done(user.CreateDesktopW("Default", None, None, 0, ALL_ACCESS, ctypes.byref(security)))
    done(user.SetProcessWindowStation(before))

    start, process = StartupInfo(), ProcessInfo()
    start.cb, start.flags, start.desktop = ctypes.sizeof(start), 0x100, f"{name}\\Default"  # STARTF_USESTDHANDLES
    import msvcrt
    for stream in ("stdout", "stderr"):
        getattr(sys, stream).flush()
        handle = msvcrt.get_osfhandle(getattr(sys, stream).fileno())
        os.set_handle_inheritable(handle, True)
        setattr(start, stream, handle)
    advapi.CreateProcessAsUserW.argtypes = [w.HANDLE, w.LPCWSTR, w.LPWSTR, w.LPVOID, w.LPVOID, w.BOOL, w.DWORD, w.LPVOID,
                                            w.LPCWSTR, w.LPVOID, w.LPVOID]
    kernel.CreateProcessW.argtypes = advapi.CreateProcessAsUserW.argtypes[1:]
    line = ctypes.create_unicode_buffer(subprocess.list2cmdline(command))
    options = (None, line, None, None, True, 0, None, None, ctypes.byref(start), ctypes.byref(process))
    if normal_user and elevated():
        done(advapi.CreateProcessAsUserW(normal_token(), *options))
    else:
        done(kernel.CreateProcessW(*options))
    kernel.WaitForSingleObject(process.process, 0xffffffff)
    code = w.DWORD()
    done(kernel.GetExitCodeProcess(process.process, ctypes.byref(code)))
    return code.value


def normal_token():
    """This login's rights minus the administrator's, as `runas /trustlevel:0x20000` makes them."""
    level, token = w.HANDLE(), w.HANDLE()
    advapi.SaferCreateLevel.argtypes = [w.DWORD, w.DWORD, w.DWORD, ctypes.POINTER(w.HANDLE), w.LPVOID]
    advapi.SaferComputeTokenFromLevel.argtypes = [w.HANDLE, w.HANDLE, ctypes.POINTER(w.HANDLE), w.DWORD, w.LPVOID]
    advapi.SetTokenInformation.argtypes = [w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD]
    advapi.ConvertStringSidToSidW.argtypes = [w.LPCWSTR, ctypes.POINTER(w.LPVOID)]
    advapi.GetLengthSid.argtypes = [w.LPVOID]
    done(advapi.SaferCreateLevel(2, 0x20000, 1, ctypes.byref(level), None))  # The user's scope, SAFER_LEVELID_NORMALUSER
    done(advapi.SaferComputeTokenFromLevel(level, None, ctypes.byref(token), 0, None))

    class Label(ctypes.Structure):  # TOKEN_MANDATORY_LABEL
        _fields_ = [("sid", w.LPVOID), ("attributes", w.DWORD)]
    label, sid = Label(None, 0x20), w.LPVOID()  # SE_GROUP_INTEGRITY
    done(advapi.ConvertStringSidToSidW("S-1-16-8192", ctypes.byref(sid)))  # Medium, like a normal login
    label.sid = sid
    done(advapi.SetTokenInformation(token, 25, ctypes.byref(label), ctypes.sizeof(label) + advapi.GetLengthSid(sid)))
    return token
