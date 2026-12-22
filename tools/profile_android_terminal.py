#!/usr/bin/env python3
"""Capture Android scheduling, CPU and frame-rate evidence on a physical device.

The capture excludes screen and terminal contents.

- Keep Graffitty in the foreground and repeat the same workload.
- A report is invalid if the app leaves the foreground or its process changes.
- Treat missing FrameTimeline events as inconclusive. A Vulkan SurfaceView
  may omit them even when busy or dropping frames.
- Frame rate comes from `dumpsys gfxinfo`. GPUI renders into its own
  SurfaceView, so gfxinfo is usually empty. `--present-times` then samples
  SurfaceFlinger presentation timestamps of one app layer. Without enough
  good frames the frame verdict is "inconclusive".
- Tab-transition frame rate: capture with `--present-times`, then run
  `--analyze-trace <output>/trace.pftrace`. Its "presentation" section counts
  only frames presented during `Graffitty.TabTransition` bursts, mapped onto
  the trace clock. Any timestamp it cannot place makes it "inconclusive".
- About scrolling: with About open, scroll it during the capture. The
  "about_scroll" section of `--analyze-trace` gives per-frame construction
  time of the home page, the About dialog and the page under it (CPU only).
"""
import argparse
import csv
import itertools
import json
import math
import os
import re
import shlex
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

PACKAGE = "com.graffitty.client"
PACKAGE_RE = re.compile(r"[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+")
TAB_TRANSITION_MARKER = "Graffitty.TabTransition"
TAB_TRANSITION_COLUMNS = ("kind", "col1", "col2", "col3", "col4", "col5")
# Trace bounds, sched coverage and data-loss rows shared by every slice query.
_TRACE_HEALTH_SQL = """SELECT 'bounds' AS kind,
       CAST(start_ts AS TEXT) AS col1,
       CAST(end_ts AS TEXT) AS col2,
       '' AS col3,
       '' AS col4,
       '' AS col5
FROM trace_bounds
UNION ALL
SELECT 'sched' AS kind,
       CAST(COUNT(*) AS TEXT) AS col1,
       COALESCE(CAST(MIN(ts) AS TEXT), '') AS col2,
       COALESCE(CAST(MAX(ts + CASE WHEN dur > 0 THEN dur ELSE 0 END) AS TEXT), '') AS col3,
       COALESCE(CAST((
           SELECT MAX(ts - prev_end) FROM (
               SELECT ts,
                      MAX(ts + CASE WHEN dur > 0 THEN dur ELSE 0 END) OVER (
                          ORDER BY ts ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                      ) AS prev_end
               FROM sched_slice
           )
           WHERE prev_end IS NOT NULL AND ts > prev_end
       ) AS TEXT), '') AS col4,
       '' AS col5
FROM sched_slice
UNION ALL
SELECT 'loss' AS kind,
       name AS col1,
       COALESCE(CAST(idx AS TEXT), '') AS col2,
       CAST(value AS TEXT) AS col3,
       COALESCE(severity, '') AS col4,
       '' AS col5
FROM stats
WHERE value > 0
  AND (
      (severity = 'data_loss' AND name NOT LIKE '%_begin' AND name NOT LIKE '%_end')
      OR name IN (
          'traced_buf_chunks_overwritten',
          'traced_buf_bytes_overwritten',
          'traced_buf_chunks_discarded',
          'traced_buf_trace_writer_packet_loss',
          'traced_buf_patches_failed',
          'traced_buf_abi_violations',
          'ftrace_packet_dropped',
          'atrace_errors'
      )
  )
UNION ALL
SELECT 'ftrace_delta' AS kind,
       REPLACE(e.name, '_end', '') AS col1,
       COALESCE(CAST(e.idx AS TEXT), '') AS col2,
       CAST(e.value - b.value AS TEXT) AS col3,
       'data_loss' AS col4,
       '' AS col5
FROM stats e
JOIN stats b
  ON b.idx = e.idx
 AND b.name = REPLACE(e.name, '_end', '_begin')
WHERE e.name IN (
          'ftrace_cpu_overrun_end',
          'ftrace_cpu_dropped_events_end',
          'ftrace_cpu_commit_overrun_end'
      )
  AND e.value > b.value"""


def _slice_sql(marker):
    """Rows of every `marker` slice with its process and track."""
    return f"""SELECT 'slice' AS kind,
       CAST(s.ts AS TEXT) AS col1,
       CAST(s.dur AS TEXT) AS col2,
       COALESCE(CAST(p.pid AS TEXT), '') AS col3,
       COALESCE(p.name, '') AS col4,
       CAST(s.track_id AS TEXT) AS col5
FROM slice s
LEFT JOIN thread_track tt ON s.track_id = tt.id
LEFT JOIN thread t ON tt.utid = t.utid
LEFT JOIN process p ON t.upid = p.upid
WHERE s.name = '{marker}'"""


