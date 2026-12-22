"""Cmd+B while the view zooms back to Main View lands without a jump.

Runs frontends/godot/project/tests/sidebar_toggle_mid_navigation_smoke.gd
against a private server in Flat 3D and Flat 2D: from Overview, Fit to Main
View, then Cmd+B 100 ms before the zoom lands. The focused pane's corner
must follow the path the zoom and the slide make together (a large step
passes only when both its frames are on it), never jump, and stay put once
the zoom and the slide end.

Same options as test_sidebar_toggle_jump.py: GRAFFITTY_SIDEBAR_JUMP_OUT saves
`<world>-navigate.log` (also on a timeout); GRAFFITTY_SIDEBAR_JUMP_FPS (1 to
240) caps the app's frame rate.
"""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_sidebar_toggle_jump import NEEDS_GODOT, SidebarSmokeRun


class SidebarToggleMidNavigationTests(SidebarSmokeRun, unittest.TestCase):
    SCRIPT = "tests/sidebar_toggle_mid_navigation_smoke.gd"
    DONE = "SIDEBAR_NAV_DONE"
    LOG = "-navigate"

    @NEEDS_GODOT
    def test_cmd_b_while_zooming_to_main_view_lands_once(self):
        for world in ("flat-3d", "flat-2d"):
            with self.subTest(world=world):
                self._toggle(world)


if __name__ == "__main__":
    unittest.main()
