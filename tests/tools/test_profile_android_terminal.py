"""Unit checks for tools/profile_android_terminal.py. Never runs adb or touches a device."""
import contextlib
import csv
import io
import json
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))
import profile_android_terminal as profile

PACKAGE = "com.graffitty.client"
LAYER = f"SurfaceView[{PACKAGE}/dev.gpui.mobile.Host](BLAST)#42"
PERIOD = 16_666_666
TRACE_START = 100 * 10**9
TRACE_END = 120 * 10**9


def run_perfetto_sql(*, bounds=(TRACE_START, TRACE_END), sched=(), stats=(),
                     processes=((1, 4321, PACKAGE),), threads=((1, 4321, "RenderThread", 1),),
                     tracks=((10, 1),), slices=(), query=None):
    """Execute `profile.TAB_TRANSITION_QUERY` (or `query`) in SQLite and format CSV like `trace_processor_shell`.

    Slice rows are (id, ts, dur, name, track_id, depth[, parent_id]).
    """
    conn = sqlite3.connect(":memory:")
    conn.executescript("""
        CREATE TABLE trace_bounds (start_ts INTEGER, end_ts INTEGER);
        CREATE TABLE sched_slice (ts INTEGER, dur INTEGER, cpu INTEGER, utid INTEGER);
        CREATE TABLE stats (name TEXT, idx INTEGER, severity TEXT, source TEXT, value INTEGER, description TEXT);
        CREATE TABLE process (upid INTEGER, pid INTEGER, name TEXT);
        CREATE TABLE thread (utid INTEGER, tid INTEGER, name TEXT, upid INTEGER);
        CREATE TABLE thread_track (id INTEGER, utid INTEGER);
        CREATE TABLE slice (id INTEGER, ts INTEGER, dur INTEGER, name TEXT, track_id INTEGER, depth INTEGER, parent_id INTEGER);
    """)
    if bounds is not None:
        conn.execute("INSERT INTO trace_bounds VALUES (?, ?)", bounds)
    conn.executemany("INSERT INTO sched_slice VALUES (?, ?, ?, ?)", sched)
    conn.executemany("INSERT INTO stats VALUES (?, ?, ?, 'trace', ?, '')", stats)
    conn.executemany("INSERT INTO process VALUES (?, ?, ?)", processes)
    conn.executemany("INSERT INTO thread VALUES (?, ?, ?, ?)", threads)
    conn.executemany("INSERT INTO thread_track VALUES (?, ?)", tracks)
    conn.executemany("INSERT INTO slice VALUES (?, ?, ?, ?, ?, ?, ?)", [(*row, None)[:7] for row in slices])
    cur = conn.execute(profile.TAB_TRANSITION_QUERY if query is None else query)
    buf = io.StringIO()
    writer = csv.writer(buf)
    writer.writerow([col[0] for col in cur.description])
    for row in cur.fetchall():
        writer.writerow(["[NULL]" if cell is None else str(cell) for cell in row])
    conn.close()
    return buf.getvalue()


def healthy_sched(start=TRACE_START, end=TRACE_END, step=500_000_000):
    rows = []
    ts = start + 50_000_000
    while ts < end - 50_000_000:
        rows.append((ts, 10_000_000, 0, 1))
        ts += step
    return rows


def transition_slices(durations_ns, *, start=TRACE_START + 2 * 10**9, step=20_000_000, track_id=10, base_id=1):
    return [
        (base_id + i, start + i * step, dur, profile.TAB_TRANSITION_MARKER, track_id, 0)
        for i, dur in enumerate(durations_ns)
    ]


def latency(present, pending=0, period=PERIOD):
    """`dumpsys SurfaceFlinger --latency` text for presentation times in ns."""
    rows = [f"{t - 5_000_000}\t{t}\t{t - 2_000_000}" for t in present]
    rows += [f"0\t{profile.PENDING}\t0"] * pending
    return "\n".join([str(period), *rows, ""])


def steady(start, count, step=PERIOD):
    return [start + i * step for i in range(count)]


# The device slept 5 s before the capture: BOOTTIME (the trace clock) runs
# that far ahead of MONOTONIC, the SurfaceFlinger present clock.
SUSPENDED = 5 * 10**9
PID = 4321
CAPTURE = "1797770000000000000"
BURSTS = (TRACE_START + 2 * 10**9, TRACE_START + 6 * 10**9)
BURST_SLICES = 25


def run_clock_sql(snapshots):
    """Execute `profile.CLOCK_QUERY` in SQLite over (ts, clock_id, value) rows."""
    conn = sqlite3.connect(":memory:")
    conn.execute("CREATE TABLE clock_snapshot (ts INTEGER, clock_id INTEGER, clock_name TEXT, clock_value INTEGER, snapshot_id INTEGER)")
    conn.executemany("INSERT INTO clock_snapshot VALUES (?, ?, '', ?, 0)", snapshots)
    cur = conn.execute(profile.CLOCK_QUERY)
    buf = io.StringIO()
    writer = csv.writer(buf)
    writer.writerow([col[0] for col in cur.description])
    writer.writerows([[str(cell) for cell in row] for row in cur.fetchall()])
    conn.close()
    return buf.getvalue()


def snapshots(stamps=(TRACE_START + 10**6, TRACE_END - 10**6), monotonic_skew=0):
    rows = []
    for i, ts in enumerate(stamps):
        rows.append((ts, profile.CLOCK_MONOTONIC_ID, ts - SUSPENDED - (monotonic_skew if i else 0)))
        rows.append((ts, profile.CLOCK_BOOTTIME_ID, ts))
    return rows


def burst_slices(starts=BURSTS, count=BURST_SLICES):
    rows = []
    for n, start in enumerate(starts):
        rows += transition_slices([3_000_000] * count, start=start, step=PERIOD, base_id=1 + n * 1000)
    return rows


def burst_frames(starts=BURSTS, count=BURST_SLICES + 1, step=PERIOD):
    """Trace-time presentations: one per frame from 8 ms into each burst."""
    return [t for start in starts for t in steady(start + 8_000_000, count, step)]


def layer_entry(name=LAYER, frames=(), baseline=TRACE_START + 500_000_000, covered=TRACE_END - 10**9, gaps=()):
    """A present-times.json layer from trace-time values (presents and baseline are mapped to MONOTONIC)."""
    return {"layer": name, "refresh_period_ns": PERIOD,
            "baseline_ns": baseline - SUSPENDED if baseline else 0, "covered_until_ns": covered,
            "present_times_ns": sorted(t - SUSPENDED for t in frames),
            "gaps": [[a - SUSPENDED, b - SUSPENDED] for a, b in gaps]}


def present_doc(*layers, capture=CAPTURE, pid=PID):
    return {"capture_id": capture, "package": PACKAGE, "pid": pid,
            "present_clock": "CLOCK_MONOTONIC", "sample_clock": "CLOCK_BOOTTIME",
            "layers": list(layers) or [layer_entry(frames=burst_frames())]}


def capture_report(capture=CAPTURE, pid=PID):
    return {"capture_id": capture, "package": PACKAGE, "pid": pid, "seconds": 20, "valid_foreground_interval": True}


def presentation(doc=None, *, report=None, clocks=None, sched=None, slices=None, layer=None, bounds=(TRACE_START, TRACE_END)):
    parsed = profile.parse_tab_transition_csv(run_perfetto_sql(
        bounds=bounds, sched=healthy_sched() if sched is None else sched,
        slices=burst_slices() if slices is None else slices))
    report = capture_report() if report is None else report
    tab = profile.evaluate_tab_transition_trace(parsed, capture_report=report)
    clocks = profile.parse_clock_csv(run_clock_sql(snapshots() if clocks is None else clocks))
    return profile.evaluate_presentation(parsed, clocks, present_doc() if doc is None else doc, report, tab, layer=layer)