TAB_TRANSITION_QUERY = f"{_TRACE_HEALTH_SQL}\nUNION ALL\n{_slice_sql(TAB_TRANSITION_MARKER)};\n"
# About (frontends/gpui/src/servers/home.rs): while About shows, each home
# frame is one `Graffitty.AboutPage` slice with the About dialog's
# `Graffitty.AboutDialog` nested inside it; the difference is the page under the dialog.
ABOUT_PAGE_MARKER = "Graffitty.AboutPage"
ABOUT_DIALOG_MARKER = "Graffitty.AboutDialog"
ABOUT_WARNING = (
    "CPU-side element construction only (home page and About dialog); excludes server cards, "
    "GPUI layout and paint, GPU and presentation. Not a frame rate."
)
# 'child' rows: col1 dialog ts, col2 dialog dur, col3 parent page ts (empty
# when the parent is not an About page), col4 pid, col5 track.
ABOUT_QUERY = f"""{_TRACE_HEALTH_SQL}
UNION ALL
{_slice_sql(ABOUT_PAGE_MARKER)}
UNION ALL
SELECT 'child' AS kind,
       CAST(c.ts AS TEXT) AS col1,
       CAST(c.dur AS TEXT) AS col2,
       COALESCE(CAST(parent.ts AS TEXT), '') AS col3,
       COALESCE(CAST(p.pid AS TEXT), '') AS col4,
       CAST(c.track_id AS TEXT) AS col5
FROM slice c
LEFT JOIN slice parent ON c.parent_id = parent.id AND parent.name = '{ABOUT_PAGE_MARKER}'
LEFT JOIN thread_track tt ON c.track_id = tt.id
LEFT JOIN thread t ON tt.utid = t.utid
LEFT JOIN process p ON t.upid = p.upid
WHERE c.name = '{ABOUT_DIALOG_MARKER}';
"""
TAB_TRANSITION_WARNING = (
    "CPU-side elapsed slice duration only; does not measure display presentation or FPS."
)
MAX_MISSING_EDGE_SECONDS = 1.0
MAX_MISSING_EDGE_FRACTION = 0.10
MAX_MISSING_EDGE_HARD_SECONDS = 2.0
MAX_SCHED_GAP_SECONDS = 2.0
MAX_TAIL_UNFINISHED_MS = 50.0
MIN_CAPTURE_TRACE_COVERAGE = 0.8
# SurfaceFlinger keeps the last 128 frames of each layer (FrameTracker).
LATENCY_RECORDS = 128
# Pending or unpresented frames report INT64_MAX or 0.
PENDING = 2**63 - 1
MAX_LAYERS = 8
MAX_LAYER_NAME = 512
# A measured run has at least MIN_FRAMES presented frames and MIN_FPS per
# captured second, with intervals covering MIN_COVERAGE of the run.
MIN_FRAMES = 30
MIN_FPS = 10
MIN_COVERAGE = 0.5
# Container layers own no buffers of their own.
CONTAINERS = ("ActivityRecord{", "Task=", "Bounds for", "Background for", "WindowToken{", "Dim Layer", "Splash Screen")
# Raw presentation timestamps saved by `--present-times`, beside trace.pftrace.
PRESENT_TIMES_FILE = "present-times.json"
# SurfaceFlinger present fences signal on CLOCK_MONOTONIC. Each sample is
# preceded by `/proc/uptime` (CLOCK_BOOTTIME, floored to 10 ms).
PRESENT_CLOCK = "CLOCK_MONOTONIC"
SAMPLE_CLOCK = "CLOCK_BOOTTIME"
# Perfetto builtin clock IDs (protos/perfetto/common/builtin_clock.proto).
CLOCK_MONOTONIC_ID = 3
CLOCK_BOOTTIME_ID = 6
CLOCK_COLUMNS = ("kind", "ts", "clock_id", "clock_value")
CLOCK_QUERY = f"""SELECT 'clock' AS kind,
       CAST(ts AS TEXT) AS ts,
       CAST(clock_id AS TEXT) AS clock_id,
       CAST(clock_value AS TEXT) AS clock_value
FROM clock_snapshot
WHERE clock_id IN ({CLOCK_MONOTONIC_ID}, {CLOCK_BOOTTIME_ID})
ORDER BY ts;
"""
# Snapshots of one clock may disagree by read jitter only; more means a suspend.
MAX_CLOCK_SKEW_NS = 1_000_000
# Without snapshots on both sides of the transitions, a continuous sched
# record (no gap longer than this) shows the device did not suspend.
MAX_AWAKE_SCHED_GAP_NS = 250_000_000
# Slices closer than this belong to one transition burst.
BURST_GAP_NS = 250_000_000
# A burst's last frame reaches the display after its last slice ends.
PRESENT_SLACK_NS = 100_000_000
# A frame presented this long before a sample has signalled its fence.
SAMPLE_MARGIN_NS = 50_000_000
MIN_TRANSITION_INTERVALS = 10
PRESENTATION_WARNING = (
    "SurfaceFlinger presentation intervals inside Graffitty.TabTransition bursts only; "
    "excludes idle time between transitions and the latency before each burst's first frame."
)


def parse_latency(text):
    """`dumpsys SurfaceFlinger --latency LAYER`: (refresh ns, present ns list, full buffer)."""
    lines = [line.split() for line in text.splitlines() if line.strip()]
    if not lines or len(lines[0]) != 1 or not lines[0][0].isdigit():
        return None, [], False
    period = int(lines[0][0]) or None
    rows = [row for row in lines[1:] if len(row) == 3 and all(v.isdigit() for v in row)]
    rows = rows[:LATENCY_RECORDS]
    present = [int(row[1]) for row in rows if 0 < int(row[1]) < PENDING]
    return period, present, len(rows) >= LATENCY_RECORDS - 1


def candidate_layers(listing, package, limit=MAX_LAYERS):
    """The app's own buffer layers from `dumpsys SurfaceFlinger --list`, never another app's."""
    found = []
    for name in listing.splitlines():
        name = name.strip()
        if not name or len(name) > MAX_LAYER_NAME or name in found:
            continue
        owned = f"[{package}/" in name or name.startswith(f"{package}/")
        if owned and not name.startswith(CONTAINERS):
            found.append(name)
    return found[:limit]


class PresentTimes:
    """Presentation timestamps per layer, deduplicated across overlapping samples.

    Layers are never merged: each name keeps its own series. A full buffer
    that does not reach the previous sample may have lost frames, so the
    interval across it is a gap, not a stall.
    """

    def __init__(self):
        self.layers = {}
        self.baselines = {}
        self.periods = {}
        # Latest CLOCK_BOOTTIME read just before a valid dump of each layer.
        self.covered = {}

    def sample(self, layer, text, uptime_ns=None):
        """Exclude presentations already in the ring when we first see the layer.

        `uptime_ns` is CLOCK_BOOTTIME read before the dump: every frame
        presented before it is in this ring, an earlier one or a gap.
        """
        period, present, _ = parse_latency(text)
        valid = bool(period or present)
        if layer not in self.baselines:
            if valid:
                self.baselines[layer] = max(present, default=0)
        else:
            self.add(layer, text)
        if valid:
            self.periods[layer] = self.periods.get(layer) or period
            if uptime_ns is not None:
                self.covered[layer] = max(self.covered.get(layer, 0), uptime_ns)

    def add(self, layer, text):
        period, ring, full = parse_latency(text)
        baseline = self.baselines.get(layer)
        present = [t for t in ring if t > (baseline or 0)]
        if not present:
            return
        series = self.layers.setdefault(layer, {"period": period, "times": set(), "gaps": []})
        series["period"] = series["period"] or period
        known = series["times"]
        # A full ring that does not reach back to the newest frame already
        # known (or the baseline) may have lost frames in between.
        newest = max(known) if known else baseline
        fresh = [t for t in present if t not in known]
        if newest is not None and full and fresh and min(ring) > newest:
            series["gaps"].append((newest, min(ring)))
        known.update(fresh)

    def export(self, capture_id, package, pid):
        """`present-times.json`: raw timestamps per layer for `--analyze-trace`."""
        layers = []
        for name in sorted(set(self.baselines) | set(self.layers)):
            series = self.layers.get(name, {"period": None, "times": set(), "gaps": []})
            period = series["period"] or self.periods.get(name)
            layers.append({
                "layer": name,
                "refresh_period_ns": period,
                "baseline_ns": self.baselines.get(name, 0),
                "covered_until_ns": self.covered.get(name),
                "present_times_ns": sorted(series["times"]),
                "gaps": [list(gap) for gap in sorted(set(series["gaps"]))],
            })
        return {"capture_id": capture_id, "package": package, "pid": pid,
                "present_clock": PRESENT_CLOCK, "sample_clock": SAMPLE_CLOCK, "layers": layers}

    def summary(self, layer):
        series = self.layers[layer]
        times = sorted(series["times"])
        gaps = set(series["gaps"])
        intervals = [(b - a) / 1e6 for a, b in itertools.pairwise(times) if (a, b) not in gaps]
        span = (times[-1] - times[0]) / 1e9 if len(times) > 1 else 0.0
        measured = sum(intervals) / 1e3
        period = series["period"]
        row = {"layer": layer, "frames": len(times), "intervals": len(intervals), "gaps": len(gaps),
               "span_seconds": round(span, 3), "measured_seconds": round(measured, 3),
               "refresh_period_ms": round(period / 1e6, 3) if period else None}
        if intervals:
            ordered = sorted(intervals)

            def pick(q):
                return ordered[min(len(ordered) - 1, int(q * len(ordered)))]
            row.update(fps=round(len(intervals) / measured, 2) if measured else None,
                       interval_p50_ms=round(pick(.5), 3), interval_p95_ms=round(pick(.95), 3),
                       interval_max_ms=round(ordered[-1], 3),
                       intervals_over_33ms=sum(i > 1000 / 30 for i in intervals))
            if period:
                row["missed_vsyncs"] = sum(i > 1.5 * period / 1e6 for i in intervals)
        return row


