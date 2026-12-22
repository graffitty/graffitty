#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13"]
# ///
"""Real session effects and immediate resource stats on an owned private server.

Build the Godot extension first. GRAFFITTY_TEST_SERVER selects the fixture gft;
GODOT selects the renderer. No live user sessions are attached or restarted.
"""
import argparse
from contextlib import nullcontext
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path[:0] = [str(Path(__file__).resolve().parents[2] / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from e2e_background import prepare_background, background_failures

ROOT = Path(__file__).resolve().parents[2]


def verify_landing(evidence):
    """Compare actual colored pixels, including every frame of the live handoff."""
    from PIL import Image

    def marks(path):
        with Image.open(path) as image:
            data = image.convert("RGB").tobytes()
        pixels = list(zip(data[0::3], data[1::3], data[2::3]))
        return [
            {i for i, (r, g, b) in enumerate(pixels) if b > 160 and
             ((r > 160 and g < 100) if magenta else (g > 160 and r < 100))}
            for magenta in (True, False)
        ]

    metrics = {}
    for reference in sorted(evidence.glob("*-live-5.png")):
        prefix = reference.name.removesuffix("live-5.png")
        expected = marks(reference)
        assert all(len(mark) > 100 for mark in expected), reference
        for label in ("destination", "landed", *(f"live-{i}" for i in range(6))):
            frame = evidence / (prefix + label + ".png")
            scores = [len(actual & target) / len(actual | target)
                      for actual, target in zip(marks(frame), expected)]
            metrics[frame.stem] = scores
    assert metrics, "No landing frames captured"
    (evidence / "pixel-comparison.json").write_text(json.dumps(metrics, indent=2) + "\n")
    for frame, scores in metrics.items():
        assert min(scores) >= .96, f"{frame}: landed/live marker overlap {scores}"
    print(f"PASS {len(metrics)} landing frames: marker overlap >= 96%")


def verify_graph_landing(evidence):
    """Check visible wire and badge ink across every frame of the handoff."""
    from PIL import Image, ImageFilter

    def masks(path):
        with Image.open(path) as image:
            image = image.convert("RGB")
        masks = [Image.new("L", image.size) for _ in range(2)]
        red, green, blue = (channel.tobytes() for channel in image.split())
        masks[0].putdata([255 if r > 150 and 60 < g < 170 and b < 130 and r > g * 1.2 else 0 for r, g, b in zip(red, green, blue)])
        masks[1].putdata([255 if 60 < r < 160 and g > 160 and b < 170 and index // image.width > image.height * .35 else 0
                          for index, (r, g, b) in enumerate(zip(red, green, blue))])
        return masks

    def pixels(mask, tolerance=0):
        if tolerance:
            mask = mask.filter(ImageFilter.MaxFilter(tolerance * 2 + 1))
        return {index for index, value in enumerate(mask.tobytes()) if value}

    metrics = {}
    for reference in sorted(evidence.glob("*-live-5.png")):
        prefix = reference.name.removesuffix("live-5.png")
        expected = masks(reference)
        assert all(len(pixels(mask)) > 150 for mask in expected), reference
        for label in ("landed", *(f"live-{i}" for i in range(6))):
            scores = []
            for actual, target in zip(masks(evidence / (prefix + label + ".png")), expected):
                a, b = pixels(actual), pixels(target)
                # Rasterization may move an antialiased edge by one pixel.
                precision = len(a & pixels(target, 1)) / max(1, len(a))
                recall = len(b & pixels(actual, 1)) / len(b)
                scores.append(min(precision, recall))
            metrics[prefix + label] = scores
    assert metrics, "No graph handoff frames captured"
    (evidence / "graph-pixel-comparison.json").write_text(json.dumps(metrics, indent=2) + "\n")
    for frame, scores in metrics.items():
        assert min(scores) >= .95, f"{frame}: badge/wire coverage {scores}"
    print(f"PASS {len(metrics)} graph handoff frames: badge/wire coverage >= 95%")


def verify_graph_order(evidence):
    """Where graph ink crosses outline ink, the graph must be on top."""
    from PIL import Image, ImageChops

    def load(name):
        with Image.open(evidence / f"2d-fly_away-order-{name}.png") as image:
            return image.convert("RGB")

    def delta(a, b):
        red, green, blue = ImageChops.difference(a, b).split()
        return ImageChops.lighter(ImageChops.lighter(red, green), blue).tobytes()

    full, outlines, graph, neither = (load(name) for name in ("full", "outlines", "graph", "neither"))
    graph_ink, outline_ink = delta(graph, neither), delta(outlines, neither)
    assert sum(value > 64 for value in graph_ink) > 150, "No graph ink in the arrival"
    assert sum(value > 24 for value in outline_ink) > 150, "No outline ink in the arrival"
    overlap = [i for i, (g, o) in enumerate(zip(graph_ink, outline_ink)) if g > 64 and o > 24]
    assert len(overlap) >= 20, f"Graph and outlines do not overlap ({len(overlap)} px)"
    # Graph on top: the full frame equals the graph-only frame there.
    # Outlines on top: it equals the outline-only frame instead.
    versus_graph, versus_outlines = delta(full, graph), delta(full, outlines)
    over = sum(versus_graph[i] for i in overlap) / len(overlap)
    under = sum(versus_outlines[i] for i in overlap) / len(overlap)
    metrics = {"overlap": len(overlap), "full_vs_graph_only": over, "full_vs_outlines_only": under}
    (evidence / "graph-order.json").write_text(json.dumps(metrics, indent=2) + "\n")
    assert over < 0.5 * under, f"Outlines draw over the graph: {metrics}"
    print(f"PASS graph over outlines on {len(overlap)} px: {over:.1f} vs {under:.1f}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--case", choices=("effects", "switch-lens", "landing", "graph-landing", "adaptive", "raster", "overview-fit", "status-strip", "agent-reveal", "title-fade", "drag-text", "graph-profile", "dock-trace", "queue-trace", "interrupt-drag", "graph-order", "title-pixels", "typing-pixels", "expanded-depth"), default="effects")
    parser.add_argument("--stress", action="store_true", help="queue-trace: six panes, nine overlapping edges and several queued markers")
    parser.add_argument("--no-pane-strip", action="store_true", help="graph-profile: disable the pane-strip mod in the private client config")
    parser.add_argument("--build", action="store_true", help="graph-profile: time the switch capture build piece by piece")
    parser.add_argument("--ablate", action="store_true", help="graph-profile: measure idle frame cost with parts of the workload removed")
    parser.add_argument("--mobile-budget", action="store_true", help="graph-profile: Android/iOS capture and raster budgets")
    parser.add_argument("--world", help="Authored world ID for title-pixels/drag-text, or flat-2d or flat-3d for expanded-depth")
    parser.add_argument("--world-data", type=Path, help="XDG data folder holding the world pack, for the Godot client only")
    parser.add_argument("--shell", help="fixture shell for the private server (default pwsh.exe on Windows, /bin/sh elsewhere)")
    parser.add_argument("--mode", help="title-pixels/typing-pixels/drag-text: run one mode label only, for example 3d-fly_away")
    parser.add_argument("--deep-zoom", action="store_true", help="title-pixels: depart from a panned 25%% overview")
    parser.add_argument("--no-white-flash", action="store_true", help="title-pixels: fail if the world flashes white during a switch")
    args = parser.parse_args()
    if args.case == "expanded-depth" and args.world not in (None, "flat-2d", "flat-3d"):
        parser.error("expanded-depth uses flat-2d or flat-3d")
    if args.case == "typing-pixels":
        if args.world in (None, "flat-2d", "flat-3d"):
            parser.error("typing-pixels requires --world with an installed authored world ID")
        if args.mode not in (None, "production", "still-camera"):
            parser.error("typing-pixels uses production or still-camera")
    if args.deep_zoom and args.case != "title-pixels":
        parser.error("--deep-zoom requires --case title-pixels")
    if args.evidence:
        args.evidence.mkdir(parents=True, exist_ok=False)
    # macOS's default temporary path can exceed Unix socket path limits.
    folder = nullcontext(args.evidence) if args.evidence else tempfile.TemporaryDirectory(prefix="gfx-", dir="/tmp" if os.name != "nt" else None)
    with folder as temporary:
        directory = Path(temporary)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
        env["GRAFFITTY_EFFECT_FIXTURE"] = "1"
        if args.deep_zoom:
            env["GRAFFITTY_TITLE_DEEP_ZOOM"] = "1"
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
        if args.case in ("graph-profile", "dock-trace", "queue-trace") and args.no_pane_strip:
            # A checkout without the DVC UI icons fails and retries the pane
            # strip's icons on every paint, with a warning each time; that is
            # not a shipped build's cost, so profiles can leave the strip out.
            config = directory / "config" / "graffitty"
            config.mkdir(parents=True, exist_ok=True)
            (config / "client.toml").write_text("[mods.pane-strip]" + chr(10) + "enabled = false" + chr(10))
        # Typing cases may name the fixture shell (--shell cmd.exe on Windows).
        shell = args.shell or ("pwsh.exe" if os.name == "nt" else "/bin/sh")
        with PrivateServer(env, directory, shell) as owner:
            # Title and drag cases type into the shells: start them in this run's
            # own folder, where an interactive prompt has nothing slow to inspect.
            start = ["-c", str(directory)] if args.case in ("title-pixels", "typing-pixels", "drag-text", "graph-profile") else []
            # The expansion replay creates its own split in the main workspace.
            sessions = () if args.case == "expanded-depth" else ("alpha", "beta")
            for name in sessions:
                subprocess.run([str(owner.binary), "session", "new", "-d", "-s", name, *start], env=env, check=True, timeout=20)
            script = {
                "landing": "session_landing_smoke.gd",
                "graph-landing": "session_graph_landing_smoke.gd",
                "effects": "session_effects_smoke.gd",
                "expanded-depth": "expanded_depth_smoke.gd",
                "switch-lens": "session_switch_lens_smoke.gd",
                "adaptive": "adaptive_projection_smoke.gd",
                "raster": "zoom_raster_quality.gd",
                "overview-fit": "flat_3d_overview_fit_smoke.gd",
                "status-strip": "session_status_strip_smoke.gd",
                "title-fade": "session_title_fade_smoke.gd",
                "interrupt-drag": "session_interrupt_drag_smoke.gd",
                "agent-reveal": "agent_session_reveal_smoke.gd",
                "graph-order": "session_graph_order_smoke.gd",
                "title-pixels": "session_title_pixels_smoke.gd",
                "typing-pixels": "typing_world_pixels_smoke.gd",
                "drag-text": "session_title_pixels_smoke.gd",
                "graph-profile": "graph_transition_profile_smoke.gd",
                "dock-trace": "dock_toggle_camera_trace_smoke.gd",
                "queue-trace": "graph_queue_indicator_trace_smoke.gd",
            }[args.case]
            evidence = directory / Path(script).stem
            evidence.mkdir()
            env["GRAFFITTY_TEST_EVIDENCE"] = str(evidence)
            if args.case == "queue-trace" and args.stress:
                env["GRAFFITTY_QUEUE_STRESS"] = "1"
            if args.case == "graph-profile":
                env["GRAFFITTY_PROFILE_SHELL"] = Path(shell).stem.lower()
            if args.case == "graph-profile" and args.mobile_budget:
                env["GRAFFITTY_PROFILE_MOBILE"] = "1"
            if args.case == "graph-profile" and args.build:
                env["GRAFFITTY_PROFILE_BUILD"] = "1"
            if args.case == "graph-profile" and args.ablate:
                env["GRAFFITTY_PROFILE_ABLATE"] = "1"
            if args.case in ("title-pixels", "typing-pixels", "drag-text"):
                env["GRAFFITTY_TITLE_TEXT_CASE"] = "drag" if args.case == "drag-text" else "title"
                if args.mode: env["GRAFFITTY_TITLE_TEXT_MODE"] = args.mode
                env["GRAFFITTY_TITLE_TEXT_SHELL"] = Path(shell).stem.lower()
                if args.world: env["GRAFFITTY_TITLE_TEXT_WORLD"] = args.world
                if args.no_white_flash: env["GRAFFITTY_TITLE_WHITE_FLASH"] = "1"
                # Started already: the private server keeps its own data folder.
                if args.world_data: env["XDG_DATA_HOME"] = str(args.world_data)
            replay_args = []
            if args.case == "expanded-depth":
                replay_args = ["--", f"--shell={shell}", f"--plugin={args.world or 'flat-2d'}"]
            graphics = []
            if sys.platform == "darwin":
                graphics = prepare_background(env, evidence / "guard")
            with (evidence / "godot.log").open("w") as log:
                result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                         "--path", str(ROOT / "frontends/godot/project"),
                                         "--script", "tests/" + script, *replay_args], env=env, stdout=log, stderr=subprocess.STDOUT, timeout=300 if args.case in ("interrupt-drag", "title-pixels", "typing-pixels", "drag-text", "graph-profile", "dock-trace", "queue-trace") else 95)
            output = (evidence / "godot.log").read_text()
            print(output)
            assert result.returncode == 0 and "ERROR:" not in output, evidence
            if args.case == "expanded-depth":
                assert "EXPANDED_DEPTH_SMOKE_REPLAY_PASS" in output, evidence
            if args.case == "landing":
                verify_landing(evidence)
            if args.case == "graph-landing":
                verify_graph_landing(evidence)
            if args.case == "graph-order":
                verify_graph_order(evidence)
            if graphics:
                assert not background_failures(evidence / "guard"), background_failures(evidence / "guard")


if __name__ == "__main__":
    main()
