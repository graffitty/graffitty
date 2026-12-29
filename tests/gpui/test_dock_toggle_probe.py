"""A correct final zoom must not hide a dropped step or a transient pixel jump."""
import math
import unittest

from dock_toggle_probe import (
    judge_fold,
    judge_instant,
    judge_phase,
    judge_six,
    judge_slide_curve,
    judge_snap_leave,
    slide_clock_ms,
    slide_keyframes,
    slide_edges,
)


class SixStepZoom(unittest.TestCase):
    def setUp(self):
        self.frames = []
        self.boxes = []
        for i in range(9):
            scale = math.exp(-.12 * min(i + 1, 6))
            row = dict(projection=[math.exp(-.12 * min(i, 6))], drawn=dict(projection=[scale]),
                       hidden=True, slide=None if i >= 5 else [.6], pane=[0., 0., 1000., 600.])
            if i < 6:
                row["burst"] = [dict(event=i, scale=scale, before=dict(slid=.6),
                                     deferred=False, propagate=False)]
            self.frames.append(row)
            self.boxes.append([500 - 400 * scale, 300 - 200 * scale])

    def check_zoom(self):
        metrics = dict(gesture_at=0, gesture_anchor=[100, 100])
        return judge_six(self.frames, self.boxes, [500, 300], metrics, "slide")

    def test_each_step_must_reach_the_draw(self):
        self.assertIsNone(self.check_zoom())
        self.frames[2]["drawn"] = self.frames[1]["drawn"]
        self.assertEqual(self.check_zoom()["frame"], 2)

    def test_a_transient_corner_jump_fails_even_if_zoom_is_correct(self):
        self.boxes[4][0] += 3
        self.assertEqual(self.check_zoom()["frame"], 4)

    def test_one_deferred_step_fails_even_with_matching_pixels(self):
        self.frames[3]["burst"][0]["deferred"] = True
        self.assertEqual(self.check_zoom()["frame"], 3)

    def test_the_slide_must_still_be_moving_when_input_starts(self):
        self.frames[0]["burst"][0]["before"]["slid"] = 1.
        self.assertIn("invalid", self.check_zoom())

    def test_missing_or_non_finite_pane_fails_even_with_the_block_visible(self):
        for pane in (None, [0., math.inf, 1000., 600.], [0., 0., 1000., math.nan]):
            with self.subTest(pane=pane):
                self.frames[4]["pane"] = pane
                self.assertEqual(self.check_zoom()["frame"], 4)

    def test_late_zoom_drift_cannot_accumulate_across_settled_frames(self):
        for i in range(6, len(self.frames)):
            scale = math.exp(-.12 * 6) * (1 - .003 * (i - 5))
            self.frames[i]["drawn"]["projection"][0] = scale
            self.boxes[i] = [500 - 400 * scale, 300 - 200 * scale]
        self.assertEqual(self.check_zoom()["frame"], 7)

    def test_delayed_seventh_step_fails_even_when_the_block_tracks_it(self):
        scale = math.exp(-.12 * 7)
        for i in range(6, len(self.frames)):
            self.frames[i]["drawn"]["projection"][0] = scale
            self.boxes[i] = [500 - 400 * scale, 300 - 200 * scale]
            if i > 6:
                self.frames[i]["projection"][0] = scale
        self.assertIsNotNone(self.check_zoom())