def split_uptime(text):
    """`cat /proc/uptime; dumpsys ...` output: (CLOCK_BOOTTIME ns or None, the rest)."""
    first, _, rest = text.partition("\n")
    match = re.fullmatch(r"(\d+)\.(\d{1,9})(?:\s+\d+\.\d+)?", first.strip())
    if not match:
        return None, text
    whole, fraction = match.groups()
    return int(whole) * 10**9 + int(fraction) * 10 ** (9 - len(fraction)), rest


def parse_gfxinfo(text):
    """The HWUI summary of `dumpsys gfxinfo PACKAGE`; None when it is missing."""
    total = re.search(r"Total frames rendered:\s*(\d+)", text)
    if not total:
        return None
    summary = {"frames": int(total.group(1))}
    janky = re.search(r"Janky frames:\s*(\d+)", text)
    if janky:
        summary["janky_frames"] = int(janky.group(1))
    for name in ["50th", "90th", "95th", "99th"]:
        value = re.search(name + r" percentile:\s*(\d+)ms", text)
        if value:
            summary[f"frame_time_{name}_ms"] = int(value.group(1))
    return summary


def frame_verdict(gfxinfo, present, seconds, layer=None, valid=True):
    """Which source measured the run, or why it is inconclusive. Never guesses a layer."""
    enough = max(MIN_FRAMES, seconds * MIN_FPS)
    report = {"gfxinfo": gfxinfo}
    if present is not None:
        report["layers"] = [present.summary(name) for name in present.layers if layer in (None, name)]
    if not valid:
        return {**report, "status": "inconclusive", "reason": "the app left the foreground or its process changed"}
    if layer is None and gfxinfo and gfxinfo["frames"] >= enough:
        return {**report, "status": "measured", "source": "gfxinfo"}
    if present is None:
        return {**report, "status": "inconclusive", "reason": "gfxinfo is empty; rerun with --present-times"}
    rows = report["layers"]
    good = [row for row in rows if row["frames"] >= enough and row["measured_seconds"] >= MIN_COVERAGE * seconds]
    if not good:
        return {**report, "status": "inconclusive", "reason": "too few presented frames or too much of the run unsampled"}
    if len(good) > 1:
        return {**report, "status": "inconclusive",
                "reason": "several app layers presented frames; choose one with --layer"}
    return {**report, "status": "measured", "source": "surfaceflinger", "result": good[0]}


def _parse_optional_int(raw):
    value = raw.strip()
    if not value or value == "[NULL]":
        return None
    if not re.fullmatch(r"-?\d+", value):
        raise ValueError(f"not an integer: {value!r}")
    return int(value)


def _parse_optional_text(raw):
    value = raw.strip()
    return None if not value or value == "[NULL]" else value


def parse_tab_transition_csv(text):
    """Parse structured CSV from `trace_processor_shell` for `TAB_TRANSITION_QUERY`; None if malformed."""
    rows = [row for row in csv.reader(text.splitlines()) if any(cell.strip() for cell in row)]
    if not rows or tuple(cell.strip() for cell in rows[0]) != TAB_TRANSITION_COLUMNS:
        return None
    parsed = {"bounds": None, "sched": None, "loss": [], "slices": [], "children": []}
    try:
        for row in rows[1:]:
            if len(row) != len(TAB_TRANSITION_COLUMNS):
                return None
            kind, col1, col2, col3, col4, col5 = row
            kind = kind.strip()
            if kind == "bounds":
                if parsed["bounds"] is not None:
                    return None
                start_ts = _parse_optional_int(col1)
                end_ts = _parse_optional_int(col2)
                if start_ts is None or end_ts is None:
                    return None
                parsed["bounds"] = (start_ts, end_ts)
            elif kind == "sched":
                if parsed["sched"] is not None:
                    return None
                count = _parse_optional_int(col1)
                if count is None or count < 0:
                    return None
                parsed["sched"] = {
                    "count": count,
                    "min_ts": _parse_optional_int(col2),
                    "max_ts": _parse_optional_int(col3),
                    "max_gap_ns": _parse_optional_int(col4),
                }
            elif kind in ("loss", "ftrace_delta"):
                name = _parse_optional_text(col1)
                value = _parse_optional_int(col3)
                if not name or value is None:
                    return None
                parsed["loss"].append({
                    "name": name,
                    "idx": _parse_optional_int(col2),
                    "value": value,
                    "severity": _parse_optional_text(col4) or "data_loss",
                })
            elif kind == "slice":
                ts = _parse_optional_int(col1)
                dur = _parse_optional_int(col2)
                track_id = _parse_optional_int(col5)
                if ts is None or dur is None or track_id is None:
                    return None
                parsed["slices"].append({
                    "ts": ts,
                    "dur": dur,
                    "pid": _parse_optional_int(col3),
                    "process": _parse_optional_text(col4),
                    "track_id": track_id,
                })
            elif kind == "child":
                ts = _parse_optional_int(col1)
                dur = _parse_optional_int(col2)
                track_id = _parse_optional_int(col5)
                if ts is None or dur is None or track_id is None:
                    return None
                parsed["children"].append({
                    "ts": ts,
                    "dur": dur,
                    "parent_ts": _parse_optional_int(col3),
                    "pid": _parse_optional_int(col4),
                    "track_id": track_id,
                })
            else:
                return None
    except ValueError:
        return None
    return parsed


def summarize_tab_transitions(durations_ms):
    """Summarize CPU-side elapsed `Graffitty.TabTransition` draw durations; never implies FPS."""
    return summarize_slices(durations_ms, TAB_TRANSITION_MARKER, TAB_TRANSITION_WARNING)


def _durations(ordered):
    p95_index = min(len(ordered) - 1, max(0, math.ceil(0.95 * len(ordered)) - 1))
    return {
        "duration_median_ms": round(statistics.median(ordered), 3),
        "duration_p95_ms": round(ordered[p95_index], 3),
        "duration_worst_ms": round(ordered[-1], 3),
    }


def summarize_slices(durations_ms, marker, warning):
    """Summarize CPU-side elapsed `marker` slice durations; never implies FPS."""
    base = {"marker": marker, "warning": warning}
    valid = [float(d) for d in (durations_ms or ()) if isinstance(d, (int, float)) and not isinstance(d, bool) and math.isfinite(d) and d >= 0]
    if not valid:
        return {**base, "status": "inconclusive", "frames": 0,
                "reason": f"no {marker} slices found in trace"}
    ordered = sorted(valid)
    return {**base, "status": "measured", "frames": len(ordered), **_durations(ordered)}


def load_companion_capture_report(trace_path):
    """Load sibling `report.json` next to `trace.pftrace` when it is a capture report."""
    trace = Path(trace_path)
    if trace.name != "trace.pftrace":
        return None
    report_path = trace.parent / "report.json"
    if not report_path.is_file():
        return None
    try:
        data = json.loads(report_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"_error": "companion report.json could not be parsed"}
    if isinstance(data, dict) and isinstance(data.get("valid_foreground_interval"), bool):
        return data
    return None


