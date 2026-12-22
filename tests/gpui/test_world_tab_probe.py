"""Check tab timing and visibility without opening a session."""

import contextlib
import io
import unittest

import world_flight_probe as flight
import world_tab_probe
from world_tab_probe import check_clock, check_visibility


def draws():
    frames = [dict(ms=None, phase=None, waiting=False)]
    for i in range(28):
        t = max(i - 1, 0) / 25.2
        phase = 6 * t**5 - 15 * t**4 + 10 * t**3 if i < 27 else None
        frames.append(dict(ms=i * 1000 / 60, phase=phase, waiting=i == 0))
    return frames


class TabClockTests(unittest.TestCase):
    def test_complete_switch_and_sparse_real_readbacks(self):
        frames = draws()
        check_clock(frames, True)
        check_clock([frames[i] for i in (0, 1, 5, 12, 19, 25, 28)], False)

    def test_intact_endpoints_do_not_hide_a_cut_or_a_skipped_draw(self):
        for override in [dict(phase=None), dict(phase=0.1), dict(ms=101), dict(waiting=True)]:
            with self.subTest(override=override):
                frames = draws()
                frames[7].update(override)
                with self.assertRaises(RuntimeError):
                    check_clock(frames, True)

    def test_clock_cannot_restart_or_end_before_landing(self):
        frames = draws()
        with self.assertRaisesRegex(RuntimeError, "handoff"):
            check_clock(frames[:-1], True)
        with self.assertRaisesRegex(RuntimeError, "restarted"):
            check_clock([*frames, dict(ms=500, phase=0, waiting=False)], False)

    def test_first_draw_after_the_deadline_must_show_the_live_tab(self):
        frames = draws()
        frames[-1]["phase"] = 1.0
        frames.append(dict(ms=28 * 1000 / 60, phase=None, waiting=False))
        with self.assertRaisesRegex(RuntimeError, "late"):
            check_clock(frames, True)

    def test_hold_cannot_run_past_the_first_draw_at_two_seconds(self):
        frames = draws()
        waiting = [dict(phase=0.0, waiting=True) for _ in range(119)]
        frames[1:1] = waiting
        for i, frame in enumerate(frames[1:]):
            frame["ms"] = i * 1000 / 60
        check_clock(frames, True)
        frames.insert(121, dict(phase=0.0, waiting=True))
        for i, frame in enumerate(frames[1:]):
            frame["ms"] = i * 1000 / 60
        with self.assertRaisesRegex(RuntimeError, "hold"):
            check_clock(frames, True)


class TabVisibilityTests(unittest.TestCase):
    def test_one_missing_draw_is_detected_even_with_background_color(self):
        frames = draws()
        for i, frame in enumerate(frames):
            frame["image"] = f"draw-{i}.png"
        counts = [(32000, 1600)] * 14 + [(25, 12000)] * (len(frames) - 14)
        check_visibility(frames, counts)
        for i in range(1, len(frames) - 1):
            with self.subTest(frame=i):
                broken = counts.copy()
                broken[i] = (25, 1600)
                with self.assertRaisesRegex(RuntimeError, f"draw-{i}"):
                    check_visibility(frames, broken)

    def test_wrong_terminal_during_hold_or_after_landing_fails(self):
        frames = [dict(phase=p, image=str(i)) for i, p in enumerate((None, 0, 0.5, None, None))]
        counts = [(8000, 0), (8000, 0), (4000, 4000), (0, 8000), (0, 8000)]
        check_visibility(frames, counts)
        for i in (1, 3):
            wrong = counts.copy()
            wrong[i] = counts[4 - i]
            with self.assertRaisesRegex(RuntimeError, "disappeared"):
                check_visibility(frames, wrong)

    def test_last_draw_cannot_use_its_own_background_as_reference(self):
        frames = [dict(phase=p, image=str(i)) for i, p in enumerate((None, 0, 0.5, None, None))]
        counts = [(32000, 1600), (32000, 1600), (8000, 8000), (0, 12000), (0, 1600)]
        with self.assertRaisesRegex(RuntimeError, "disappeared in 4"):
            check_visibility(frames, counts)

    def test_fixed_rate_checks_keep_the_nearest_in_flight_markers(self):
        frames = [dict(phase=p, image=str(i)) for i, p in enumerate((None, 0, 0.21, 0.5, 0.79, None))]
        counts = [(8000, 0)] * 3 + [(0, 8000)] * 3
        check_visibility(frames, counts, simulated=True)
        for i in (2, 4):
            wrong = counts.copy()
            wrong[i] = counts[0 if i == 4 else -1]
            with self.assertRaisesRegex(RuntimeError, "disappeared"):
                check_visibility(frames, wrong, simulated=True)