class ProfileAndroidTerminalTest(unittest.TestCase):
    def test_default_package_is_the_main_app(self):
        self.assertEqual(profile.PACKAGE, "com.graffitty.client")

    def test_latency_ignores_pending_rows_and_reports_a_full_buffer(self):
        period, present, full = profile.parse_latency(latency(steady(10**9, 60), pending=2))
        self.assertEqual(period, PERIOD)
        self.assertEqual(len(present), 60)
        self.assertFalse(full)
        _, present, full = profile.parse_latency(latency(steady(10**9, 128)))
        self.assertTrue(full)
        self.assertEqual(profile.parse_latency("garbage\n1 2 3\n"), (None, [], False))

    def test_only_the_apps_own_buffer_layers_are_candidates(self):
        listing = "\n".join([
            "Task=12#1",
            f"ActivityRecord{{abc u0 {PACKAGE}/dev.gpui.mobile.Host}}#2",
            f"SurfaceView[{PACKAGE}/dev.gpui.mobile.Host]#41",
            LAYER,
            LAYER,
            f"{PACKAGE}/dev.gpui.mobile.Host#40",
            "SurfaceView[com.example.other/Main](BLAST)#7",
            f"SurfaceView[{PACKAGE}.godot/Main](BLAST)#8",
            "StatusBar#3",
        ])
        self.assertEqual(profile.candidate_layers(listing, PACKAGE), [
            f"SurfaceView[{PACKAGE}/dev.gpui.mobile.Host]#41", LAYER, f"{PACKAGE}/dev.gpui.mobile.Host#40"])
        many = "\n".join(f"SurfaceView[{PACKAGE}/A]#{i}" for i in range(20))
        self.assertEqual(len(profile.candidate_layers(many, PACKAGE)), profile.MAX_LAYERS)

    def test_overlapping_samples_count_each_frame_once(self):
        times = steady(10**9, 300)
        present = profile.PresentTimes()
        for end in range(100, 301, 50):
            # Each sample repeats most of the previous one, as SurfaceFlinger's ring does.
            present.add(LAYER, latency(times[max(0, end - 128):end]))
        row = present.summary(LAYER)
        self.assertEqual(row["frames"], 300)
        self.assertEqual(row["gaps"], 0)
        self.assertAlmostEqual(row["fps"], 60, delta=.1)
        self.assertEqual(row["intervals_over_33ms"], 0)
        self.assertEqual(row["missed_vsyncs"], 0)

    def test_a_full_buffer_that_misses_the_previous_sample_is_a_gap_not_a_stall(self):
        present = profile.PresentTimes()
        present.add(LAYER, latency(steady(10**9, 128)))
        later = 10**9 + 400 * PERIOD
        present.add(LAYER, latency(steady(later, 128)))
        row = present.summary(LAYER)
        self.assertEqual(row["gaps"], 1)
        self.assertEqual(row["intervals"], 254)
        self.assertAlmostEqual(row["interval_max_ms"], PERIOD / 1e6, delta=.01)
        self.assertGreater(row["span_seconds"], row["measured_seconds"])

    def test_a_partial_buffer_keeps_a_real_stall(self):
        present = profile.PresentTimes()
        present.add(LAYER, latency(steady(10**9, 30)))
        # Not full: no frame was lost, so the 200 ms pause really happened.
        present.add(LAYER, latency(steady(10**9 + 29 * PERIOD + 200_000_000, 30)))
        row = present.summary(LAYER)
        self.assertEqual(row["gaps"], 0)
        self.assertAlmostEqual(row["interval_max_ms"], 200, delta=.01)
        self.assertEqual(row["intervals_over_33ms"], 1)
        self.assertEqual(row["missed_vsyncs"], 1)

    def test_layers_are_never_aggregated(self):
        present = profile.PresentTimes()
        video = f"SurfaceView[{PACKAGE}/dev.gpui.mobile.Host](BLAST)#99"
        present.add(LAYER, latency(steady(10**9, 100)))
        present.add(video, latency(steady(10**9 + PERIOD // 2, 100)))
        self.assertEqual(present.summary(LAYER)["frames"], 100)
        self.assertAlmostEqual(present.summary(LAYER)["fps"], 60, delta=.1)
        self.assertEqual(present.summary(video)["frames"], 100)

    def test_existing_frames_are_not_evidence_for_a_new_run(self):
        present = profile.PresentTimes()
        times = steady(10**9, 128)
        present.sample(LAYER, latency(times))
        present.sample(LAYER, latency(times))
        self.assertFalse(present.layers)
        fresh = steady(times[-1] + PERIOD, 75)
        present.sample(LAYER, latency(times[-53:] + fresh))
        result = profile.frame_verdict({"frames": 500}, present, 2, layer=LAYER)
        self.assertEqual(result["source"], "surfaceflinger")
        self.assertEqual(result["result"]["frames"], 75)

    def test_gfxinfo_summary(self):
        text = ("Total frames rendered: 240\nJanky frames: 12 (5.00%)\n"
                "50th percentile: 6ms\n95th percentile: 18ms\n")
        self.assertEqual(profile.parse_gfxinfo(text), {
            "frames": 240, "janky_frames": 12, "frame_time_50th_ms": 6, "frame_time_95th_ms": 18})
        self.assertIsNone(profile.parse_gfxinfo("No process found for: com.graffitty.client\n"))

    def test_verdict_uses_gfxinfo_only_with_enough_frames(self):
        measured = profile.frame_verdict({"frames": 600}, None, 20)
        self.assertEqual((measured["status"], measured["source"]), ("measured", "gfxinfo"))
        # A few HWUI frames of window decor are not the app's frame rate.
        empty = profile.frame_verdict({"frames": 3}, None, 20)
        self.assertEqual(empty["status"], "inconclusive")
        self.assertIn("--present-times", empty["reason"])

    def test_verdict_falls_back_to_one_surfaceflinger_layer(self):
        present = profile.PresentTimes()
        times = steady(10**9, 20 * 60)
        for end in range(100, len(times) + 1, 50):
            present.add(LAYER, latency(times[max(0, end - 128):end]))
        present.add(f"{PACKAGE}/dev.gpui.mobile.Host#40", latency(steady(10**9, 4)))
        verdict = profile.frame_verdict({"frames": 0}, present, 20)
        self.assertEqual((verdict["status"], verdict["source"]), ("measured", "surfaceflinger"))
        self.assertEqual(verdict["result"]["layer"], LAYER)
        self.assertAlmostEqual(verdict["result"]["fps"], 60, delta=.1)
        left = profile.frame_verdict({"frames": 0}, present, 20, valid=False)
        self.assertEqual(left["status"], "inconclusive")

    def test_verdict_is_inconclusive_without_good_data(self):
        present = profile.PresentTimes()
        self.assertEqual(profile.frame_verdict(None, present, 20)["status"], "inconclusive")
        # Enough frames, but most of the run went unsampled.
        present.add(LAYER, latency(steady(10**9, 128)))
        present.add(LAYER, latency(steady(10**9 + 10**10, 128)))
        present.add(LAYER, latency(steady(10**9 + 2 * 10**10, 128)))
        sparse = profile.frame_verdict(None, present, 20)
        self.assertEqual(sparse["status"], "inconclusive")

    def test_two_busy_app_layers_need_an_explicit_layer(self):
        present = profile.PresentTimes()
        video = f"SurfaceView[{PACKAGE}/dev.gpui.mobile.Host](BLAST)#99"
        for layer, offset in [(LAYER, 0), (video, PERIOD // 2)]:
            times = steady(10**9 + offset, 5 * 60)
            for end in range(100, len(times) + 1, 50):
                present.add(layer, latency(times[max(0, end - 128):end]))
        ambiguous = profile.frame_verdict(None, present, 5)
        self.assertEqual(ambiguous["status"], "inconclusive")
        self.assertIn("--layer", ambiguous["reason"])
        chosen = profile.frame_verdict(None, present, 5, layer=video)
        self.assertEqual(chosen["result"]["layer"], video)

    def test_tab_transition_query_targets_exact_marker_and_runs_in_sqlite(self):
        self.assertEqual(profile.TAB_TRANSITION_MARKER, "Graffitty.TabTransition")
        self.assertIn("s.name = 'Graffitty.TabTransition'", profile.TAB_TRANSITION_QUERY)
        self.assertNotIn("dur >= 0", profile.TAB_TRANSITION_QUERY)
        csv_text = run_perfetto_sql(
            sched=healthy_sched(),
            slices=transition_slices([1_500_000, -1, 4_250_000]),
        )
        parsed = profile.parse_tab_transition_csv(csv_text)
        self.assertIsNotNone(parsed)
        self.assertEqual(parsed["bounds"], (TRACE_START, TRACE_END))
        self.assertEqual([s["dur"] for s in parsed["slices"]], [1_500_000, -1, 4_250_000])
        self.assertEqual(parsed["slices"][0]["pid"], 4321)
        self.assertEqual(parsed["slices"][0]["process"], PACKAGE)

    def test_parse_tab_transition_csv_handles_null_markers_and_rejects_malformed(self):
        text = "\n".join([
            "kind,col1,col2,col3,col4,col5",
            f"bounds,{TRACE_START},{TRACE_END},[NULL],[NULL],[NULL]",
            "sched,0,[NULL],[NULL],[NULL],[NULL]",
            f"slice,{TRACE_START + 1000},2000000,[NULL],[NULL],10",
            "",
        ])
        parsed = profile.parse_tab_transition_csv(text)
        self.assertIsNotNone(parsed)
        self.assertEqual(parsed["sched"], {"count": 0, "min_ts": None, "max_ts": None, "max_gap_ns": None})
        self.assertEqual(parsed["slices"][0]["pid"], None)
        self.assertEqual(parsed["slices"][0]["process"], None)

        for bad in (
            "",
            "dur\n1000\n",
            "kind,col1,col2,col3,col4,col5\nunknown,1,2,3,4,5\n",
            "kind,col1,col2,col3,col4,col5\nbounds,not-int,2,,,\n",
            f"kind,col1,col2,col3,col4,col5\nbounds,1,2,,,\nbounds,3,4,,,\n",
            "kind,col1,col2,col3,col4,col5\nslice,1,2\n",
        ):
            self.assertIsNone(profile.parse_tab_transition_csv(bad))

    def test_summarize_tab_transitions_reports_cpu_duration_without_fps(self):
        summary = profile.summarize_tab_transitions([1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 20.0])
        self.assertEqual(summary["status"], "measured")
        self.assertEqual(summary["marker"], "Graffitty.TabTransition")
        self.assertEqual(summary["frames"], 10)
        self.assertEqual(summary["duration_median_ms"], 5.5)
        self.assertEqual(summary["duration_p95_ms"], 20.0)
        self.assertEqual(summary["duration_worst_ms"], 20.0)
        self.assertIn("CPU-side", summary["warning"])
        self.assertNotIn("fps", summary)

        empty = profile.summarize_tab_transitions([])
        self.assertEqual(empty["status"], "inconclusive")
        self.assertEqual(empty["frames"], 0)
        self.assertNotIn("fps", empty)

    def test_perfetto_data_loss_and_ring_buffer_overwrites_are_inconclusive(self):
        base_slices = transition_slices([2_000_000, 4_000_000, 6_000_000])
        # Historical boot-time overrun (end == begin) must NOT cause a false positive.
        clean_csv = run_perfetto_sql(
            sched=healthy_sched(),
            stats=[
                ("ftrace_cpu_overrun_begin", 0, "info", 5),
                ("ftrace_cpu_overrun_end", 0, "info", 5),
                ("traced_buf_chunks_overwritten", 0, "info", 0),
            ],
            slices=base_slices,
        )
        clean = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(clean_csv))
        self.assertEqual(clean["status"], "measured")
        self.assertEqual(clean["frames"], 3)
        self.assertNotIn("fps", clean)

        # Ring buffer overwrite (even with severity='info') means earliest trace range was lost.
        wrapped_csv = run_perfetto_sql(
            sched=healthy_sched(),
            stats=[("traced_buf_chunks_overwritten", 0, "info", 12)],
            slices=base_slices,
        )
        wrapped = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(wrapped_csv))
        self.assertEqual(wrapped["status"], "inconclusive")
        self.assertIn("traced_buf_chunks_overwritten[0]=12", wrapped["reason"])
        self.assertNotIn("duration_median_ms", wrapped)
        self.assertNotIn("fps", wrapped)

        # Kernel ftrace CPU overrun during the trace (end > begin) is data loss.
        overrun_csv = run_perfetto_sql(
            sched=healthy_sched(),
            stats=[
                ("ftrace_cpu_overrun_begin", 2, "info", 5),
                ("ftrace_cpu_overrun_end", 2, "info", 8),
            ],
            slices=base_slices,
        )
        overrun = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(overrun_csv))
        self.assertEqual(overrun["status"], "inconclusive")
        self.assertIn("ftrace_cpu_overrun[2]=3", overrun["reason"])
        self.assertNotIn("duration_worst_ms", overrun)

        # Generic Perfetto data_loss stat invalidates the trace.
        loss_csv = run_perfetto_sql(
            sched=healthy_sched(),
            stats=[("traced_buf_trace_writer_packet_loss", 0, "data_loss", 4)],
            slices=base_slices,
        )
        loss = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(loss_csv))
        self.assertEqual(loss["status"], "inconclusive")
        self.assertIn("traced_buf_trace_writer_packet_loss[0]=4", loss["reason"])

    def test_missing_ftrace_ranges_are_detected_without_false_positives(self):
        base_slices = transition_slices([2_000_000, 3_000_000, 5_000_000], start=TRACE_START + 8 * 10**9)

        # Leading 6s missing from ftrace while trace_bounds spans full 20s.
        leading_csv = run_perfetto_sql(
            sched=healthy_sched(start=TRACE_START + 6 * 10**9, end=TRACE_END),
            slices=base_slices,
        )
        leading = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(leading_csv))
        self.assertEqual(leading["status"], "inconclusive")
        self.assertTrue(any("leading ftrace gap" in item for item in leading["missing_ranges"]))
        self.assertNotIn("duration_median_ms", leading)

        # Trailing 5s missing from ftrace.
        trailing_csv = run_perfetto_sql(
            sched=healthy_sched(start=TRACE_START, end=TRACE_END - 5 * 10**9),
            slices=base_slices,
        )
        trailing = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(trailing_csv))
        self.assertEqual(trailing["status"], "inconclusive")
        self.assertTrue(any("trailing ftrace gap" in item for item in trailing["missing_ranges"]))

        # Interior 3.5s ftrace blackout where no CPU has an active slice.
        blackout_sched = (
            healthy_sched(start=TRACE_START, end=TRACE_START + 7 * 10**9)
            + healthy_sched(start=TRACE_START + 11 * 10**9, end=TRACE_END)
        )
        interior_csv = run_perfetto_sql(sched=blackout_sched, slices=base_slices)
        interior = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(interior_csv))
        self.assertEqual(interior["status"], "inconclusive")
        self.assertTrue(any("interior ftrace gap" in item for item in interior["missing_ranges"]))

        # A continuous 4s active slice on CPU 0 is NOT a blackout gap.
        continuous_sched = (
            healthy_sched(start=TRACE_START, end=TRACE_START + 7 * 10**9)
            + [(TRACE_START + 7 * 10**9, 4 * 10**9, 0, 1)]
            + healthy_sched(start=TRACE_START + 11 * 10**9, end=TRACE_END)
        )
        continuous_csv = run_perfetto_sql(sched=continuous_sched, slices=base_slices)
        continuous = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(continuous_csv))
        self.assertEqual(continuous["status"], "measured")

        # An atrace-only trace (no sched_slice) is not falsely rejected for empty sched.
        atrace_only_csv = run_perfetto_sql(sched=[], slices=base_slices)
        atrace_only = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(atrace_only_csv))
        self.assertEqual(atrace_only["status"], "measured")

    def test_unfinished_and_overlapping_tab_transition_slices_prevent_false_conclusions(self):
        # Mid-trace unfinished slice followed by a later slice on the same track -> lost end event.
        mid_unfinished_csv = run_perfetto_sql(
            sched=healthy_sched(),
            slices=transition_slices([2_000_000, -1, 4_000_000]),
        )
        mid_unfinished = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(mid_unfinished_csv))
        self.assertEqual(mid_unfinished["status"], "inconclusive")
        self.assertEqual(mid_unfinished["unfinished_frames"], 1)
        self.assertIn("missing end event", mid_unfinished["reason"])
        self.assertNotIn("duration_worst_ms", mid_unfinished)

        # Only unfinished slices -> inconclusive with explicit unfinished count.
        only_unfinished_csv = run_perfetto_sql(
            sched=healthy_sched(),
            slices=[(1, TRACE_END - 5_000_000, -1, profile.TAB_TRANSITION_MARKER, 10, 0)],
        )
        only_unfinished = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(only_unfinished_csv))
        self.assertEqual(only_unfinished["status"], "inconclusive")
        self.assertEqual(only_unfinished["frames"], 0)
        self.assertEqual(only_unfinished["unfinished_frames"], 1)

        # Tail unfinished slice that already ran longer than reported worst (40ms > 5ms) -> inconclusive.
        long_tail_csv = run_perfetto_sql(
            sched=healthy_sched(),
            slices=transition_slices([2_000_000, 5_000_000]) + [
                (99, TRACE_END - 40_000_000, -1, profile.TAB_TRANSITION_MARKER, 10, 0),
            ],
        )
        long_tail = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(long_tail_csv))
        self.assertEqual(long_tail["status"], "inconclusive")
        self.assertIn("worst duration is unknown", long_tail["reason"])

        # Tiny tail cutoff at trace end (3ms <= worst 8ms and <= 50ms) stays measured but warns explicitly.
        tiny_tail_csv = run_perfetto_sql(
            sched=healthy_sched(),
            slices=transition_slices([2_000_000, 8_000_000]) + [
                (99, TRACE_END - 3_000_000, -1, profile.TAB_TRANSITION_MARKER, 10, 0),
            ],
        )
        tiny_tail = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(tiny_tail_csv))
        self.assertEqual(tiny_tail["status"], "measured")
        self.assertEqual(tiny_tail["frames"], 2)
        self.assertEqual(tiny_tail["unfinished_frames"], 1)
        self.assertIn("tail-truncated", tiny_tail["warning"])

        # Overlapping Graffitty.TabTransition slices on one track -> inconclusive.
        overlap_csv = run_perfetto_sql(
            sched=healthy_sched(),
            slices=[
                (1, TRACE_START + 1_000_000_000, 10_000_000, profile.TAB_TRANSITION_MARKER, 10, 0),
                (2, TRACE_START + 1_005_000_000, 10_000_000, profile.TAB_TRANSITION_MARKER, 10, 0),
            ],
        )
        overlap = profile.evaluate_tab_transition_trace(profile.parse_tab_transition_csv(overlap_csv))
        self.assertEqual(overlap["status"], "inconclusive")
        self.assertIn("overlapping", overlap["reason"])

    def test_process_restart_and_package_mismatch_are_rejected(self):
        # Two PIDs of the same package (process restarted mid-trace) -> inconclusive.
        restart_csv = run_perfetto_sql(
            sched=healthy_sched(),
            processes=((1, 4321, PACKAGE), (2, 9876, PACKAGE)),
            threads=((1, 4321, "RenderThread", 1), (2, 9876, "RenderThread", 2)),
            tracks=((10, 1), (20, 2)),
            slices=(
                transition_slices([2_000_000, 3_000_000], track_id=10, base_id=1)
                + transition_slices([4_000_000], start=TRACE_START + 10 * 10**9, track_id=20, base_id=10)
            ),
        )
        restart = profile.evaluate_tab_transition_trace(
            profile.parse_tab_transition_csv(restart_csv), package=PACKAGE,
        )
        self.assertEqual(restart["status"], "inconclusive")
        self.assertIn("multiple processes", restart["reason"])
        self.assertNotIn("duration_median_ms", restart)

        # Two packages in one trace: unfiltered is inconclusive, explicit --package selects only one.
        two_apps_csv = run_perfetto_sql(
            sched=healthy_sched(),
            processes=((1, 4321, PACKAGE), (2, 7777, "com.graffitty.bench")),
            threads=((1, 4321, "RenderThread", 1), (2, 7777, "RenderThread", 2)),
            tracks=((10, 1), (20, 2)),
            slices=(
                transition_slices([2_000_000, 4_000_000], track_id=10, base_id=1)
                + transition_slices([50_000_000], start=TRACE_START + 10 * 10**9, track_id=20, base_id=10)
            ),
        )
        parsed_two = profile.parse_tab_transition_csv(two_apps_csv)
        unfiltered = profile.evaluate_tab_transition_trace(parsed_two)
        self.assertEqual(unfiltered["status"], "inconclusive")
        filtered = profile.evaluate_tab_transition_trace(parsed_two, package=PACKAGE)
        self.assertEqual(filtered["status"], "measured")
        self.assertEqual(filtered["frames"], 2)
        self.assertEqual(filtered["duration_worst_ms"], 4.0)
        self.assertEqual(filtered["process"], PACKAGE)
        self.assertEqual(filtered["pid"], 4321)

        wrong_pkg = profile.evaluate_tab_transition_trace(parsed_two, package="com.example.other")
        self.assertEqual(wrong_pkg["status"], "inconclusive")
        self.assertEqual(wrong_pkg["frames"], 0)
        self.assertIn("com.example.other", wrong_pkg["reason"])

    def test_companion_capture_report_gates_invalid_foreground_and_short_traces(self):
        with tempfile.TemporaryDirectory() as tmp:
            capture_dir = Path(tmp)
            trace = capture_dir / "trace.pftrace"
            trace.write_bytes(b"fake-perfetto")
            valid_csv = run_perfetto_sql(
                sched=healthy_sched(),
                slices=transition_slices([2_000_000, 4_000_000, 6_000_000]),
            )

            def fake_run(cmd, **kwargs):
                return subprocess.CompletedProcess(cmd, 0, stdout=valid_csv, stderr="")

            # Invalid foreground interval in sibling report.json must invalidate offline analysis.
            (capture_dir / "report.json").write_text(json.dumps({
                "package": PACKAGE, "pid": 4321, "seconds": 20, "valid_foreground_interval": False,
            }))
            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                invalid_fg = profile.analyze_tab_transition_trace(trace)
            self.assertEqual(invalid_fg["status"], "inconclusive")
            self.assertIn("foreground", invalid_fg["reason"])
            self.assertNotIn("duration_median_ms", invalid_fg)

            # Corrupt companion report.json next to trace.pftrace must not silently pass.
            (capture_dir / "report.json").write_text("{corrupt json")
            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                corrupt_res = profile.analyze_tab_transition_trace(trace)
            self.assertEqual(corrupt_res["status"], "inconclusive")
            self.assertIn("report.json", corrupt_res["reason"])

            # Trace covering only 10s of a 20s capture is a missing trace range.
            short_csv = run_perfetto_sql(
                bounds=(TRACE_START, TRACE_START + 10 * 10**9),
                sched=healthy_sched(start=TRACE_START, end=TRACE_START + 10 * 10**9),
                slices=transition_slices([2_000_000, 4_000_000]),
            )
            (capture_dir / "report.json").write_text(json.dumps({
                "package": PACKAGE, "pid": 4321, "seconds": 20, "valid_foreground_interval": True,
            }))
            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run",
                                      return_value=subprocess.CompletedProcess([], 0, stdout=short_csv, stderr="")):
                short_res = profile.analyze_tab_transition_trace(trace)
            self.assertEqual(short_res["status"], "inconclusive")
            self.assertIn("10.00s of 20s", short_res["reason"])

            # PID mismatch vs sibling report.json -> inconclusive.
            (capture_dir / "report.json").write_text(json.dumps({
                "package": PACKAGE, "pid": 9999, "seconds": 20, "valid_foreground_interval": True,
            }))
            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                wrong_pid = profile.analyze_tab_transition_trace(trace)
            self.assertEqual(wrong_pid["status"], "inconclusive")
            self.assertIn("pid 4321", wrong_pid["reason"])

            # Matching valid sibling report.json succeeds.
            (capture_dir / "report.json").write_text(json.dumps({
                "package": PACKAGE, "pid": 4321, "seconds": 20, "valid_foreground_interval": True,
            }))
            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                ok_res = profile.analyze_tab_transition_trace(trace)
            self.assertEqual(ok_res["status"], "measured")
            self.assertEqual(ok_res["frames"], 3)
            self.assertEqual(ok_res["trace_span_seconds"], 20.0)
            self.assertNotIn("fps", ok_res)

    def test_analyze_tab_transition_trace_uses_safe_argv_and_handles_missing_or_errors(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            missing = profile.analyze_tab_transition_trace(tmp_dir / "missing.pftrace")
            self.assertEqual(missing["status"], "inconclusive")
            self.assertEqual(missing["frames"], 0)
            self.assertNotIn("fps", missing)

            trace = tmp_dir / "-weird;echo pwned.pftrace"
            trace.write_bytes(b"fake-perfetto")
            with mock.patch.object(profile.shutil, "which", return_value=None), \
                    mock.patch.object(profile.subprocess, "run") as run_mock:
                no_tool = profile.analyze_tab_transition_trace(trace)
            self.assertEqual(no_tool["status"], "inconclusive")
            self.assertEqual(no_tool["frames"], 0)
            self.assertNotIn("fps", no_tool)
            run_mock.assert_not_called()

            seen = {}
            valid_csv = run_perfetto_sql(
                sched=healthy_sched(),
                slices=transition_slices([1_000_000, 3_000_000, 9_000_000]),
            )

            def fake_run(cmd, **kwargs):
                seen["cmd"] = cmd
                seen["kwargs"] = kwargs
                seen["sql"] = Path(cmd[2]).read_text()
                return subprocess.CompletedProcess(cmd, 0, stdout=valid_csv, stderr="")

            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                measured = profile.analyze_tab_transition_trace(trace)

            self.assertEqual(measured["status"], "measured")
            self.assertEqual(measured["marker"], "Graffitty.TabTransition")
            self.assertEqual(measured["frames"], 3)
            self.assertEqual(measured["duration_median_ms"], 3.0)
            self.assertEqual(measured["duration_p95_ms"], 9.0)
            self.assertEqual(measured["duration_worst_ms"], 9.0)
            self.assertNotIn("fps", measured)
            self.assertEqual(seen["cmd"][0], "/usr/local/bin/trace_processor_shell")
            self.assertEqual(seen["cmd"][1], "-q")
            self.assertEqual(seen["cmd"][3:], ["--", str(trace)])
            self.assertFalse(seen["kwargs"].get("shell", False))
            self.assertEqual(seen["kwargs"].get("encoding"), "utf-8")
            self.assertEqual(seen["kwargs"].get("errors"), "replace")
            self.assertEqual(seen["sql"], profile.TAB_TRANSITION_QUERY)

            empty_csv = run_perfetto_sql(sched=healthy_sched(), slices=[])
            for outcome in (
                subprocess.CompletedProcess([], 2, stdout="", stderr="corrupt trace\n"),
                subprocess.CompletedProcess([], 0, stdout=empty_csv, stderr=""),
                subprocess.CompletedProcess([], 0, stdout="unexpected\n", stderr=""),
            ):
                with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                        mock.patch.object(profile.subprocess, "run", return_value=outcome):
                    res = profile.analyze_tab_transition_trace(trace)
                self.assertEqual(res["status"], "inconclusive")
                self.assertEqual(res["frames"], 0)
                self.assertNotIn("fps", res)

            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=subprocess.TimeoutExpired("tp", 1)):
                timed_out = profile.analyze_tab_transition_trace(trace, timeout=1)
            self.assertEqual(timed_out["status"], "inconclusive")
            self.assertNotIn("fps", timed_out)

    def test_cli_analyze_trace_offline_and_preserves_existing_device_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            trace = tmp_dir / "trace.pftrace"
            trace.write_bytes(b"fake")
            out_dir = tmp_dir / "capture"
            out_dir.mkdir()
            (out_dir / "report.json").write_text('{"existing": true}\n')

            stdout = io.StringIO()
            fake_summary = profile.summarize_tab_transitions([2.5, 5.0])
            with mock.patch.object(profile, "analyze_tab_transition_trace", return_value=fake_summary) as analyze_mock, \
                    mock.patch.object(profile, "analyze_about_trace", return_value={"status": "inconclusive"}), \
                    mock.patch.object(profile.subprocess, "check_output") as adb_mock, \
                    contextlib.redirect_stdout(stdout):
                profile.main(["--analyze-trace", str(trace), "--package", PACKAGE, "--output", str(out_dir)])

            analyze_mock.assert_called_once_with(trace, None, package=PACKAGE)
            adb_mock.assert_not_called()
            emitted = json.loads(stdout.getvalue())
            self.assertEqual(emitted["trace"], str(trace))
            self.assertEqual(emitted["tab_transition"]["status"], "measured")
            self.assertNotIn("fps", emitted["tab_transition"])
            self.assertEqual(json.loads((out_dir / "tab-transition-report.json").read_text()), emitted)
            self.assertEqual(json.loads((out_dir / "report.json").read_text()), {"existing": True})

            for bad_argv in (
                ["--analyze-trace", str(trace), "--serial", "emulator-5554"],
                ["--analyze-trace", str(trace), "--present-times"],
                ["--analyze-trace", str(trace), "--cpu"],
                ["--analyze-trace", str(trace), "--seconds", "10"],
                ["--analyze-trace", str(trace), "--layer", " "],
                ["--analyze-trace", str(trace), "--package", "not_a_package"],
                ["--serial", "emulator-5554", "--output", str(out_dir), "--trace-processor", "/bin/true"],
                ["--serial", "emulator-5554"],
                ["--output", str(out_dir)],
            ):
                with contextlib.redirect_stderr(io.StringIO()):
                    with self.assertRaises(SystemExit) as ctx:
                        profile.main(bad_argv)
                self.assertEqual(ctx.exception.code, 2)


