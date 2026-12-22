"""Reject empty or stalled floating-pane trials even when the wires line up."""
import unittest

from graph_dock_toggle_bench import check_contacts, judge


class Contacts(unittest.TestCase):
    def test_physics_must_move_on_both_sides_of_the_hold(self):
        held = dict(free_physics=True, steps_before=1, moved_before=True,
                    sliding=True, steps_after=0, moved_after=False)
        landed = dict(held, sliding=False)
        resumed = dict(landed, steps_after=1, moved_after=True)
        good = [held, held, landed, resumed]
        self.assertEqual(check_contacts(good), [])
        for invalid in ([], [held], [held, held], [held, held, landed],
                        [held, held, dict(resumed, moved_after=False)],
                        [held, held, dict(resumed, steps_after=0)]):
            self.assertTrue(check_contacts(invalid))
        for change in (dict(free_physics=False), dict(steps_before=0), dict(moved_before=False),
                       dict(steps_after=1), dict(moved_after=True)):
            self.assertTrue(check_contacts([held, held | change, landed, resumed]))

    def test_landing_and_resumption_still_require_aligned_wires(self):
        counts = dict(wired_diagrams=1, routes=0, marker_routes=0, marker_plans=0)
        held = dict(phase="main-hide", round=0, frame=0, ms=0, free_physics=True,
                    steps_before=1, moved_before=True, sliding=True, steps_after=0,
                    moved_after=False, graph=counts, ports=dict(wires=1), graph_painted=True)
        landed = dict(held, sliding=False, frame=2)
        resumed = dict(landed, steps_after=1, moved_after=True, frame=3, graph=dict(counts, routes=1))
        good = [held, dict(held, frame=1), landed, resumed]
        self.assertEqual(judge(good, settling=True), [])
        for index, change in [(0, dict(graph=dict(counts, routes=1))),
                              (2, dict(graph_painted=False)),
                              (3, dict(ports=dict(wires=1, socket_x=3))),
                              (3, dict(graph=dict(counts, wired_diagrams=2)))]:
            bad = good.copy()
            bad[index] = good[index] | change
            self.assertTrue(judge(bad, settling=True))
        self.assertTrue(check_contacts([held, resumed, held, landed]))

    def test_active_marker_requires_warmup_presence_and_cached_plans(self):
        counts = dict(wired_diagrams=1, routes=0, marker_routes=0, marker_plans=0)
        row = dict(phase="main-hide", round=0, frame=0, ms=0, sliding=True, tile_slide=True,
                   marker_present=True, graph=counts, ports=dict(wires=1), graph_painted=True)
        rows = [row, dict(row, frame=1)]
        self.assertEqual(judge(rows, active_marker=True, warmup_marker_plans=1), [])
        self.assertTrue(judge(rows, active_marker=True))
        missing = [row, dict(rows[1], marker_present=False)]
        self.assertTrue(judge(missing, active_marker=True, warmup_marker_plans=1))
        repeated = [dict(r, graph=dict(counts, marker_plans=1)) for r in rows]
        self.assertTrue(judge(repeated, active_marker=True, warmup_marker_plans=1))

    def test_settling_show_also_requires_paused_contacts_and_cached_routes(self):
        counts = dict(wired_diagrams=1, routes=0, marker_routes=0, marker_plans=0)
        def trial(phase):
            held = dict(phase=phase, round=0, frame=0, ms=0, free_physics=True,
                        steps_before=1, moved_before=True, sliding=True, steps_after=0,
                        moved_after=False, graph=counts, ports=dict(wires=1), graph_painted=True)
            landed = dict(held, sliding=False, frame=2)
            resumed = dict(landed, steps_after=1, moved_after=True, frame=3, graph=dict(counts, routes=1))
            return [held, dict(held, frame=1), landed, resumed]
        hide_rows, show_rows = trial("main-hide"), trial("main-show")
        self.assertEqual(judge(hide_rows + show_rows, settling=True), [])
        bad_step = show_rows.copy()
        bad_step[1] = show_rows[1] | dict(steps_after=1, moved_after=True)
        self.assertTrue(judge(hide_rows + bad_step, settling=True))
        bad_route = show_rows.copy()
        bad_route[0] = show_rows[0] | dict(graph=dict(counts, routes=1))
        self.assertTrue(judge(hide_rows + bad_route, settling=True))