class MaterialPolicyTests(unittest.TestCase):
    """--streamed-materials beside --mobile-materials, judged from recorded frames."""

    @staticmethod
    def frames(*materials):
        return [dict(materials=m) for m in materials]

    def test_a_tab_switch_streams_every_frame_from_one_mesh_load(self):
        # The recorded 4 GiB tab trials: one streamed load on all 41 and 42 frames.
        flight.check_streamed(self.frames(*[["streamed", 1]] * 41), single_load=True)
        for wrong in (["streamed", 2], ["retained", 1], ["desktop", 1], ["streamed", True], None, ["streamed"]):
            with self.subTest(wrong=wrong):
                frames = self.frames(*[["streamed", 1]] * 5)
                frames[3]["materials"] = wrong
                with self.assertRaisesRegex(RuntimeError, "frame 3 expected"):
                    flight.check_streamed(frames, single_load=True)

    def test_a_session_flight_may_restream_its_destination_but_never_resets(self):
        # The recorded flight opened its mesh again for Beta's place at frame 4.
        recorded = self.frames(*[["streamed", 1]] * 4, *[["streamed", 2]] * 139)
        self.assertEqual(flight.check_streamed(recorded, single_load=False), 2)
        with self.assertRaisesRegex(RuntimeError, "frame 4 expected one streamed mesh load"):
            flight.check_streamed(recorded, single_load=True)
        for wrong, index in (([["streamed", 2], ["streamed", 1]], 1), ([["streamed", 0]], 0),
                             ([["streamed", 1], ["retained", 2]], 1)):
            with self.subTest(wrong=wrong):
                with self.assertRaisesRegex(RuntimeError, f"frame {index} expected"):
                    flight.check_streamed(self.frames(*wrong), single_load=False)

    def test_the_policies_simulate_their_own_memory_and_exclude_each_other(self):
        for options, memory in ((dict(), None), (dict(mobile_materials=True), "8192"),
                                (dict(streamed_materials=True), "4096")):
            env = {}
            flight.materials_env(env, **options)
            self.assertEqual(env.get("GRAFFITTY_TEST_WORLD_MEMORY_MIB"), memory)
        with self.assertRaises(ValueError):
            flight.materials_env({}, mobile_materials=True, streamed_materials=True)
        with self.assertRaises(ValueError):
            flight.run(None, None, None, "simulated", mobile_materials=True, streamed_materials=True)
        for verify in (world_tab_probe.verify, flight.verify):
            with self.subTest(verify=verify.__module__), self.assertRaises(ValueError):
                verify(None, True, True)

    def test_both_probes_reject_the_two_options_together(self):
        for parser in (world_tab_probe.arguments(), flight.arguments()):
            with self.subTest(parser=parser.prog):
                args = parser.parse_args(["--evidence", "/tmp/evidence", "--streamed-materials"])
                self.assertEqual((args.mobile_materials, args.streamed_materials), (False, True))
                with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                    parser.parse_args(["--evidence", "/tmp/evidence", "--mobile-materials", "--streamed-materials"])
