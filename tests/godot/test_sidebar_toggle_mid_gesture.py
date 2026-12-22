"""A zoom gesture halfway through a Cmd+B slide takes effect; nothing snaps.

Runs frontends/godot/project/tests/sidebar_toggle_mid_gesture_smoke.gd
against a private server in Flat 3D and Flat 2D: Cmd+B in Main View, then
six Cmd + two-finger scroll events (trackpad zoom out) once the docks are
halfway. The point under the fingers must stay under them, the pane must
not jump, and the view must end zoomed out.

Same options as test_sidebar_toggle_jump.py: GRAFFITTY_SIDEBAR_JUMP_OUT saves
`<world>-gesture.log` (also on a timeout); GRAFFITTY_SIDEBAR_JUMP_FPS (1 to
240) caps the app's frame rate.
"""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_sidebar_toggle_jump import NEEDS_GODOT, SidebarSmokeRun


class SidebarToggleMidGestureTests(SidebarSmokeRun, unittest.TestCase):
    SCRIPT = "tests/sidebar_toggle_mid_gesture_smoke.gd"
    DONE = "SIDEBAR_GESTURE_DONE"
    LOG = "-gesture"

    @NEEDS_GODOT
    def test_zoom_gesture_mid_slide_takes_effect_without_a_snap(self):
        for world in ("flat-3d", "flat-2d"):
            with self.subTest(world=world):
                self._toggle(world)


if __name__ == "__main__":
    unittest.main()