def _is_missing_edge_gap(gap_s, trace_span_s):
    return gap_s > MAX_MISSING_EDGE_HARD_SECONDS or (
        gap_s > MAX_MISSING_EDGE_SECONDS and gap_s > MAX_MISSING_EDGE_FRACTION * trace_span_s
    )


def evaluate_tab_transition_trace(parsed, package=None, capture_report=None):
    """Validate trace integrity, coverage, process identity, and summarize `Graffitty.TabTransition`."""
    return evaluate_marker_trace(parsed, TAB_TRANSITION_MARKER, TAB_TRANSITION_WARNING, package, capture_report)


def evaluate_marker_trace(parsed, marker, warning, package=None, capture_report=None):
    """Validate trace integrity, coverage, process identity, and summarize `parsed["slices"]` of `marker`."""
    base = {"marker": marker, "warning": warning}
    if parsed["bounds"] is None:
        return {**base, "status": "inconclusive", "frames": 0, "unfinished_frames": 0,
                "reason": "trace bounds are missing"}
    start_ts, end_ts = parsed["bounds"]
    if end_ts <= start_ts:
        return {**base, "status": "inconclusive", "frames": 0, "unfinished_frames": 0,
                "reason": "trace bounds are empty or invalid"}
    trace_span_s = (end_ts - start_ts) / 1e9
    base["trace_span_seconds"] = round(trace_span_s, 3)

    if capture_report is not None:
        if "_error" in capture_report:
            return {**base, "status": "inconclusive", "frames": 0, "unfinished_frames": 0,
                    "reason": capture_report["_error"]}
        if capture_report.get("valid_foreground_interval") is False:
            return {**base, "status": "inconclusive", "frames": 0, "unfinished_frames": 0,
                    "reason": "companion report.json marked capture invalid (app left foreground or process changed)"}

    all_slices = parsed["slices"]
    report_package = capture_report.get("package") if (capture_report and isinstance(capture_report.get("package"), str)) else None
    target_package = package if package is not None else report_package
    expected_pid = (
        capture_report.get("pid")
        if (capture_report and target_package == report_package
            and isinstance(capture_report.get("pid"), int) and not isinstance(capture_report.get("pid"), bool))
        else None
    )
    slices = [s for s in all_slices if s["process"] == target_package] if target_package is not None else list(all_slices)
    completed_count = sum(1 for s in slices if s["dur"] >= 0)
    unfinished_count = sum(1 for s in slices if s["dur"] < 0)

    data_loss = [
        f"{item['name']}[{item['idx']}]={item['value']}" if item["idx"] is not None else f"{item['name']}={item['value']}"
        for item in parsed["loss"]
        if item["value"] > 0
    ]
    missing_ranges = []
    if capture_report is not None:
        expected_seconds = capture_report.get("seconds")
        if isinstance(expected_seconds, (int, float)) and not isinstance(expected_seconds, bool) and expected_seconds > 0:
            if trace_span_s < MIN_CAPTURE_TRACE_COVERAGE * expected_seconds:
                missing_ranges.append(f"trace spans {trace_span_s:.2f}s of {expected_seconds}s capture")
    sched = parsed["sched"]
    if sched is not None and sched["count"] > 0 and sched["min_ts"] is not None and sched["max_ts"] is not None:
        leading_s = max(0.0, (sched["min_ts"] - start_ts) / 1e9)
        trailing_s = max(0.0, (end_ts - sched["max_ts"]) / 1e9)
        if _is_missing_edge_gap(leading_s, trace_span_s):
            missing_ranges.append(f"leading ftrace gap of {leading_s:.2f}s")
        if _is_missing_edge_gap(trailing_s, trace_span_s):
            missing_ranges.append(f"trailing ftrace gap of {trailing_s:.2f}s")
        if sched["max_gap_ns"] is not None and sched["max_gap_ns"] / 1e9 > MAX_SCHED_GAP_SECONDS:
            missing_ranges.append(f"interior ftrace gap of {sched['max_gap_ns'] / 1e9:.2f}s")

    if data_loss or missing_ranges:
        parts = []
        if data_loss:
            parts.append("trace data loss (" + ", ".join(data_loss) + ")")
        if missing_ranges:
            parts.append("missing trace ranges (" + ", ".join(missing_ranges) + ")")
        result = {**base, "status": "inconclusive", "frames": completed_count, "unfinished_frames": unfinished_count,
                  "reason": "; ".join(parts)}
        if data_loss:
            result["data_loss"] = data_loss
        if missing_ranges:
            result["missing_ranges"] = missing_ranges
        return result

    if not slices:
        if target_package is not None and all_slices:
            seen = sorted({s["process"] or "<unknown>" for s in all_slices})
            reason = f"no {marker} slices for package {target_package} (saw: {', '.join(seen)})"
        else:
            reason = f"no {marker} slices found in trace"
        return {**base, "status": "inconclusive", "frames": 0, "unfinished_frames": 0, "reason": reason}

    processes = sorted(
        {(s["pid"], s["process"]) for s in slices},
        key=lambda item: (item[1] or "", -1 if item[0] is None else item[0]),
    )
    if len(processes) > 1:
        labels = [f"{proc or '<unknown>'}(pid={pid if pid is not None else '?'})" for pid, proc in processes]
        return {
            **base,
            "status": "inconclusive",
            "frames": completed_count,
            "unfinished_frames": unfinished_count,
            "processes": labels,
            "reason": f"{marker} slices span multiple processes ({', '.join(labels)})",
        }
    sole_pid, sole_process = processes[0]
    if expected_pid is not None and sole_pid != expected_pid:
        return {
            **base,
            "status": "inconclusive",
            "frames": completed_count,
            "unfinished_frames": unfinished_count,
            "reason": f"trace slices came from pid {sole_pid}, expected pid {expected_pid} from companion report.json",
        }

    by_track = {}
    for item in slices:
        if item["ts"] < start_ts or item["ts"] > end_ts:
            return {
                **base,
                "status": "inconclusive",
                "frames": completed_count,
                "unfinished_frames": unfinished_count,
                "reason": f"{marker} slice timestamp falls outside trace bounds",
            }
        by_track.setdefault(item["track_id"], []).append(item)

    tail_unfinished = []
    for track_slices in by_track.values():
        track_slices.sort(key=lambda item: (item["ts"], item["dur"]))
        prev_end = None
        saw_unfinished = False
        for item in track_slices:
            if saw_unfinished:
                return {
                    **base,
                    "status": "inconclusive",
                    "frames": completed_count,
                    "unfinished_frames": unfinished_count,
                    "reason": f"unfinished {marker} slice followed by later slice on same track (missing end event)",
                }
            if prev_end is not None and item["ts"] < prev_end:
                return {
                    **base,
                    "status": "inconclusive",
                    "frames": completed_count,
                    "unfinished_frames": unfinished_count,
                    "reason": f"overlapping {marker} slices on one track",
                }
            if item["dur"] < 0:
                saw_unfinished = True
                tail_unfinished.append(item)
            else:
                prev_end = item["ts"] + item["dur"]

    if completed_count == 0:
        return {
            **base,
            "status": "inconclusive",
            "frames": 0,
            "unfinished_frames": unfinished_count,
            "reason": f"only {unfinished_count} unfinished {marker} slice(s) found (truncated trace)",
        }

    durations_ms = [item["dur"] / 1e6 for item in slices if item["dur"] >= 0]
    worst_ms = max(durations_ms)
    if len(tail_unfinished) > 1:
        return {
            **base,
            "status": "inconclusive",
            "frames": completed_count,
            "unfinished_frames": unfinished_count,
            "reason": f"multiple unfinished {marker} slices at trace end",
        }
    if len(tail_unfinished) == 1:
        tail_elapsed_ms = (end_ts - tail_unfinished[0]["ts"]) / 1e6
        if tail_elapsed_ms > MAX_TAIL_UNFINISHED_MS or tail_elapsed_ms > worst_ms:
            return {
                **base,
                "status": "inconclusive",
                "frames": completed_count,
                "unfinished_frames": unfinished_count,
                "reason": (
                    f"unfinished {marker} slice at trace end already elapsed "
                    f"{tail_elapsed_ms:.3f}ms; worst duration is unknown"
                ),
            }

    summary = summarize_slices(durations_ms, marker, warning)
    summary["trace_span_seconds"] = base["trace_span_seconds"]
    summary["unfinished_frames"] = unfinished_count
    if sole_process is not None:
        summary["process"] = sole_process
    if sole_pid is not None:
        summary["pid"] = sole_pid
    if unfinished_count == 1:
        summary["warning"] = f"{warning} Excluded 1 tail-truncated slice at trace end."
    return summary