class TransitionPresentationTest(unittest.TestCase):
    """Tab-transition frame rate from SurfaceFlinger timestamps mapped onto the trace clock."""

    def test_capture_keeps_raw_times_baseline_and_sampled_range(self):
        present = profile.PresentTimes()
        old = steady(10**9, 128)
        present.sample(LAYER, latency(old), uptime_ns=3 * 10**9)
        # A full ring that no longer reaches the baseline may have lost frames.
        later = steady(old[-1] + 200 * PERIOD, 128)
        present.sample(LAYER, latency(later), uptime_ns=6 * 10**9)
        present.sample("SurfaceView[com.graffitty.client/Idle]#2", latency([]), uptime_ns=6 * 10**9)
        doc = present.export(CAPTURE, PACKAGE, PID)
        self.assertEqual(doc["present_clock"], "CLOCK_MONOTONIC")
        self.assertEqual(doc["sample_clock"], "CLOCK_BOOTTIME")
        layers, why = profile._present_layers(json.loads(json.dumps(doc)))
        self.assertIsNone(why)
        by_name = {item["layer"]: item for item in layers}
        self.assertEqual(by_name[LAYER]["baseline_ns"], old[-1])
        self.assertEqual(by_name[LAYER]["covered_until_ns"], 6 * 10**9)
        self.assertEqual(by_name[LAYER]["present_times_ns"], later)
        self.assertEqual(by_name[LAYER]["gaps"], [[old[-1], later[0]]])
        idle = by_name["SurfaceView[com.graffitty.client/Idle]#2"]
        self.assertEqual((idle["present_times_ns"], idle["covered_until_ns"]), ([], 6 * 10**9),
                         "a quiet layer is still listed, so it can rule itself out")

    def test_uptime_prefix_is_split_from_the_dump(self):
        dump = latency(steady(10**9, 3))
        self.assertEqual(profile.split_uptime("12345.67 99999.01\n" + dump), (12_345_670_000_000, dump))
        self.assertEqual(profile.split_uptime(dump), (None, dump))
        self.assertEqual(profile.split_uptime("cat: /proc/uptime: denied\n" + dump)[0], None)

    def test_clock_query_runs_in_sqlite_and_rejects_malformed_output(self):
        clocks = profile.parse_clock_csv(run_clock_sql(snapshots() + [(TRACE_START, 1, 42)]))
        self.assertEqual(sorted(clocks), [profile.CLOCK_MONOTONIC_ID, profile.CLOCK_BOOTTIME_ID])
        self.assertEqual(clocks[profile.CLOCK_MONOTONIC_ID][0], (TRACE_START + 10**6, TRACE_START + 10**6 - SUSPENDED))
        self.assertIsNone(profile.parse_clock_csv("kind,ts\nclock,1\n"))
        self.assertIsNone(profile.parse_clock_csv("kind,ts,clock_id,clock_value\nclock,1,9,2\n"))
        self.assertIsNone(profile.parse_clock_csv("kind,ts,clock_id,clock_value\nclock,x,3,2\n"))

    def test_bursts_split_on_idle_and_only_their_frames_count(self):
        bursts = profile.transition_bursts([{"ts": t, "dur": 3_000_000} for t in (0, 20_000_000, 600_000_000)])
        self.assertEqual(bursts, [(0, 23_000_000), (600_000_000, 603_000_000)])
        idle = steady(BURSTS[0] + 900_000_000, 3, step=500_000_000)  # cursor blinks between switches
        doc = present_doc(layer_entry(frames=burst_frames() + idle))
        result = presentation(doc)
        self.assertEqual(result["status"], "measured", result.get("reason"))
        self.assertEqual((result["layer"], result["transitions"]), (LAYER, 2))
        self.assertEqual(result["presented_frames"], 2 * (BURST_SLICES + 1))
        self.assertEqual(result["intervals"], 2 * BURST_SLICES)
        self.assertAlmostEqual(result["fps"], 60, delta=0.1)
        self.assertEqual((result["intervals_over_33ms"], result["missed_vsyncs"]), (0, 0))
        self.assertAlmostEqual(result["interval_max_ms"], PERIOD / 1e6, delta=0.01)

    def test_a_stall_inside_a_transition_is_measured(self):
        frames = burst_frames()
        frames = [t + (50_000_000 if t > BURSTS[1] + 100_000_000 else 0) for t in frames]
        result = presentation(present_doc(layer_entry(frames=frames)))
        self.assertEqual(result["status"], "measured", result.get("reason"))
        self.assertEqual(result["missed_vsyncs"], 1)
        self.assertAlmostEqual(result["interval_max_ms"], PERIOD / 1e6 + 50, delta=0.01)

    def test_clock_mapping_must_be_proven(self):
        disagree = presentation(clocks=snapshots(monotonic_skew=5_000_000))
        self.assertEqual(disagree["status"], "inconclusive")
        self.assertIn("disagree", disagree["reason"])
        early_only = snapshots(stamps=(TRACE_START + 10**6,))
        one_side = presentation(clocks=early_only)
        self.assertIn("do not bracket", one_side["reason"])
        # Continuous scheduling shows there was no suspend after the snapshot.
        awake = [(ts, 100_000_000, 0, 1) for ts in range(TRACE_START, TRACE_END, 100_000_000)]
        self.assertEqual(presentation(clocks=early_only, sched=awake)["status"], "measured")
        none = presentation(clocks=[(ts, 6, v) for ts, cid, v in snapshots() if cid == 6])
        self.assertIn("no CLOCK_MONOTONIC clock snapshot", none["reason"])
        # Read as if MONOTONIC were the trace clock, the frames miss every burst.
        unmapped = presentation(clocks=[(ts, cid, ts) for ts, cid, _ in snapshots()])
        self.assertEqual(unmapped["status"], "inconclusive")

    def test_mixed_captures_are_refused(self):
        cases = {
            "different captures": {"report": capture_report(capture="other")},
            "different app process": {"doc": present_doc(pid=999)},
            "expected pid 999": {"report": capture_report(pid=999)},
            "clocks other than": {"doc": {**present_doc(), "present_clock": "CLOCK_REALTIME"}},
            "malformed": {"doc": {**present_doc(), "layers": "x"}},
            "unsorted or repeated": {"doc": present_doc(layer_entry(frames=[BURSTS[0] + 10**7] * 2))},
            "lists layer": {"doc": present_doc(layer_entry(frames=burst_frames()), layer_entry())},
        }
        for needle, kwargs in cases.items():
            result = presentation(**kwargs)
            self.assertEqual(result["status"], "inconclusive", needle)
            self.assertIn(needle.strip(), result["reason"])
            self.assertNotIn("fps", result)
        tab_bad = profile.evaluate_presentation(
            profile.parse_tab_transition_csv(run_perfetto_sql(sched=healthy_sched(), slices=burst_slices())),
            {}, present_doc(), None, {"status": "inconclusive", "reason": "x"})
        self.assertIn("tab transition slices are inconclusive", tab_bad["reason"])
        no_report = profile.evaluate_presentation(
            profile.parse_tab_transition_csv(run_perfetto_sql(sched=healthy_sched(), slices=burst_slices())),
            {}, present_doc(), None, {"status": "measured", "pid": PID, "process": PACKAGE, "unfinished_frames": 0})
        self.assertIn("report.json", no_report["reason"])
        missing = profile.evaluate_presentation(None, None, None, None, {})
        self.assertIn("--present-times", missing["reason"])

    def test_overlapping_layers_need_an_explicit_layer(self):
        video = f"SurfaceView[{PACKAGE}/dev.gpui.mobile.Host](BLAST)#99"
        both = present_doc(layer_entry(frames=burst_frames()),
                           layer_entry(video, frames=[t + PERIOD // 2 for t in burst_frames()]))
        ambiguous = presentation(both)
        self.assertEqual(ambiguous["status"], "inconclusive")
        self.assertIn("--layer", ambiguous["reason"])
        self.assertEqual(ambiguous["layers"], sorted([LAYER, video]))
        self.assertEqual(presentation(both, layer=video)["layer"], video)
        self.assertIn("not in present-times.json", presentation(both, layer="SurfaceView[x]#1")["reason"])
        # A quiet second layer is fine, but only if it was watched the whole time.
        quiet = presentation(present_doc(layer_entry(frames=burst_frames()), layer_entry(video)))
        self.assertEqual((quiet["status"], quiet["layer"]), ("measured", LAYER))
        late = layer_entry(video, baseline=BURSTS[1] - 10**6)
        unwatched = presentation(present_doc(layer_entry(frames=burst_frames()), late))
        self.assertIn("was not sampled across transition 1; choose the app layer with --layer", unwatched["reason"])
        self.assertEqual(presentation(present_doc(layer_entry(frames=burst_frames()), late), layer=LAYER)["status"], "measured")

    def test_unsampled_or_lost_ranges_are_refused(self):
        frames = burst_frames()
        cases = {
            "not sampled across transition 1": layer_entry(frames=frames, baseline=BURSTS[0] + 10**6),
            "not sampled across transition 2": layer_entry(frames=frames, covered=BURSTS[1] + 450_000_000),
            "not sampled across transition 1 ": layer_entry(frames=frames, covered=None),
            "lost frames during transition 2": layer_entry(frames=frames, gaps=[(BURSTS[1] + 10**8, BURSTS[1] + 2 * 10**8)]),
        }
        for needle, entry in cases.items():
            result = presentation(present_doc(entry))
            self.assertEqual(result["status"], "inconclusive", needle)
            self.assertIn(needle.strip(), result["reason"])
        # A gap between transitions and an empty-ring baseline are harmless.
        between = layer_entry(frames=frames, baseline=0, gaps=[(BURSTS[0] + 10**9, BURSTS[0] + 2 * 10**9)])
        self.assertEqual(presentation(present_doc(between))["status"], "measured")

    def test_too_few_frames_or_a_truncated_transition_are_refused(self):
        sparse = presentation(present_doc(layer_entry(frames=burst_frames()[:BURST_SLICES + 2])))
        self.assertIn("transition 2 presented 1 frame(s)", sparse["reason"])
        short = presentation(present_doc(layer_entry(frames=burst_frames(starts=BURSTS[:1], count=6))),
                             slices=burst_slices(starts=BURSTS[:1], count=5))
        self.assertIn("only 5 frame intervals", short["reason"])
        idle = presentation(present_doc(layer_entry(frames=steady(TRACE_START + 10**9, 3, step=4 * 10**9))))
        self.assertIn("no app layer presented", idle["reason"])
        last = (TRACE_END - 450_000_000,)
        at_end = presentation(present_doc(layer_entry(frames=burst_frames(starts=last), covered=TRACE_END + 10**9)),
                              slices=burst_slices(starts=last))
        self.assertIn("of the trace end", at_end["reason"])

    def test_offline_analysis_runs_both_queries_and_the_cli_passes_the_layer(self):
        transitions = run_perfetto_sql(sched=healthy_sched(), slices=burst_slices())
        clocks = run_clock_sql(snapshots())
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            trace = folder / "trace.pftrace"
            trace.write_bytes(b"fake")
            (folder / "report.json").write_text(json.dumps(capture_report()))
            (folder / "present-times.json").write_text(json.dumps(present_doc()))
            seen = []

            def fake_run(cmd, **kwargs):
                sql = Path(cmd[2]).read_text()
                seen.append((cmd, sql, kwargs))
                return subprocess.CompletedProcess(cmd, 0, stdout=clocks if sql == profile.CLOCK_QUERY else transitions, stderr="")

            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                result = profile.analyze_presentation(trace, layer=LAYER)
            self.assertEqual(result["status"], "measured", result.get("reason"))
            self.assertAlmostEqual(result["fps"], 60, delta=0.1)
            self.assertEqual([sql for _, sql, _ in seen], [profile.TAB_TRANSITION_QUERY, profile.CLOCK_QUERY])
            for cmd, _, kwargs in seen:
                self.assertEqual(cmd[3:], ["--", str(trace)])
                self.assertFalse(kwargs.get("shell", False))

            failing = subprocess.CompletedProcess([], 1, stdout="", stderr="no such table: clock_snapshot\n")
            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=lambda cmd, **kw: failing
                                      if Path(cmd[2]).read_text() == profile.CLOCK_QUERY
                                      else subprocess.CompletedProcess(cmd, 0, stdout=transitions, stderr="")):
                old_processor = profile.analyze_presentation(trace)
            self.assertEqual(old_processor["status"], "inconclusive")
            self.assertIn("clock_snapshot", old_processor["reason"])

            with mock.patch.object(profile, "analyze_tab_transition_trace", return_value={}), \
                    mock.patch.object(profile, "analyze_about_trace", return_value={}), \
                    mock.patch.object(profile, "analyze_presentation", return_value={"status": "x"}) as analyze_mock, \
                    contextlib.redirect_stdout(io.StringIO()) as stdout:
                profile.main(["--analyze-trace", str(trace), "--layer", LAYER])
            analyze_mock.assert_called_once_with(trace, None, package=None, layer=LAYER)
            self.assertEqual(json.loads(stdout.getvalue())["presentation"], {"status": "x"})


ABOUT_START = TRACE_START + 2 * 10**9


def about_frames(frames, *, start=ABOUT_START, step=PERIOD, track_id=10, base_id=5000):
    """Slice rows for About frames: (page ns, dialog ns or None) each, the dialog 1 ms into its page."""
    rows = []
    for i, (page, dialog) in enumerate(frames):
        ts, page_id = start + i * step, base_id + 2 * i
        rows.append((page_id, ts, page, profile.ABOUT_PAGE_MARKER, track_id, 0, None))
        if dialog is not None:
            rows.append((page_id + 1, ts + 1_000_000, dialog, profile.ABOUT_DIALOG_MARKER, track_id, 1, page_id))
    return rows


def about(slices, *, stats=(), report=None, package=None):
    parsed = profile.parse_tab_transition_csv(run_perfetto_sql(
        sched=healthy_sched(), stats=stats, slices=slices, query=profile.ABOUT_QUERY))
    return profile.evaluate_about_trace(parsed, package=package, capture_report=report)


class AboutScrollTest(unittest.TestCase):
    """`Graffitty.AboutPage` with its nested `Graffitty.AboutDialog` (servers/home.rs)."""

    def test_about_query_pairs_each_dialog_with_its_page_in_sqlite(self):
        tab = transition_slices([2_000_000], start=TRACE_START + 10**9, base_id=1)
        stray = [(90, TRACE_START + 9 * 10**9, 5_000_000, "Other", 10, 0, None),
                 (91, TRACE_START + 9 * 10**9 + 10**6, 1_000_000, profile.ABOUT_DIALOG_MARKER, 10, 1, 90)]
        parsed = profile.parse_tab_transition_csv(run_perfetto_sql(
            sched=healthy_sched(), slices=tab + about_frames([(10_000_000, 2_000_000)]) + stray,
            query=profile.ABOUT_QUERY))
        self.assertEqual([(s["ts"], s["dur"]) for s in parsed["slices"]], [(ABOUT_START, 10_000_000)])
        self.assertEqual(parsed["children"], [
            {"ts": ABOUT_START + 10**6, "dur": 2_000_000, "parent_ts": ABOUT_START, "pid": 4321, "track_id": 10},
            {"ts": TRACE_START + 9 * 10**9 + 10**6, "dur": 1_000_000, "parent_ts": None, "pid": 4321, "track_id": 10},
        ])
        # The tab query still sees only its own marker, with its metrics unchanged.
        tab_parsed = profile.parse_tab_transition_csv(run_perfetto_sql(
            sched=healthy_sched(), slices=tab + about_frames([(10_000_000, 2_000_000)])))
        self.assertEqual(tab_parsed["children"], [])
        result = profile.evaluate_tab_transition_trace(tab_parsed)
        self.assertEqual((result["marker"], result["frames"], result["duration_worst_ms"]), (profile.TAB_TRANSITION_MARKER, 1, 2.0))
        self.assertEqual(result["warning"], profile.TAB_TRANSITION_WARNING)

    def test_about_frames_report_page_dialog_and_page_under_the_dialog(self):
        ms = 1_000_000
        result = about(about_frames([(10 * ms, 2 * ms), (12 * ms, 3 * ms), (30 * ms, 4 * ms)]))
        self.assertEqual(result["status"], "measured", result.get("reason"))
        self.assertEqual(result["markers"], [profile.ABOUT_PAGE_MARKER, profile.ABOUT_DIALOG_MARKER])
        self.assertEqual((result["frames"], result["pid"], result["process"]), (3, 4321, PACKAGE))
        self.assertEqual(result["page"], {"duration_median_ms": 12.0, "duration_p95_ms": 30.0, "duration_worst_ms": 30.0})
        self.assertEqual(result["dialog"], {"duration_median_ms": 3.0, "duration_p95_ms": 4.0, "duration_worst_ms": 4.0})
        self.assertEqual(result["under_dialog"], {"duration_median_ms": 9.0, "duration_p95_ms": 26.0, "duration_worst_ms": 26.0})
        self.assertEqual(result["excluded_leading_dialogs"], 0)
        self.assertNotIn("fps", json.dumps(result))

    def test_trace_edges_drop_only_the_cut_frame(self):
        ms = 1_000_000
        # Started between the page's and the dialog's check: a lone first dialog.
        lead = [(4000, ABOUT_START - 10 * ms, 2 * ms, profile.ABOUT_DIALOG_MARKER, 10, 0, None)]
        result = about(lead + about_frames([(10 * ms, 2 * ms)] * 3))
        self.assertEqual((result["status"], result["excluded_leading_dialogs"], result["frames"]), ("measured", 1, 3))
        # Stopped after the dialog ended: the unfinished last page and its dialog are excluded.
        tail_start = TRACE_END - 5 * ms
        tail = [(7000, tail_start, -1, profile.ABOUT_PAGE_MARKER, 10, 0, None),
                (7001, tail_start + ms, 2 * ms, profile.ABOUT_DIALOG_MARKER, 10, 1, 7000)]
        cut = about(about_frames([(10 * ms, 2 * ms)] * 3) + tail)
        self.assertEqual((cut["status"], cut["frames"], cut["unfinished_frames"]), ("measured", 3, 1))
        self.assertIn("Excluded 1 tail-truncated slice", cut["warning"])

    def test_inconsistent_nesting_is_refused(self):
        ms = 1_000_000
        frames = about_frames([(10 * ms, 2 * ms)] * 3)
        late_orphan = [(4000, ABOUT_START + 10**9, 2 * ms, profile.ABOUT_DIALOG_MARKER, 10, 0, None)]
        twice = [(4001, ABOUT_START + 5 * ms, ms, profile.ABOUT_DIALOG_MARKER, 10, 1, 5000)]
        overrun = about_frames([(10 * ms, 2 * ms), (10 * ms, 12 * ms)])
        cases = {
            "outside a Graffitty.AboutPage slice": frames + late_orphan,
            "holds several": frames + twice,
            "has no Graffitty.AboutDialog": about_frames([(10 * ms, 2 * ms), (10 * ms, None), (10 * ms, 2 * ms)]),
            "does not end inside": overrun,
        }
        for needle, slices in cases.items():
            result = about(slices)
            self.assertEqual(result["status"], "inconclusive", needle)
            self.assertIn(needle, result["reason"])
            self.assertNotIn("page", result)

    def test_page_checks_match_the_tab_checks(self):
        frames = about_frames([(10_000_000, 2_000_000)] * 3)
        lost = about(frames, stats=[("traced_buf_chunks_overwritten", None, None, 2)])
        self.assertIn("trace data loss", lost["reason"])
        self.assertIn("no Graffitty.AboutPage slices", about(transition_slices([1_000_000]))["reason"])
        other = about(frames, package="com.example.other")
        self.assertIn("for package com.example.other", other["reason"])
        invalid = about(frames, report={"valid_foreground_interval": False})
        self.assertIn("marked capture invalid", invalid["reason"])

    def test_offline_about_analysis_runs_its_query_safely(self):
        csv_text = run_perfetto_sql(sched=healthy_sched(), slices=about_frames([(10_000_000, 2_000_000)] * 3),
                                    query=profile.ABOUT_QUERY)
        with tempfile.TemporaryDirectory() as tmp:
            trace = Path(tmp) / "trace.pftrace"
            self.assertIn("not found", profile.analyze_about_trace(trace)["reason"])
            trace.write_bytes(b"fake")
            with mock.patch.object(profile.shutil, "which", return_value=None):
                self.assertIn("trace_processor_shell not found", profile.analyze_about_trace(trace)["reason"])
            seen = {}

            def fake_run(cmd, **kwargs):
                seen.update(cmd=cmd, sql=Path(cmd[2]).read_text(), kwargs=kwargs)
                return subprocess.CompletedProcess(cmd, 0, stdout=csv_text, stderr="")

            with mock.patch.object(profile.shutil, "which", return_value="/usr/local/bin/trace_processor_shell"), \
                    mock.patch.object(profile.subprocess, "run", side_effect=fake_run):
                result = profile.analyze_about_trace(trace, package=PACKAGE)
            self.assertEqual((result["status"], result["frames"]), ("measured", 3))
            self.assertEqual(seen["sql"], profile.ABOUT_QUERY)
            self.assertEqual(seen["cmd"][3:], ["--", str(trace)])
            self.assertFalse(seen["kwargs"].get("shell", False))

            with mock.patch.object(profile, "analyze_tab_transition_trace", return_value={"status": "tab"}), \
                    mock.patch.object(profile, "analyze_about_trace", return_value={"status": "about"}) as about_mock, \
                    contextlib.redirect_stdout(io.StringIO()) as stdout:
                profile.main(["--analyze-trace", str(trace), "--package", PACKAGE])
            about_mock.assert_called_once_with(trace, None, package=PACKAGE)
            emitted = json.loads(stdout.getvalue())
            self.assertEqual((emitted["tab_transition"], emitted["about_scroll"]), ({"status": "tab"}, {"status": "about"}))


if __name__ == "__main__":
    unittest.main()
