"""Real Win32 hit tests and native frame actions against production `graffitty-gpui.exe`.

Mirrors `frontends/godot/project/tests/windows_window_frame_smoke.gd` +
`tests/platform/windows/test_windows_window_frame.py` on an interactive Windows
desktop against GPUI's native Windows frame (`frontends/gpui/src/window_frame.rs`
and `fork/gpui-windows/src/events.rs`). Intentional differences from Godot:
- GPUI reserves a logical 3 × 46 pt = 138 pt caption-button band on the right
  rather than querying DWM's physical caption-button bounds.
- GPUI does not open a separate native detached tab-drag preview window on
  Windows (`tab_preview::NATIVE = cfg!(target_os = "macos")`).

Run on an interactive Windows desktop (not Session 0 / SSH service):
    GRAFFITTY_TEST_SERVER=... GRAFFITTY_TEST_GPUI=... python tests/platform/windows/test_windows_gpui_frame.py
"""
from __future__ import annotations

import ctypes
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from ctypes import wintypes as w
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [
    str(ROOT / "tests/gpui"),
    str(ROOT / "tests/support"),
]

from e2e_server import PrivateServer
from windows_smoke import (
    build_isolated_env,
    kill_owned_pid_tree,
    prepare_short_temp_dir,
    require_interactive_windows_session,
    resolve_binary,
    scrub_token_files,
)

WM_NCHITTEST = 0x0084
WM_NCLBUTTONDBLCLK = 0x00A3
WM_SYSCOMMAND = 0x0112
SC_MINIMIZE = 0xF020
SC_RESTORE = 0xF120
SC_CLOSE = 0xF060

HTCLIENT = 1
HTCAPTION = 2
HTMINBUTTON = 8
HTMAXBUTTON = 9
HTTOP = 12
HTCLOSE = 20

DWMWA_WINDOW_CORNER_PREFERENCE = 33
DWMWCP_ROUND = 2
WINDOWS_BUTTON_PT = 46.0


class _WaitTimeout(AssertionError):
    pass


def _wait(check, timeout: float = 20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise _WaitTimeout("Timed out waiting for Windows GPUI frame state")


def _find_top_level_hwnd(user, pid: int) -> int | None:
    found: list[int] = []
    enum_proc = ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)

    def callback(hwnd, _lparam):
        if not user.IsWindowVisible(hwnd):
            return True
        owner_pid = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, ctypes.byref(owner_pid))
        if owner_pid.value == pid:
            rect = w.RECT()
            if user.GetWindowRect(hwnd, ctypes.byref(rect)) and (rect.right - rect.left) >= 200 and (rect.bottom - rect.top) >= 150:
                found.append(int(hwnd))
                return False
        return True

    user.EnumWindows(enum_proc(callback), 0)
    return found[0] if found else None