def evaluate_about_trace(parsed, package=None, capture_report=None):
    """Construction time of About frames: whole page, dialog, and the page under the dialog.

    `parsed` comes from `ABOUT_QUERY`. The page slices pass the same checks as
    tab transitions. Each completed page must hold exactly one dialog. The
    guards open independently, so a trace that starts mid-frame may record
    one dialog before the first page on its track; it is excluded.
    """
    page = evaluate_marker_trace(parsed, ABOUT_PAGE_MARKER, ABOUT_WARNING, package, capture_report)
    base = {"markers": [ABOUT_PAGE_MARKER, ABOUT_DIALOG_MARKER], "warning": page.get("warning", ABOUT_WARNING)}
    for key in ("trace_span_seconds", "process", "pid"):
        if key in page:
            base[key] = page[key]

    def refuse(reason):
        return {**base, "status": "inconclusive", "frames": page.get("frames", 0), "reason": reason}

    if page["status"] != "measured":
        return refuse(page["reason"])
    pid, process = page.get("pid"), page.get("process")
    pages = {(s["track_id"], s["ts"]): s for s in parsed["slices"] if s["pid"] == pid and s["process"] == process}
    first_page = {}
    for track, ts in pages:
        first_page[track] = min(ts, first_page.get(track, ts))
    dialogs, orphans = {}, 0
    for child in sorted(parsed["children"], key=lambda c: c["ts"]):
        if child["pid"] != pid:
            continue
        key = (child["track_id"], child["parent_ts"])
        if key not in pages:
            if child["parent_ts"] is None and orphans == 0 and child["ts"] < first_page.get(child["track_id"], child["ts"] + 1):
                orphans += 1
                continue
            return refuse(f"{ABOUT_DIALOG_MARKER} slice outside a {ABOUT_PAGE_MARKER} slice")
        if key in dialogs:
            return refuse(f"one {ABOUT_PAGE_MARKER} slice holds several {ABOUT_DIALOG_MARKER} slices")
        dialogs[key] = child
    rows = []
    for key, item in sorted(pages.items(), key=lambda kv: kv[0][1]):
        if item["dur"] < 0:
            continue  # the trace-end page the page checks already excluded, and its dialog
        dialog = dialogs.get(key)
        if dialog is None:
            return refuse(f"a completed {ABOUT_PAGE_MARKER} slice has no {ABOUT_DIALOG_MARKER} inside it")
        if dialog["dur"] < 0 or dialog["ts"] < item["ts"] or dialog["ts"] + dialog["dur"] > item["ts"] + item["dur"]:
            return refuse(f"an {ABOUT_DIALOG_MARKER} slice does not end inside its {ABOUT_PAGE_MARKER} slice")
        rows.append((item["dur"] / 1e6, dialog["dur"] / 1e6))
    return {
        **base,
        "status": "measured",
        "frames": len(rows),
        "unfinished_frames": page["unfinished_frames"],
        "excluded_leading_dialogs": orphans,
        "page": _durations(sorted(p for p, _ in rows)),
        "dialog": _durations(sorted(d for _, d in rows)),
        "under_dialog": _durations(sorted(p - d for p, d in rows)),
    }


def resolve_trace_processor(trace_processor=None):
    """Locate an already-installed `trace_processor_shell` without downloading or installing."""
    if trace_processor is None:
        return shutil.which("trace_processor_shell")
    candidate = str(trace_processor).strip()
    if not candidate or "\n" in candidate or "\r" in candidate:
        return None
    path = Path(candidate)
    if path.is_file() and os.access(path, os.X_OK):
        return str(path)
    return shutil.which(candidate) if path.name == candidate else None


def analyze_tab_transition_trace(trace_path, trace_processor=None, timeout=60, package=None):
    """Offline analysis of `Graffitty.TabTransition` slices in a `.pftrace` via `trace_processor_shell`."""
    base = {"marker": TAB_TRANSITION_MARKER, "warning": TAB_TRANSITION_WARNING}
    trace = Path(trace_path)
    if not trace.is_file():
        return {**base, "status": "inconclusive", "frames": 0,
                "reason": f"trace file not found: {trace}"}
    processor = resolve_trace_processor(trace_processor)
    if not processor:
        return {**base, "status": "inconclusive", "frames": 0,
                "reason": "trace_processor_shell not found (offline analysis skipped; no auto-install)"}
    with tempfile.TemporaryDirectory(prefix="graffitty-tp-") as scratch:
        query_file = Path(scratch) / "tab_transition.sql"
        query_file.write_text(TAB_TRANSITION_QUERY)
        try:
            result = subprocess.run(
                [processor, "-q", str(query_file), "--", str(trace)],
                capture_output=True, text=True, encoding="utf-8", errors="replace",
                timeout=timeout, check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return {**base, "status": "inconclusive", "frames": 0,
                    "reason": f"trace_processor_shell failed: {exc}"}
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip().splitlines()
        suffix = f": {detail[0][:160]}" if detail else ""
        return {**base, "status": "inconclusive", "frames": 0,
                "reason": f"trace_processor_shell exited with status {result.returncode}{suffix}"}
    parsed = parse_tab_transition_csv(result.stdout)
    if parsed is None:
        return {**base, "status": "inconclusive", "frames": 0,
                "reason": "unexpected trace_processor_shell output"}
    capture_report = load_companion_capture_report(trace)
    return evaluate_tab_transition_trace(parsed, package=package, capture_report=capture_report)


def _is_int(value):
    return isinstance(value, int) and not isinstance(value, bool)


def parse_clock_csv(text):
    """Parse `CLOCK_QUERY` output: {clock id: [(trace ts, clock value)]}; None if malformed."""
    rows = [row for row in csv.reader(text.splitlines()) if any(cell.strip() for cell in row)]
    if not rows or tuple(cell.strip() for cell in rows[0]) != CLOCK_COLUMNS:
        return None
    clocks = {CLOCK_MONOTONIC_ID: [], CLOCK_BOOTTIME_ID: []}
    try:
        for row in rows[1:]:
            if len(row) != len(CLOCK_COLUMNS) or row[0].strip() != "clock":
                return None
            ts, clock_id, value = (_parse_optional_int(cell) for cell in row[1:])
            if ts is None or value is None or clock_id not in clocks:
                return None
            clocks[clock_id].append((ts, value))
    except ValueError:
        return None
    return clocks


def load_present_times(trace_path):
    """Sibling `present-times.json` of a capture's `trace.pftrace`, if any."""
    trace = Path(trace_path)
    path = trace.parent / PRESENT_TIMES_FILE
    if trace.name != "trace.pftrace" or not path.is_file():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"_error": f"{PRESENT_TIMES_FILE} could not be parsed"}


