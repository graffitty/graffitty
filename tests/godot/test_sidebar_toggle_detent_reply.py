"""Leaving Main View before the server answers a detent snap's claim moves nothing.

Runs frontends/godot/project/tests/sidebar_toggle_detent_reply_smoke.gd
against a private server in Flat 3D and Flat 2D. In Overview, Cmd+B, then
a Cmd+wheel (docks hiding) or a pinch (docks showing) snaps into Main View,
which claims this window's area; a zoom out leaves again in the same step,
before any network message is read, and WorkspaceView.refresh() lays the
panes out while the claim is unanswered. From then until the answer has
arrived and nothing moved, every drawn frame must keep each pane's layout
rect and the focused pane's place and size on screen.

Same options as test_sidebar_toggle_jump.py: GRAFFITTY_SIDEBAR_JUMP_OUT saves
`<world>-detent-reply.log` (also on a timeout); GRAFFITTY_SIDEBAR_JUMP_FPS (1 to
240) caps the app's frame rate.
"""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_sidebar_toggle_jump import NEEDS_GODOT, SidebarSmokeRun


class SidebarToggleDetentReplyTests(SidebarSmokeRun, unittest.TestCase):
    SCRIPT = "tests/sidebar_toggle_detent_reply_smoke.gd"
    DONE = "DETENT_REPLY_DONE"
    LOG = "-detent-reply"

    @NEEDS_GODOT
    def test_leaving_main_view_before_the_claims_answer_moves_nothing(self):
        for world in ("flat-3d", "flat-2d"):
            with self.subTest(world=world):
                self._toggle(world)


if __name__ == "__main__":
    unittest.main()
