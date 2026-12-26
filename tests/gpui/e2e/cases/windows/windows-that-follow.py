"""Windows that belong to another one: a floating panel hides, stays above and
resizes, and a dragged tab's window follows the pointer. Escape undoes both.
The hidden desktop has no pointer, so the app reads the case's own.
Not covered: a real mouse, the taskbar, and how the windows look on a screen."""
import ctypes
from contextlib import contextmanager
from ctypes import wintypes as w

from _windows import STILL, done, frame, server, user, window

SETUP = {"client": STILL, "shell": None, "server_config": server("pwsh.exe")}
user.GetWindow.restype = w.HWND
user.GetWindowLongPtrW.restype = ctypes.c_ssize_t


@contextmanager
def resizes(t):
    """The windows that Windows started to move or resize since."""
    found, message = [], w.MSG()

    @ctypes.WINFUNCTYPE(None, w.HANDLE, w.DWORD, w.HWND, w.LONG, w.LONG, w.DWORD, w.DWORD)
    def each(_hook, _event, handle, *_):
        found.append(handle)
    user.SetWinEventHook.restype = w.HANDLE
    user.SetWinEventHook.argtypes = [w.DWORD, w.DWORD, w.HMODULE, type(each), w.DWORD, w.DWORD, w.DWORD]
    hook = done(user.SetWinEventHook(0xA, 0xA, None, each, t.process.pid, 0, 0))  # EVENT_SYSTEM_MOVESIZESTART

    def so_far():
        while user.PeekMessageW(ctypes.byref(message), None, 0, 0, 1):
            user.DispatchMessageW(ctypes.byref(message))
        return found
    try:
        yield so_far
    finally:
        user.UnhookWinEvent.argtypes = [w.HANDLE]
        user.UnhookWinEvent(hook)


def other(t, main):
    """The app's window that is not `main`, shown or not."""
    found, name = [], ctypes.create_unicode_buffer(256)

    @ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    def each(handle, _):
        pid = w.DWORD()
        user.GetWindowThreadProcessId(w.HWND(handle), ctypes.byref(pid))
        user.GetClassNameW(w.HWND(handle), name, 256)
        if pid.value == t.process.pid and name.value == "Zed::Window" and handle != main.value:
            found.append(w.HWND(handle))
        return True
    user.EnumDesktopWindows(None, each, 0)
    return found[0] if found else None


def play(t):
    main, hwnd = t.windows()[0]["id"], window(t)
    area = lambda: t.state()["area"]
    # Its own flag: IsWindowVisible asks the hidden desktop too.
    visible = lambda handle: bool(user.GetWindowLongPtrW(handle, -16) & 0x10000000)
    seen = lambda handle: visible(handle) and not user.IsIconic(handle)

    t.say("Drag a panel out of its dock")
    t.action("ResourceMonitor")
    t.wait(lambda: t.has("dock-title-3"), "It opens in a dock")
    t.settle()
    x, y, wide, high = area()
    t.move(t.find("dock-title-3").at(.3))
    t.press()
    t.move((x + wide * .4, y + high * .4), seconds=.8)
    t.wait(lambda: len(t.windows()) == 2, "It comes along in a window of its own")
    t.release()
    t.settle()
    panel = other(t, hwnd)
    t.need(panel and seen(panel), "Windows shows that window")
    t.check(user.GetWindow(panel, 4) == hwnd.value, "It belongs to the main window, so it stays above it")
    t.check(not user.GetWindowLongPtrW(panel, -20) & 0x40000, "It asks for no taskbar button")

    t.say("Hide the panels, then show them")
    t.window = main
    before = frame(panel)
    t.action("ToggleSidePanels")
    t.wait(lambda: not visible(panel), "The window hides")
    t.check(not user.IsIconic(panel), "It is not minimized")
    t.action("ToggleSidePanels")
    t.wait(lambda: seen(panel), "It comes back")
    t.check(frame(panel) == before, "Where it was")

    t.say("Drag its title and press Escape")
    t.window = next(n["id"] for n in t.windows() if n["id"] != main)
    t.move(40, 12)
    t.press()
    t.move(60, 20, seconds=.2)  # The panel notices the drag; then it reads the desktop's pointer.
    t.window = main
    t.move((x + wide * .3, y + high * .7), seconds=.6)
    t.wait(lambda: frame(panel)[:2] != before[:2], "It follows the pointer")
    t.window = next(n["id"] for n in t.windows() if n["id"] != main)
    t.keys("escape")
    t.wait(lambda: frame(panel) == before, "It goes back to where the drag began")
    t.release()

    t.say("Press its bottom right corner")
    box, scale = w.RECT(), user.GetDpiForWindow(panel) / 96
    user.GetClientRect(panel, ctypes.byref(box))
    t.move(box.right / scale - 1.5, box.bottom / scale - 1.5)
    with resizes(t) as started:
        t.press()
        t.wait(lambda: panel.value in started(), "Windows starts to resize it")
    # The system reads the real mouse from here. End it as a release does.
    user.PostMessageW(panel, 0x202, 0, 0)
    t.release()

    t.say("Drag a tab out and press Escape, then drag it out for good")
    t.window = main
    t.action("ResourceMonitor")
    t.wait(lambda: len(t.windows()) == 1, "The panel closes")
    t.action("NewTab")
    t.wait(lambda: len(t.order()) == 2 and t.state()["ready"], "A second tab opens", 20)
    t.settle()
    order = t.order()
    desks = lambda: [n for n in t.windows() if n["desktop"]]
    for keep in (False, True):
        t.move(t.find(f"tab-{order[0]}").at(.3))
        t.press()
        t.move((x + wide * .4, y + high * .5), seconds=1)
        t.wait(lambda: len(desks()) == 2, "A window with the tab opens")
        handle = lambda: next(n["bounds"] for n in desks() if n["id"] != main)
        first = handle()
        t.move((x + wide * .6, y + high * .6), seconds=.5)
        t.wait(lambda: handle()[0] > first[0] + 40 and handle()[1] > first[1] + 10, "It follows the pointer")
        t.shot("kept" if keep else "carried")
        if keep:
            t.release()
            t.wait(lambda: t.order() == order[1:], "The tab leaves the first window", 15)
            t.check(len(desks()) == 2, "The window that followed keeps it")
        else:
            t.keys("escape")
            t.wait(lambda: len(desks()) == 1, "Escape closes that window")
            t.release()
            t.settle()
            t.check(t.order() == order, "The tab is back in its place")