def _present_layers(doc):
    """Validated layers of a `present-times.json`, or (None, why it cannot be trusted)."""
    bad = (None, f"{PRESENT_TIMES_FILE} is malformed")
    if not isinstance(doc, dict):
        return bad
    if doc.get("present_clock") != PRESENT_CLOCK or doc.get("sample_clock") != SAMPLE_CLOCK:
        return None, f"{PRESENT_TIMES_FILE} uses clocks other than {PRESENT_CLOCK} and {SAMPLE_CLOCK}"
    if not isinstance(doc.get("capture_id"), str) or not isinstance(doc.get("package"), str) or not _is_int(doc.get("pid")):
        return bad
    layers = doc.get("layers")
    if not isinstance(layers, list):
        return bad
    names = set()
    for layer in layers:
        if not isinstance(layer, dict) or not isinstance(layer.get("layer"), str) or not layer["layer"]:
            return bad
        if layer["layer"] in names:
            return None, f"{PRESENT_TIMES_FILE} lists layer {layer['layer']!r} twice"
        names.add(layer["layer"])
        period, baseline, covered = layer.get("refresh_period_ns"), layer.get("baseline_ns"), layer.get("covered_until_ns")
        times, gaps = layer.get("present_times_ns"), layer.get("gaps")
        if period is not None and not (_is_int(period) and period > 0):
            return bad
        if not _is_int(baseline) or baseline < 0 or (covered is not None and not (_is_int(covered) and covered > 0)):
            return bad
        if not isinstance(times, list) or not all(_is_int(t) and baseline < t < PENDING for t in times):
            return bad
        if any(b <= a for a, b in itertools.pairwise(times)):
            return None, f"{PRESENT_TIMES_FILE} has unsorted or repeated timestamps for {layer['layer']!r}"
        if not isinstance(gaps, list) or not all(
                isinstance(g, list) and len(g) == 2 and all(_is_int(v) for v in g) and g[0] < g[1] for g in gaps):
            return bad
    return layers, None


def transition_bursts(slices):
    """[start, end] of each burst: completed slices less than `BURST_GAP_NS` apart."""
    bursts = []
    for item in sorted(slices, key=lambda s: s["ts"]):
        end = item["ts"] + item["dur"]
        if bursts and item["ts"] - bursts[-1][1] < BURST_GAP_NS:
            bursts[-1][1] = max(bursts[-1][1], end)
        else:
            bursts.append([item["ts"], end])
    return [tuple(b) for b in bursts]