class ReverseAndFoldChecks(unittest.TestCase):
    def _reverse_fixture(self):
        meta = dict(name="main-reverse", wide=True, zoomed=False, reverse=True, hidden=False, gesture=None)
        hidden_box = [100., 80., 120., 60.]
        boxes = [
            [300., 80., 120., 60.],
            [270., 80., 120., 60.],
            [230., 80., 120., 60.],
            [270., 80., 120., 60.],
            [300., 80., 120., 60.],
        ]
        shown_area = [308., 42., 972., 718.]
        hidden_area = [0., 42., 1280., 718.]
        frames = [
            dict(frame=0, ms=0., presses=0, frames_main=True, shown_insets=[200., 0., 0., 0.],
                 slide=None, area=shown_area, server_area=shown_area),
            dict(frame=1, ms=40., presses=1, frames_main=True, shown_insets=[200., 0., 0., 0.],
                 slide=[150., 0., 0., 0.], area=hidden_area, server_area=hidden_area),
            dict(frame=2, ms=80., presses=2, frames_main=True, shown_insets=[200., 0., 0., 0.],
                 slide=[100., 0., 0., 0.], area=shown_area, server_area=hidden_area),
            dict(frame=3, ms=120., presses=2, frames_main=True, shown_insets=[200., 0., 0., 0.],
                 slide=[150., 0., 0., 0.], area=shown_area, server_area=shown_area),
            dict(frame=4, ms=160., presses=2, frames_main=True, shown_insets=[200., 0., 0., 0.],
                 slide=None, area=shown_area, server_area=shown_area),
        ]
        return meta, frames, boxes, hidden_box

    def test_reversal_must_restore_area_and_server_area(self):
        meta, frames, boxes, hidden_box = self._reverse_fixture()
        problem, _ = judge_phase(meta, frames, boxes, hidden_box)
        self.assertIsNone(problem)

        for field in ("area", "server_area"):
            for bad_value in ([0., 42., 1280., 718.], None):
                with self.subTest(field=field, bad_value=bad_value):
                    meta, frames, boxes, hidden_box = self._reverse_fixture()
                    frames[-1][field] = bad_value
                    problem, _ = judge_phase(meta, frames, boxes, hidden_box)
                    self.assertIsInstance(problem, dict)
                    self.assertEqual(problem["frame"], len(frames) - 1)
                    self.assertIn(field, problem["reason"])

    def test_fold_rejects_extra_server_area_or_pty_grid_resize_after_unfold(self):
        rail_area = [52., 42., 1228., 718.]
        expanded_area = [308., 42., 972., 718.]
        hidden_area = [0., 42., 1280., 718.]
        base = [
            dict(frame=0, fold=dict(wide=True), layout_pending=False,
                 area=expanded_area, server_area=expanded_area, grids={"t1": [80, 24], "t2": [80, 24]}),
            dict(frame=1, area=hidden_area, server_area=expanded_area, grids={"t1": [80, 24], "t2": [80, 24]}),
            dict(frame=2, area=hidden_area, server_area=hidden_area, grids={"t1": [100, 24], "t2": [100, 24]}),
        ]
        self.assertIsNone(judge_fold(base, {}))

        extra_area = [dict(row) for row in base]
        extra_area[1] = dict(base[1], server_area=rail_area)
        problem = judge_fold(extra_area, {})
        self.assertIsInstance(problem, dict)
        self.assertIn("values after the unfold", problem["reason"])

        extra_grid = [dict(row) for row in base]
        extra_grid[1] = dict(base[1], grids={"t1": [90, 24], "t2": [80, 24]})
        problem = judge_fold(extra_grid, {})
        self.assertIsInstance(problem, dict)
        self.assertIn("PTY grid took 2 sizes", problem["reason"])