@unittest.skipUnless(os.name == "nt", "Windows GPUI native window frame")
class WindowsGpuiFrameTests(unittest.TestCase):
    def _launch(self, run_dir: Path, ui_scale: float | None = None):
        require_interactive_windows_session()
        server_bin = resolve_binary(None, "GRAFFITTY_TEST_SERVER", "server (gft.exe)")
        gpui_bin = resolve_binary(None, "GRAFFITTY_TEST_GPUI", "GPUI (graffitty-gpui.exe)")
        temp_dir, short_ctx = prepare_short_temp_dir(run_dir)
        owner: PrivateServer | None = None
        owner_entered = False
        log_file = None
        try:
            env = build_isolated_env(run_dir, temp_dir, server_bin, gpui_bin)
            if ui_scale is not None:
                config_dir = Path(env["XDG_CONFIG_HOME"]) / "graffitty"
                config_dir.mkdir(parents=True, exist_ok=True)
                (config_dir / "client.toml").write_text(
                    f"[window]\nui_scale = {ui_scale}\n",
                    encoding="utf-8",
                )
            owner = PrivateServer(env, run_dir, "cmd.exe")
            owner.__enter__()
            owner_entered = True
            log_path = run_dir / "gpui.log"
            log_file = log_path.open("wb")
            proc = subprocess.Popen(
                [str(gpui_bin), "--no-plugin", "--log-file", str(run_dir / "gpui-app.log")],
                env=env,
                cwd=str(run_dir),
                stdin=subprocess.DEVNULL,
                stdout=log_file,
                stderr=subprocess.STDOUT,
                creationflags=getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0),
            )
        except BaseException:
            if log_file is not None:
                log_file.close()
            if owner_entered and owner is not None:
                owner.__exit__(None, None, None)
            scrub_token_files(run_dir)
            scrub_token_files(temp_dir)
            if short_ctx is not None:
                short_ctx.cleanup()
            raise

        def cleanup():
            if proc.poll() is None:
                kill_owned_pid_tree(proc.pid)
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)
            log_file.close()
            owner.__exit__(None, None, None)
            scrub_token_files(run_dir)
            scrub_token_files(temp_dir)
            if short_ctx is not None:
                short_ctx.cleanup()

        return proc, cleanup

    def _win32(self):
        user = ctypes.WinDLL("user32", use_last_error=True)
        dwm = ctypes.WinDLL("dwmapi")
        user.SendMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
        user.SendMessageW.restype = ctypes.c_ssize_t
        user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
        user.GetClientRect.argtypes = [w.HWND, ctypes.POINTER(w.RECT)]
        user.GetWindowRect.argtypes = [w.HWND, ctypes.POINTER(w.RECT)]
        user.ClientToScreen.argtypes = [w.HWND, ctypes.POINTER(w.POINT)]
        user.IsZoomed.argtypes = [w.HWND]
        user.IsIconic.argtypes = [w.HWND]
        user.IsWindowVisible.argtypes = [w.HWND]
        user.GetWindowThreadProcessId.argtypes = [w.HWND, ctypes.POINTER(w.DWORD)]
        user.SetForegroundWindow.argtypes = [w.HWND]
        user.GetCursorPos.argtypes = [ctypes.POINTER(w.POINT)]
        user.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
        user.GetDpiForWindow.argtypes = [w.HWND]
        user.GetDpiForWindow.restype = w.UINT
        dwm.DwmGetWindowAttribute.argtypes = [w.HWND, w.DWORD, ctypes.c_void_p, w.DWORD]
        user.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
        return user, dwm

    def _wait_hit(
        self,
        user,
        proc: subprocess.Popen[bytes],
        hwnd: int,
        x: float,
        y: float,
        expected: int,
        message: str = "",
        *,
        negate: bool = False,
        timeout: float = 10.0,
    ) -> int:
        pt = w.POINT(round(x), round(y))
        user.ClientToScreen(hwnd, ctypes.byref(pt))
        lparam = (pt.x & 0xFFFF) | ((pt.y & 0xFFFF) << 16)
        last: int | None = None

        def probe() -> bool:
            nonlocal last
            self.assertIsNone(proc.poll(), "GPUI exited while probing WM_NCHITTEST")
            user.SetCursorPos(pt.x, pt.y)
            last = int(user.SendMessageW(hwnd, WM_NCHITTEST, 0, lparam))
            return (last != expected) if negate else (last == expected)

        try:
            _wait(probe, timeout)
        except _WaitTimeout:
            if negate:
                self.assertNotEqual(last, expected, message)
            else:
                self.assertEqual(last, expected, message)
            raise
        assert last is not None
        return last

    def test_native_frame_hit_test_maximize_corners_and_close_routing(self):
        user, dwm = self._win32()
        original_pointer = w.POINT()
        user.GetCursorPos(ctypes.byref(original_pointer))
        with tempfile.TemporaryDirectory(prefix="gft-gpui-frame-") as tmp:
            run_dir = Path(tmp).resolve()
            proc, cleanup = self._launch(run_dir, ui_scale=None)
            try:
                hwnd = _wait(lambda: (self.assertIsNone(proc.poll()) or _find_top_level_hwnd(user, proc.pid)), 30.0)
                user.SetForegroundWindow(hwnd)

                client = w.RECT()
                self.assertTrue(user.GetClientRect(hwnd, ctypes.byref(client)))
                outer = w.RECT()
                self.assertTrue(user.GetWindowRect(hwnd, ctypes.byref(outer)))
                dpi = max(96, int(user.GetDpiForWindow(hwnd)))
                scale = dpi / 96.0
                width = client.right - client.left

                def to_screen(x: float, y: float) -> w.POINT:
                    pt = w.POINT(round(x), round(y))
                    user.ClientToScreen(hwnd, ctypes.byref(pt))
                    return pt

                def pack(pt: w.POINT) -> int:
                    return (pt.x & 0xFFFF) | ((pt.y & 0xFFFF) << 16)

                self.assertEqual(to_screen(0, 0).y, outer.top, "Content replaces the standard caption")

                bar_y = 20.0 * scale
                caption_w = 3.0 * WINDOWS_BUTTON_PT * scale
                button_w = WINDOWS_BUTTON_PT * scale

                # Empty title drag gap just left of the 138 pt caption button band.
                # Polling this first also waits for GPUI's initial paint to populate
                # `window_control_hitboxes` and process pointer hit-testing.
                gap_x = width - caption_w - 16.0 * scale
                self._wait_hit(
                    user,
                    proc,
                    hwnd,
                    gap_x,
                    bar_y,
                    HTCAPTION,
                    "Empty tab-bar gap must hit-test as HTCAPTION",
                    timeout=20.0,
                )

                if sys.getwindowsversion().build >= 22000:
                    actual = w.DWORD()
                    self.assertEqual(
                        dwm.DwmGetWindowAttribute(
                            hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, ctypes.byref(actual), ctypes.sizeof(actual)
                        ),
                        0,
                    )
                    self.assertEqual(actual.value, DWMWCP_ROUND, "Win11 main GPUI window must use DWMWCP_ROUND")

                # Top 1 px resize edge while windowed.
                self._wait_hit(
                    user,
                    proc,
                    hwnd,
                    width * 0.5,
                    1.0,
                    HTTOP,
                    "Windowed top edge keeps native resizing",
                )

                # Left tab-strip region receives normal client input (not HTCAPTION).
                self._wait_hit(
                    user,
                    proc,
                    hwnd,
                    80.0 * scale,
                    bar_y,
                    HTCLIENT,
                    "Tab strip must hit-test as HTCLIENT, not HTCAPTION",
                )

                # Native Minimize / Maximize (Snap Layout) / Close hit regions.
                for idx, expected in enumerate((HTMINBUTTON, HTMAXBUTTON, HTCLOSE)):
                    bx = width - caption_w + (idx + 0.5) * button_w
                    self._wait_hit(
                        user,
                        proc,
                        hwnd,
                        bx,
                        bar_y,
                        expected,
                        f"Caption button {idx} must return Win32 hit code {expected}",
                    )

                # Terminal body receives normal client input.
                self._wait_hit(
                    user,
                    proc,
                    hwnd,
                    width * 0.5,
                    200.0 * scale,
                    HTCLIENT,
                    "Terminal body must hit-test as HTCLIENT",
                )

                # Double-clicking empty caption maximizes; top 1 px is no longer resizable; SC_RESTORE restores.
                gap_screen = to_screen(gap_x, bar_y)
                user.PostMessageW(hwnd, WM_NCLBUTTONDBLCLK, HTCAPTION, pack(gap_screen))
                _wait(lambda: (self.assertIsNone(proc.poll()) or bool(user.IsZoomed(hwnd))), 10.0)
                self._wait_hit(
                    user,
                    proc,
                    hwnd,
                    width * 0.5,
                    1.0,
                    HTTOP,
                    "Maximized top edge must not be resizable",
                    negate=True,
                )
                user.PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0)
                _wait(lambda: (self.assertIsNone(proc.poll()) or not user.IsZoomed(hwnd)), 10.0)

                # Minimize and restore round-trip.
                user.PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE, 0)
                _wait(lambda: (self.assertIsNone(proc.poll()) or bool(user.IsIconic(hwnd))), 10.0)
                user.PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0)
                _wait(lambda: (self.assertIsNone(proc.poll()) or not user.IsIconic(hwnd)), 10.0)

                # SC_CLOSE on the last window must route through close::watch_close
                # (opening the confirmation dialog) rather than killing GPUI immediately.
                user.PostMessageW(hwnd, WM_SYSCOMMAND, SC_CLOSE, 0)
                time.sleep(0.6)
                self.assertIsNone(proc.poll(), "SC_CLOSE on the final window must open the close confirmation, not exit immediately")
            finally:
                user.SetCursorPos(original_pointer.x, original_pointer.y)
                cleanup()

    def test_fixed_ui_scales_preserve_caption_button_hit_regions(self):
        user, _ = self._win32()
        original_pointer = w.POINT()
        user.GetCursorPos(ctypes.byref(original_pointer))
        for ui_scale in (1.25, 1.5, 2.0):
            with self.subTest(ui_scale=ui_scale), tempfile.TemporaryDirectory(prefix="gft-gpui-scale-") as tmp:
                run_dir = Path(tmp).resolve()
                proc, cleanup = self._launch(run_dir, ui_scale=ui_scale)
                try:
                    hwnd = _wait(lambda: (self.assertIsNone(proc.poll()) or _find_top_level_hwnd(user, proc.pid)), 30.0)
                    user.SetForegroundWindow(hwnd)
                    client = w.RECT()
                    self.assertTrue(user.GetClientRect(hwnd, ctypes.byref(client)))
                    width = client.right - client.left
                    caption_w = 3.0 * WINDOWS_BUTTON_PT * ui_scale
                    button_w = WINDOWS_BUTTON_PT * ui_scale
                    bar_y = 20.0 * ui_scale

                    self._wait_hit(
                        user,
                        proc,
                        hwnd,
                        width - caption_w - 16.0 * ui_scale,
                        bar_y,
                        HTCAPTION,
                        f"ui_scale={ui_scale}: empty tab-bar gap must hit-test as HTCAPTION",
                        timeout=20.0,
                    )
                    for idx, expected in enumerate((HTMINBUTTON, HTMAXBUTTON, HTCLOSE)):
                        bx = width - caption_w + (idx + 0.5) * button_w
                        self._wait_hit(
                            user,
                            proc,
                            hwnd,
                            bx,
                            bar_y,
                            expected,
                            f"ui_scale={ui_scale}: caption button {idx} must return Win32 hit code {expected}",
                        )
                finally:
                    user.SetCursorPos(original_pointer.x, original_pointer.y)
                    cleanup()


if __name__ == "__main__":
    unittest.main()
