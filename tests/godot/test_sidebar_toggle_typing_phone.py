"""Cmd+B while typing in a Main View a phone sized keeps the typing camera.

Runs frontends/godot/project/tests/sidebar_toggle_typing_phone_smoke.gd
against a private server in Flat 3D and Flat 2D. A second client claims a
phone-shaped Main area and this window follows the server, so the navigation
camera frames Main View. Typing moves that camera; a real Cmd+B mid-typing
must not reset it to rest (zoom 1, no lean), and the focused pane's corner
and 100 px must never jump.

Same options as test_sidebar_toggle_jump.py: GRAFFITTY_SIDEBAR_JUMP_OUT saves
`<world>-typing-phone.log` (also on a timeout); GRAFFITTY_SIDEBAR_JUMP_FPS (1 to
240) caps the app's frame rate.
"""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_sidebar_toggle_jump import NEEDS_GODOT, SidebarSmokeRun


class SidebarToggleTypingPhoneTests(SidebarSmokeRun, unittest.TestCase):
    SCRIPT = "tests/sidebar_toggle_typing_phone_smoke.gd"
    DONE = "TYPING_PHONE_DONE"
    LOG = "-typing-phone"

    @NEEDS_GODOT
    def test_cmd_b_while_typing_keeps_the_navigation_camera(self):
        for world in ("flat-3d", "flat-2d"):
            with self.subTest(world=world):
                self._toggle(world)


if __name__ == "__main__":
    unittest.main()