def clock_offset(snapshots, need, sched, name):
    """Trace ts minus `name`'s value, proven constant over `need` = (start, end).

    Clocks only drift apart across a suspend. Snapshots on both sides of
    `need` that agree prove there was none; so does a sched record with no
    gap longer than `MAX_AWAKE_SCHED_GAP_NS` covering it. Timestamps outside
    the proven range still map monotonically, so comparisons against `need`
    stay correct.
    """
    if not snapshots:
        return None, f"the trace has no {name} clock snapshot"
    offsets = sorted(ts - value for ts, value in snapshots)
    if offsets[-1] - offsets[0] > MAX_CLOCK_SKEW_NS:
        return None, f"{name} snapshots disagree by {(offsets[-1] - offsets[0]) / 1e6:.3f} ms (did the device suspend?)"
    stamps = [ts for ts, _ in snapshots]
    bracketed = min(stamps) <= need[0] and max(stamps) >= need[1]
    awake = (sched is not None and sched["count"] > 0 and sched["min_ts"] is not None and sched["max_ts"] is not None
             and sched["min_ts"] <= need[0] and sched["max_ts"] >= need[1]
             and (sched["max_gap_ns"] is None or sched["max_gap_ns"] <= MAX_AWAKE_SCHED_GAP_NS))
    if not (bracketed or awake):
        return None, (f"{name} snapshots do not bracket the transitions and the sched record "
                      "does not rule out a suspend")
    return offsets[len(offsets) // 2], None


def evaluate_presentation(parsed, clocks, doc, capture_report, tab_result, layer=None):
    """Presented-frame intervals inside `Graffitty.TabTransition` bursts, or why they are unproven."""
    base = {"source": "surfaceflinger_transition_windows", "warning": PRESENTATION_WARNING}

    def refuse(reason, **extra):
        return {**base, **extra, "status": "inconclusive", "reason": reason}

    if doc is None:
        return refuse(f"no {PRESENT_TIMES_FILE} beside the trace; capture with --present-times")
    if isinstance(doc, dict) and "_error" in doc:
        return refuse(doc["_error"])
    if tab_result.get("status") != "measured":
        return refuse("tab transition slices are inconclusive: " + str(tab_result.get("reason", "")))
    if tab_result.get("unfinished_frames"):
        return refuse("a transition was still running at the trace end")
    layers, why = _present_layers(doc)
    if why:
        return refuse(why)
    # Mixed captures: the timestamps, the report and the trace must name one run.
    if capture_report is None or "_error" in capture_report:
        return refuse(f"report.json from the same capture is needed to match {PRESENT_TIMES_FILE}")
    if not isinstance(capture_report.get("capture_id"), str) or capture_report["capture_id"] != doc["capture_id"]:
        return refuse(f"{PRESENT_TIMES_FILE} and report.json come from different captures")
    pid = tab_result.get("pid")
    if doc["package"] != capture_report.get("package") or doc["pid"] != capture_report.get("pid") or doc["pid"] != pid:
        return refuse(f"{PRESENT_TIMES_FILE} names a different app process than the trace")
    if clocks is None:
        return refuse("the trace has no readable clock snapshots")

    slices = [s for s in parsed["slices"] if s["pid"] == pid and s["process"] == tab_result.get("process") and s["dur"] >= 0]
    windows = [(start, end + PRESENT_SLACK_NS) for start, end in transition_bursts(slices)]
    if not windows:
        return refuse(f"no completed {TAB_TRANSITION_MARKER} slices")
    if windows[-1][1] > parsed["bounds"][1]:
        return refuse(f"the last transition ends within {PRESENT_SLACK_NS // 10**6} ms of the trace end")
    need = (windows[0][0], windows[-1][1])
    mono, why = clock_offset(clocks.get(CLOCK_MONOTONIC_ID, []), need, parsed["sched"], PRESENT_CLOCK)
    if why:
        return refuse(why)
    boot, why = clock_offset(clocks.get(CLOCK_BOOTTIME_ID, []), need, parsed["sched"], SAMPLE_CLOCK)
    if why:
        return refuse(why)

    if layer is not None:
        checked = [item for item in layers if item["layer"] == layer]
        if not checked:
            return refuse(f"layer {layer!r} is not in {PRESENT_TIMES_FILE}")
    else:
        checked = layers
        if not checked:
            return refuse(f"{PRESENT_TIMES_FILE} has no app layers")
    hint = "; choose the app layer with --layer" if layer is None and len(checked) > 1 else ""
    # Every checked layer must be sampled across every window, without a lost range.
    for item in checked:
        name = item["layer"]
        covered_until = item["covered_until_ns"]
        for index, (start, end) in enumerate(windows, 1):
            starts_after = item["baseline_ns"] > 0 and item["baseline_ns"] + mono >= start
            if starts_after or covered_until is None or covered_until + boot - SAMPLE_MARGIN_NS < end:
                return refuse(f"layer {name!r} was not sampled across transition {index}{hint}")
            if any(a + mono < end and b + mono > start for a, b in item["gaps"]):
                return refuse(f"layer {name!r} may have lost frames during transition {index} (its ring buffer overran)")

    presented = {}
    for item in checked:
        mapped = [t + mono for t in item["present_times_ns"]]
        per_window = [[t for t in mapped if start <= t <= end] for start, end in windows]
        if any(per_window):
            presented[item["layer"]] = (item, per_window)
    if len(presented) > 1:
        return refuse("several app layers presented frames during the transitions; choose one with --layer",
                      layers=sorted(presented))
    if not presented:
        return refuse("no app layer presented frames during the transitions")
    (item, per_window), = presented.values()
    for index, frames in enumerate(per_window, 1):
        if len(frames) < 2:
            return refuse(f"transition {index} presented {len(frames)} frame(s) on {item['layer']!r}; too few to measure")
    intervals = [(b - a) / 1e6 for frames in per_window for a, b in itertools.pairwise(frames)]
    if len(intervals) < MIN_TRANSITION_INTERVALS:
        return refuse(f"only {len(intervals)} frame intervals inside transitions; need {MIN_TRANSITION_INTERVALS}")
    ordered = sorted(intervals)

    def pick(q):
        return ordered[min(len(ordered) - 1, int(q * len(ordered)))]
    period = item["refresh_period_ns"]
    result = {
        **base, "status": "measured", "layer": item["layer"], "transitions": len(windows),
        "presented_frames": sum(len(frames) for frames in per_window), "intervals": len(intervals),
        "fps": round(len(intervals) / (sum(intervals) / 1e3), 2),
        "interval_p50_ms": round(pick(.5), 3), "interval_p95_ms": round(pick(.95), 3),
        "interval_max_ms": round(ordered[-1], 3), "intervals_over_33ms": sum(i > 1000 / 30 for i in intervals),
        "refresh_period_ms": round(period / 1e6, 3) if period else None,
    }
    if period:
        result["missed_vsyncs"] = sum(i > 1.5 * period / 1e6 for i in intervals)
    return result


def _run_query(processor, sql, trace, timeout):
    """(stdout, None) or (None, why) for one `trace_processor_shell` query."""
    with tempfile.TemporaryDirectory(prefix="graffitty-tp-") as scratch:
        query_file = Path(scratch) / "query.sql"
        query_file.write_text(sql)
        try:
            result = subprocess.run(
                [processor, "-q", str(query_file), "--", str(trace)],
                capture_output=True, text=True, encoding="utf-8", errors="replace",
                timeout=timeout, check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return None, f"trace_processor_shell failed: {exc}"
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip().splitlines()
        suffix = f": {detail[0][:160]}" if detail else ""
        return None, f"trace_processor_shell exited with status {result.returncode}{suffix}"
    return result.stdout, None


def analyze_about_trace(trace_path, trace_processor=None, timeout=60, package=None):
    """Offline About construction times (`Graffitty.AboutPage`/`AboutDialog`) in a `.pftrace`."""
    base = {"markers": [ABOUT_PAGE_MARKER, ABOUT_DIALOG_MARKER], "warning": ABOUT_WARNING}
    trace = Path(trace_path)
    if not trace.is_file():
        return {**base, "status": "inconclusive", "frames": 0, "reason": f"trace file not found: {trace}"}
    processor = resolve_trace_processor(trace_processor)
    if not processor:
        return {**base, "status": "inconclusive", "frames": 0,
                "reason": "trace_processor_shell not found (offline analysis skipped; no auto-install)"}
    text, why = _run_query(processor, ABOUT_QUERY, trace, timeout)
    if why:
        return {**base, "status": "inconclusive", "frames": 0, "reason": why}
    parsed = parse_tab_transition_csv(text)
    if parsed is None:
        return {**base, "status": "inconclusive", "frames": 0, "reason": "unexpected trace_processor_shell output"}
    return evaluate_about_trace(parsed, package=package, capture_report=load_companion_capture_report(trace))


def analyze_presentation(trace_path, trace_processor=None, timeout=60, package=None, layer=None):
    """Offline tab-transition presentation frame rate from a `--present-times` capture."""
    base = {"source": "surfaceflinger_transition_windows", "warning": PRESENTATION_WARNING}
    trace = Path(trace_path)
    doc = load_present_times(trace)
    if doc is None or not trace.is_file():
        return {**base, "status": "inconclusive",
                "reason": f"no {PRESENT_TIMES_FILE} beside trace.pftrace; capture with --present-times"}
    processor = resolve_trace_processor(trace_processor)
    if not processor:
        return {**base, "status": "inconclusive",
                "reason": "trace_processor_shell not found (offline analysis skipped; no auto-install)"}
    transitions, why = _run_query(processor, TAB_TRANSITION_QUERY, trace, timeout)
    clocks_text, clock_why = _run_query(processor, CLOCK_QUERY, trace, timeout) if not why else (None, None)
    if why or clock_why:
        return {**base, "status": "inconclusive", "reason": why or clock_why}
    parsed = parse_tab_transition_csv(transitions)
    if parsed is None:
        return {**base, "status": "inconclusive", "reason": "unexpected trace_processor_shell output"}
    capture_report = load_companion_capture_report(trace)
    tab = evaluate_tab_transition_trace(parsed, package=package, capture_report=capture_report)
    return evaluate_presentation(parsed, parse_clock_csv(clocks_text), doc, capture_report, tab, layer=layer)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", help="Android device serial (required unless --analyze-trace is used)")
    parser.add_argument("--package", default=None,
                        help=f"Application ID, including disposable benchmark packages (default: {PACKAGE} for capture)")
    parser.add_argument("--seconds", type=int, default=None, help="Capture duration in seconds (default: 20)")
    parser.add_argument("--output", type=Path, help="Output directory (required for device capture; optional for --analyze-trace)")
    parser.add_argument("--cpu", action="store_true", help="Also sample native stacks with simpleperf (debuggable APK)")
    parser.add_argument("--present-times", action="store_true",
                        help="Also sample SurfaceFlinger presentation timestamps of the app's layers")
    parser.add_argument("--layer", help="Exact SurfaceFlinger layer name to measure (--present-times, or --analyze-trace)")
    parser.add_argument("--analyze-trace", type=Path,
                        help="Offline analysis of Graffitty.TabTransition and About slices in an existing .pftrace (no adb)")
    parser.add_argument("--trace-processor", type=Path,
                        help="Optional path to an existing trace_processor_shell binary (never auto-installed)")
    args = parser.parse_args(argv)
    if args.analyze_trace is not None:
        if args.serial is not None or args.cpu or args.present_times or args.seconds is not None:
            parser.error("--analyze-trace is offline and cannot be combined with device flags")
        if args.package is not None and not PACKAGE_RE.fullmatch(args.package):
            parser.error("--package must be an Android application ID")
        if args.layer is not None and (not args.layer.strip() or "\n" in args.layer):
            parser.error("--layer needs one layer name")
        report = {
            "trace": str(args.analyze_trace),
            "tab_transition": analyze_tab_transition_trace(
                args.analyze_trace, args.trace_processor, package=args.package,
            ),
            "presentation": analyze_presentation(
                args.analyze_trace, args.trace_processor, package=args.package, layer=args.layer,
            ),
            "about_scroll": analyze_about_trace(args.analyze_trace, args.trace_processor, package=args.package),
        }
        text = json.dumps(report, indent=2) + "\n"
        if args.output is not None:
            args.output.mkdir(parents=True, exist_ok=True)
            (args.output / "tab-transition-report.json").write_text(text)
        print(text, end="")
        return
    if args.trace_processor is not None:
        parser.error("--trace-processor requires --analyze-trace")
    if not args.serial or args.output is None:
        parser.error("--serial and --output are required unless --analyze-trace is given")
    package = args.package or PACKAGE
    if not PACKAGE_RE.fullmatch(package):
        parser.error("--package must be an Android application ID")
    args.seconds = 20 if args.seconds is None else args.seconds
    if not 1 <= args.seconds <= 120:
        parser.error("--seconds must be between 1 and 120")
    if args.layer is not None and (not args.present_times or not args.layer.strip()
                                   or candidate_layers(args.layer, package) != [args.layer] or "\n" in args.layer):
        parser.error("--layer needs --present-times and one layer name")
    args.output.mkdir(parents=True, exist_ok=False)

    def adb(*command, timeout=15):
        return subprocess.check_output(["adb", "-s", args.serial, *command], timeout=timeout, text=True)

    def shell(command):
        return adb("shell", command)

    pid = shell(f"pidof {package}").strip()
    if not pid.isdigit():
        raise RuntimeError("Expected one running Graffitty process")
    config = f'''buffers {{ size_kb: 32768 fill_policy: RING_BUFFER }}
 duration_ms: {args.seconds * 1000}
 data_sources {{ config {{ name: "linux.ftrace" ftrace_config {{
 ftrace_events: "sched/sched_switch" ftrace_events: "sched/sched_waking"
 ftrace_events: "power/cpu_frequency" atrace_categories: "gfx"
 atrace_categories: "view" atrace_categories: "input" atrace_apps: "{package}"
 }} }} }}
 data_sources {{ config {{ name: "linux.process_stats" process_stats_config {{
 scan_all_processes_on_start: true proc_stats_poll_ms: 1000 }} }} }}
 data_sources {{ config {{ name: "android.surfaceflinger.frametimeline" }} }}
'''
    (args.output / "config.pbtxt").write_text(config)
    stamp = str(time.time_ns())
    remote_config = f"/data/misc/perfetto-configs/graffitty-{stamp}.pbtxt"
    remote_trace = f"/data/misc/perfetto-traces/graffitty-{stamp}.pftrace"
    remote_cpu = f"/data/local/tmp/graffitty-{stamp}.data"
    adb("push", str(args.output / "config.pbtxt"), remote_config)
    (args.output / "thermal-before.txt").write_text(shell("dumpsys thermalservice"))
    package_info = shell(f"dumpsys package {package}")
    (args.output / "version.txt").write_text("\n".join(line for line in package_info.splitlines()
        if any(key in line for key in ["versionCode=", "versionName=", "lastUpdateTime="])))
    samples = []
    present = PresentTimes() if args.present_times else None
    layers = []
    children = []
    logs = []
    old_harden = None
    started = time.monotonic()
    try:
        def launch(command, name):
            log = (args.output / name).open("w")
            logs.append(log)
            child = subprocess.Popen(["adb", "-s", args.serial, "shell", command], stdout=log, stderr=subprocess.STDOUT)
            children.append(child)
            return child

        trace = launch(f"perfetto --txt -c {remote_config} -o {remote_trace}", "perfetto.log")
        cpu = None
        if args.cpu:
            old_harden = shell("getprop security.perf_harden").strip()
            shell("setprop security.perf_harden 0")
            cpu = launch(f"simpleperf record --app {package} -p {pid} -g --duration {args.seconds} -o {remote_cpu}", "simpleperf.log")
        shell(f"dumpsys gfxinfo {package} reset")
        checked = None
        while time.monotonic() - started < args.seconds:
            if checked is None or time.monotonic() - checked >= 1:
                checked = time.monotonic()
                activities = shell("dumpsys activity activities")
                resumed = [line.strip() for line in activities.splitlines() if "topResumedActivity=" in line]
                foreground = any(package + "/" in line for line in resumed)
                current = shell(f"pidof {package} || true").strip()
                samples.append({"elapsed_seconds": round(time.monotonic() - started, 3),
                                "foreground": foreground, "same_process": current == pid})
                if present is not None:
                    # The listing names other apps' layers; only the app's own are kept.
                    layers = [args.layer] if args.layer else candidate_layers(shell("dumpsys SurfaceFlinger --list"), package)
            if present is None:
                time.sleep(1)
                continue
            # 128 records last about one second at 120 Hz: sample before they roll over.
            # The uptime read first bounds which presentations the dump includes.
            for layer in layers:
                uptime_ns, text = split_uptime(shell("cat /proc/uptime; dumpsys SurfaceFlinger --latency " + shlex.quote(layer)))
                present.sample(layer, text, uptime_ns)
            time.sleep(0.25)
        gfxinfo = parse_gfxinfo(shell(f"dumpsys gfxinfo {package}"))
        trace.wait(timeout=30)
        if trace.returncode:
            raise RuntimeError("Perfetto failed; see perfetto.log")
        adb("pull", remote_trace, str(args.output / "trace.pftrace"), timeout=120)
        if cpu is not None:
            cpu.wait(timeout=30)
            if cpu.returncode:
                raise RuntimeError("simpleperf failed; see simpleperf.log")
            for sort in ["dso", "dso,symbol"]:
                report = shell(f"simpleperf report -i {shlex.quote(remote_cpu)} --sort {sort}")
                (args.output / ("cpu-" + sort.replace(",", "-") + ".txt")).write_text(report)
        valid = bool(samples) and all(s["foreground"] and s["same_process"] for s in samples)
        report = {"serial": args.serial, "package": package, "pid": int(pid), "seconds": args.seconds,
                  "capture_id": stamp, "valid_foreground_interval": valid,
                  "samples": samples,
                  "frames": frame_verdict(gfxinfo, present, args.seconds, args.layer, valid),
                  "frame_warning": "Missing Vulkan SurfaceView FrameTimeline events do not imply smooth rendering."}
        (args.output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        if present is not None:
            exported = present.export(stamp, package, int(pid))
            (args.output / PRESENT_TIMES_FILE).write_text(json.dumps(exported) + "\n")
        print(json.dumps(report, indent=2))
    finally:
        for child in children:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=5)
        for log in logs:
            log.close()
        if old_harden is not None:
            shell("setprop security.perf_harden " + shlex.quote(old_harden))
        shell("rm -f " + " ".join(map(shlex.quote, [remote_config, remote_trace, remote_cpu])))


if __name__ == "__main__":
    main()
