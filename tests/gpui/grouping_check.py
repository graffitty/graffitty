"""Verdicts for workspace_bench.py --verify-grouping. Imports Pillow only to compare images."""
import statistics

PASS_PHASES = ("wgpu_passes_paint", "wgpu_passes_submit")


def pass_medians(frames):
    """Median per-frame render passes, child painting plus final composition."""
    if not frames or not all(phase in f for f in frames for phase in PASS_PHASES):
        raise RuntimeError("frames.json has no pass counts: build with macos-wgpu and terminal-bench")
    keys = ("passes", "linear_passes", "linear_runs", "skipped")
    totals = {key: [sum(f[phase][key] for phase in PASS_PHASES) for f in frames] for key in keys}
    medians = {key: statistics.median(values) for key, values in totals.items()}
    # Frames whose grouping ran out of budget fell back to scene order.
    medians["skipped_frames"] = sum(value > 0 for value in totals["skipped"])
    return medians


def rgba_difference(first, second):
    """None when both images hold the same RGBA bytes, else what differs."""
    from PIL import Image, ImageChops

    with Image.open(first) as a, Image.open(second) as b:
        if a.size != b.size:
            return dict(size=[a.size, b.size])
        a, b = a.convert("RGBA"), b.convert("RGBA")
        if a.tobytes() == b.tobytes():
            return None
        bands = ImageChops.difference(a, b).split()
        mask = bands[0]
        for band in bands[1:]:
            mask = ImageChops.lighter(mask, band)
        histogram = mask.histogram()
        return dict(pixels=mask.width * mask.height - histogram[0], bbox=mask.getbbox(),
                    max_channel_delta=max(i for i, n in enumerate(histogram) if n), mask=mask)


def grouping_failures(baseline, optimized, differences):
    """Why a grouping run fails: changed pixels, or no fewer passes."""
    failures = [f"tick {tick}: {', '.join(f'{k}={v}' for k, v in d.items() if k != 'mask')}"
                for tick, d in differences.items() if d is not None]
    if optimized["passes"] >= baseline["passes"]:
        failures.append(f"median passes per frame did not drop: {baseline['passes']} -> {optimized['passes']}")
    return failures