class SlideCurveAndDetentReplyChecks(unittest.TestCase):
    def _hide_fixture(self, dt_ms=1000.0 / 60.0, count=16, hitch_at=None, hitch_ms=53.0):
        shown = [308., 0., 0., 0.]
        target = [0., 0., 0., 0.]
        path = slide_keyframes(shown, target)
        walls = [0.0]
        for i in range(1, count):
            step = hitch_ms if hitch_at == i else dt_ms
            walls.append(walls[-1] + step)
        clocks = slide_clock_ms(walls)
        shown_area = [308., 42., 972., 718.]
        hidden_area = [0., 42., 1280., 718.]
        frames, boxes = [], []
        for i, (wall, clock) in enumerate(zip(walls, clocks)):
            left = slide_edges(path, clock)[0]
            sliding = i > 0 and left > 0
            frames.append(dict(
                frame=i,
                ms=wall,
                device=1.0,
                presses=1 if i > 0 else 0,
                hidden=i > 0,
                frames_main=True,
                shown_insets=shown,
                slide=[left, 0., 0., 0.] if sliding else None,
                area=hidden_area if i > 0 else shown_area,
                server_area=hidden_area if i >= 2 else shown_area,
                shown_area=[left, 42., 1280. - left, 718.],
            ))
            boxes.append([left + 16., 80., 120., 60.])
        return frames, boxes

    def test_opening_samples_each_edge_independently(self):
        path = slide_keyframes([0.] * 4, [308., 48., 3., 36.])
        self.assertEqual(len(path), 20)
        self.assertEqual(slide_edges(path, 10), [38.5, 6., 1.5, 4.5])
        self.assertEqual(slide_edges(path, 40), [134., 21., 3., 15.])

    def test_keyframe_curve_rejects_mid_slide_snap_that_old_step_bound_missed(self):
        frames, boxes = self._hide_fixture()
        self.assertIsNone(judge_slide_curve(frames, boxes))
        # Inject a 50 px forward snap mid-slide: the legacy exponential
        # `judge_instant` allows >50% of 308 px in one 16.7 ms frame, whereas
        # `judge_slide_curve` catches the off-curve snap immediately.
        snapped = [list(b) for b in boxes]
        snapped[6][0] -= 50.0
        self.assertIsNone(judge_instant(frames, snapped, hiding=True))
        problem = judge_slide_curve(frames, snapped)
        self.assertIsInstance(problem, dict)
        self.assertEqual(problem["frame"], 6)
        self.assertIn("keyframe curve", problem["reason"])

    def test_slide_clock_caps_120hz_hitch_to_twice_recent_median(self):
        frames, boxes = self._hide_fixture(dt_ms=1000.0 / 120.0, count=36, hitch_at=8, hitch_ms=53.0)
        walls = [f["ms"] for f in frames]
        clocks = slide_clock_ms(walls)
        # After 4 steady 120 Hz frames (8.33 ms median), the 53 ms hitch on frame 8
        # advances the clock by 2x median (~16.67 ms), not the legacy fixed 40 ms.
        advance = clocks[8] - clocks[7]
        self.assertAlmostEqual(advance, 2.0 * (1000.0 / 120.0), delta=0.1)
        self.assertIsNone(judge_slide_curve(frames, boxes))

    def test_slide_clock_rebases_non_zero_wall_origin(self):
        walls = [0.0, 1000.0 / 120.0, 2000.0 / 120.0, 3000.0 / 120.0, 4000.0 / 120.0, 4000.0 / 120.0 + 53.0]
        shifted = [w + 250.0 for w in walls]
        base = slide_clock_ms(walls)
        rebased = slide_clock_ms(shifted)
        self.assertEqual(len(rebased), len(base))
        for a, b in zip(base, rebased):
            self.assertAlmostEqual(a, b, places=6)
        self.assertAlmostEqual(rebased[5] - rebased[4], 2.0 * (1000.0 / 120.0), delta=0.1)

    def test_explicit_slide_clock_allows_resting_tail_and_rejects_out_of_bounds_in_slide_clock(self):
        frames, boxes = self._hide_fixture(dt_ms=1000.0 / 60.0, count=14)
        walls = [f["ms"] for f in frames]
        clocks = slide_clock_ms(walls)
        explicit_frames = []
        for f, w, c in zip(frames, walls, clocks):
            row = dict(f)
            if isinstance(row["slide"], list):
                row["slide_wall_ms"] = w
                row["slide_clock_ms"] = c
            else:
                row["slide_wall_ms"] = None
                row["slide_clock_ms"] = None
            explicit_frames.append(row)
        # Append >250 ms post-slide resting tail (total ms > 450 ms, well past 161 ms lag bound).
        last_frame = explicit_frames[-1]
        last_box = list(boxes[-1])
        explicit_boxes = [list(b) for b in boxes]
        for step in range(1, 16):
            explicit_frames.append(dict(
                last_frame,
                frame=len(explicit_frames),
                ms=last_frame["ms"] + step * 20.0,
                slide=None,
                slide_wall_ms=None,
                slide_clock_ms=None,
            ))
            explicit_boxes.append(list(last_box))
        self.assertIsNone(judge_slide_curve(explicit_frames, explicit_boxes))

        # Leading in-slide clock (>1 ms ahead of wall) fails.
        leading = [dict(f) for f in explicit_frames]
        leading[5]["slide_clock_ms"] = leading[5]["slide_wall_ms"] + 5.0
        problem = judge_slide_curve(leading, explicit_boxes)
        self.assertIsInstance(problem, dict)
        self.assertEqual(problem["frame"], 5)
        self.assertIn("exceeded wall bounds", problem["reason"])

        # Over-lagging in-slide clock (>161 ms behind wall) fails.
        lagging = [dict(f) for f in explicit_frames]
        lagging[5]["slide_wall_ms"] = lagging[5]["slide_clock_ms"] + 170.0
        problem = judge_slide_curve(lagging, explicit_boxes)
        self.assertIsInstance(problem, dict)
        self.assertEqual(problem["frame"], 5)
        self.assertIn("exceeded wall bounds", problem["reason"])

    def test_slide_curve_accepts_hold_frame_string_state_and_rejects_mismatched_shown_area(self):
        frames, boxes = self._hide_fixture()
        # Insert a pre-motion capture/hold frame (`slide="Shown"`) right after frame 0,
        # matching `dock_toggle.rs` (`SlideStart::Shown`) before the slide clock starts.
        hold_frame = dict(
            frames[0],
            frame=1,
            ms=0.0,
            presses=1,
            hidden=True,
            slide="Shown",
            holding=True,
            area=frames[1]["area"],
            shown_area=list(frames[0]["shown_area"]),
        )
        with_hold = [dict(frames[0]), hold_frame] + [
            dict(f, frame=i + 2) for i, f in enumerate(frames[1:])
        ]
        hold_boxes = [list(boxes[0]), list(boxes[0])] + [list(b) for b in boxes[1:]]
        self.assertIsNone(judge_slide_curve(with_hold, hold_boxes))

        # Corrupting `shown_area` on the hold frame to target (hidden) insets must fail.
        bad_hold = [dict(f) for f in with_hold]
        bad_hold[1]["shown_area"] = list(frames[-1]["shown_area"])
        problem = judge_slide_curve(bad_hold, hold_boxes)
        self.assertIsInstance(problem, dict)
        self.assertEqual(problem["frame"], 1)
        self.assertIn("shown_area off dock edges", problem["reason"])

    def test_vertical_scale_stretch_during_main_slide_fails(self):
        meta = dict(name="main-hide", wide=True, zoomed=False, reverse=False, hidden=False, gesture=None)
        frames, boxes = self._hide_fixture()
        problem, _ = judge_phase(meta, frames, boxes, None)
        self.assertIsNone(problem)

        stretched = [list(b) for b in boxes]
        stretched[4][3] += 10.0
        problem, _ = judge_phase(meta, frames, stretched, None)
        self.assertIsInstance(problem, dict)
        self.assertEqual(problem["frame"], 4)
        self.assertIn("height", problem["reason"])

    def test_main_slide_rejects_post_slide_settle_drift_and_multiple_server_reflows(self):
        meta = dict(name="main-hide", wide=True, zoomed=False, reverse=False, hidden=False, gesture=None)
        frames, boxes = self._hide_fixture(count=20)
        self.assertIsNone(judge_phase(meta, frames, boxes, None)[0])

        drifted = [list(b) for b in boxes]
        # Monotonic motion that still hasn't finished landing once `slide` is None
        # passes the direction check, so only the post-slide settle check catches it.
        settled_at = next(i for i in range(1, len(frames)) if frames[i - 1]["slide"] is not None and frames[i]["slide"] is None)
        drifted[settled_at][0] = boxes[-1][0] + 4.0
        drifted[settled_at + 1][0] = boxes[-1][0] + 2.0
        problem, _ = judge_phase(meta, frames, drifted, None)
        self.assertIsInstance(problem, dict)
        self.assertEqual(problem["frame"], settled_at)
        self.assertIn("drifted after docks stopped", problem["reason"])

        multi_reflow = [dict(f) for f in frames]
        multi_reflow[1]["server_area"] = [150., 42., 1130., 718.]
        problem, _ = judge_phase(meta, multi_reflow, boxes, None)
        self.assertIsInstance(problem, dict)
        self.assertIn("reflowed 2 times", problem["reason"])

    def test_snap_leave_requires_settled_landing_server_area_and_invariant_pane_rects(self):
        landing = [0., 42., 1280., 718.]
        old = [308., 42., 972., 718.]
        pivot = [640., 400.]
        box_before = [440., 300., 200., 100.]
        snap_scale = 1.0 / 0.9
        box_snap = [
            pivot[0] + (box_before[0] - pivot[0]) * snap_scale,
            pivot[1] + (box_before[1] - pivot[1]) * snap_scale,
            box_before[2] * snap_scale,
            box_before[3] * snap_scale,
        ]
        ratio = 0.8
        box_leave = [
            pivot[0] + (box_snap[0] - pivot[0]) * ratio,
            pivot[1] + (box_snap[1] - pivot[1]) * ratio,
            box_snap[2] * ratio,
            box_snap[3] * ratio,
        ]
        pane0 = [200., 100., 800., 500.]
        pane_last = [
            pane0[0] + (box_leave[0] - box_before[0]),
            pane0[1] + (box_leave[1] - box_before[1]),
            pane0[2] * (box_leave[2] / box_before[2]),
            pane0[3] * (box_leave[3] / box_before[3]),
        ]
        panes_after = {"t1": [100., 80., 500., 400.], "t2": [608., 80., 500., 400.]}
        plan = dict(
            sliding=True,
            in_band=True,
            notches=1,
            enters=0,
            anchor_device=pivot,
            landing_area=landing,
            leave=dict(zoom=0.8),
        )
        base_frames = [
            dict(frame=0, device=1.0, presses=0, frames_main=False, projection=[0.9], pane=pane0,
                 area=old, server_area=old, layout_pending=False),
            dict(frame=1, device=1.0, presses=1, frames_main=False, projection=[0.9], pane=pane0,
                 area=old, server_area=old, layout_pending=False),
            dict(frame=2, device=1.0, presses=1, frames_main=True, projection=[1.0], pane=pane0,
                 area=landing, server_area=old, layout_pending=True,
                 snap=plan, dispatch=[dict(propagate=False, frames_main=True)]),
            dict(frame=3, device=1.0, presses=1, frames_main=False, projection=[0.8], pane=pane_last,
                 area=landing, server_area=old, layout_pending=True,
                 leave=dict(
                     before=dict(frames_main=True, layout_pending=True, area=landing, server_area=old),
                     dispatch=[dict(propagate=False, frames_main=False)],
                 ),
                 drawn=dict(panes=dict(panes_after))),
            dict(frame=4, device=1.0, presses=1, frames_main=False, projection=[0.8], pane=pane_last,
                 area=landing, server_area=landing, layout_pending=False,
                 drawn=dict(panes=dict(panes_after))),
        ]
        base_boxes = [box_before, box_before, box_snap, box_leave, box_leave]
        # `block_at` projects boxes[0] from frames[0]["pane"] to last["pane"] by scale ratio:
        # calibrate pane_last so `block_at` matches `box_leave` exactly.
        scale_ratio = 0.8 / 0.9
        base_frames[-1]["pane"] = [
            box_leave[0] - (box_before[0] - pane0[0]) * scale_ratio,
            box_leave[1] - (box_before[1] - pane0[1]) * scale_ratio,
            pane0[2] * scale_ratio,
            pane0[3] * scale_ratio,
        ]

        self.assertIsNone(judge_snap_leave(base_frames, base_boxes, [640., 400.], {}))

        unsettled = [dict(f) for f in base_frames]
        unsettled[-1]["layout_pending"] = True
        problem = judge_snap_leave(unsettled, base_boxes, [640., 400.], {})
        self.assertIsInstance(problem, dict)
        self.assertIn("layout_pending", problem["reason"])

        stale_server = [dict(f) for f in base_frames]
        stale_server[-1]["server_area"] = old
        problem = judge_snap_leave(stale_server, base_boxes, [640., 400.], {})
        self.assertIsInstance(problem, dict)
        self.assertIn("landing_area", problem["reason"])

        moved_pane = [dict(f) for f in base_frames]
        moved_pane[-1]["drawn"] = dict(panes={"t1": panes_after["t1"], "t2": [612., 80., 500., 400.]})
        problem = judge_snap_leave(moved_pane, base_boxes, [640., 400.], {})
        self.assertIsInstance(problem, dict)
        self.assertIn("pane t2 moved", problem["reason"])
