"""Compare one live workspace rendered by Godot and GPUI on macOS 14.4+."""
import argparse
from itertools import groupby
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from PIL import Image, ImageChops, ImageDraw, ImageStat

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer


def wait_for(path, process):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if path.is_file():
            return
        if process.poll() is not None:
            break
        time.sleep(0.1)
    raise RuntimeError(f"Missing {path.name}. Inspect the fixture logs in {path.parent}")


def verify_header_buttons(directory):
    # These fixtures share the verified 0.79x horizontal projection. Sample the
    # interior of each expected icon slot, clear of the blue pane outlines.
    centers = ((498, 526, 556, 588, 618), (980, 1008, 1038, 1070, 1100))
    for index in range(2):
        for stage in ("entered", "exited"):
            name = f"gpui-header-{index}-{stage}"
            with Image.open(directory / f"{name}.png") as frame:
                ink = frame.convert("L").point(lambda value: 255 if value > 140 else 0)
                for pane, slots in enumerate(centers):
                    shown = [bool(ink.crop((x-9, 126, x+9, 147)).getbbox()) for x in slots]
                    assert shown == [pane == index and stage == "entered"] * 5, (name, pane, shown)


def compare_agent_panels(directory):
    for stage in ("expanded-parent", "compact-parent", "compact-child", "expanded-child"):
        frames = []
        for app in ("godot", "gpui"):
            prefix = directory / f"{app}-{stage}"
            data = json.loads(prefix.with_suffix(".json").read_text())
            image = Image.open(prefix.with_suffix(".png")).convert("RGB")
            selected = []
            for x, y, width, height in data["rows"]:
                # Inside the row fill, to the left of its icon and label.
                rgb = image.getpixel((int(x + 3), int(y + height / 2)))
                selected.append(max(abs(a-b) for a, b in zip(rgb, (48, 50, 56))) <= 2)
            assert selected == [stage.endswith("parent"), stage.endswith("child")], (prefix, selected)
            assert data["rows"][0][1] < data["rows"][1][1], prefix
            assert (data["width"] < 80) == stage.startswith("compact"), prefix
            frames.append(data)
        reference, actual = frames
        assert reference["focus"] == actual["focus"], (stage, frames)
        assert reference["texts"] == actual["texts"], (stage, frames)
        if stage.startswith("compact"):
            assert actual["texts"] == ["1", "2"], actual
        print(f"{stage}: {actual['focus']} focused, labels and displayed selection match")


def glyph_coverage(frame):
    """Register the cyan stroke by whole pixels, preserving its shape and intensity."""
    red, green, blue = frame.convert("RGB").split()
    chroma = ImageChops.darker(ImageChops.subtract(green, red), ImageChops.subtract(blue, red))
    region = chroma.crop((100, 90, 950, 650))
    box = region.point(lambda v: 255 if v > 55 else 0).getbbox()
    assert box and box[2] - box[0] < 20 and box[3] - box[1] < 22, "Expected one cyan x"
    x, y = box[:2]
    background = region.getpixel((x - 5, y))
    region = region.point(lambda v: max(0, v - background))
    support = region.crop((x - 2, y - 2, box[2] + 2, box[3] + 2))
    samples = [(i, j, support.getpixel((i, j)))
               for j in range(support.height) for i in range(support.width)]
    mass = sum(v for _, _, v in samples)
    left = x - 2 + round(sum(i * v for i, _, v in samples) / mass) - 8
    top = y - 2 + round(sum(j * v for _, j, v in samples) / mass) - 11
    return region.crop((left, top, left + 16, top + 22))


def compare_edges(directory):
    overlay = Image.new("RGB", (384, 220), "#171a20")
    labels = ImageDraw.Draw(overlay)
    errors = {}
    for column, stamp in enumerate((4300, 1100)):
        godot, gpui = (glyph_coverage(Image.open(directory / f"{app}-{stamp}.png"))
                       for app in ("godot", "gpui"))
        difference = ImageChops.difference(godot, gpui)
        errors[stamp] = {
            "pixels_over_8": sum(difference.histogram()[9:]),
            "total_abs": int(ImageStat.Stat(difference).sum[0]),
            "exact_differences": 352 - difference.histogram()[0],
        }
        colors = Image.merge("RGB", (godot, gpui, gpui))
        overlay.paste(colors.resize((128, 176), Image.Resampling.NEAREST), (column * 192, 22))
        labels.text((column * 192, 2), "Settled" if column == 0 else "1.1 seconds", fill="white")
    labels.text((2, 200), "Red: Godot   Cyan: GPUI   Gray: overlap", fill="white")
    overlay.save(directory / "edge-overlay.png")
    (directory / "edge-errors.json").write_text(json.dumps(errors, indent=2) + "\n")


def compare_strokes(directory):
    # Register on the ink bounds. Moving the whole glyph cannot change this silhouette.
    output = Image.new("RGB", (480, 260), "#181a1d")
    labels = ImageDraw.Draw(output)
    for row, app in enumerate(("godot", "gpui")):
        shapes = []
        for col, stamp in enumerate((4300, 1100)):
            frame = Image.open(directory / f"{app}-{stamp}.png").convert("RGB")
            red, green, blue = frame.split()
            ink = ImageChops.darker(ImageChops.subtract(green, red), ImageChops.subtract(blue, red))
            mask = ink.point(lambda v: 255 if v > 55 else 0)
            # Exclude the window chrome and status strip.
            mask = mask.crop((100, 90, 950, 650))
            box = mask.getbbox()
            assert box and box[2] - box[0] < 48 and box[3] - box[1] < 48, f"{app}: expected one cyan x"
            shapes.append(mask.crop(box))
            x, y, right, bottom = box
            crop = frame.crop((x+97, y+87, right+103, bottom+93))
            crop = crop.resize((crop.width*6, crop.height*6), Image.Resampling.NEAREST)
            output.paste(crop, (col*240,row*130+20))
            labels.text((col*240+4,row*130+2), f"{app.upper()}  {'settled' if col == 0 else '1.1 seconds'}",fill="white")
        rest, bent = shapes
        assert rest.size != bent.size or rest.tobytes() != bent.tobytes(), f"{app}: only the glyph position changed"
    output.save(directory / "stroke-comparison.png")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True, type=Path)
    parser.add_argument("--scene", choices=["single", "horizontal", "vertical"], default="single")
    parser.add_argument("--workspace-label", choices=("control", "combined", "native-replay", "freetype", "freetype-aligned"), help="Replay saved label coverage through GPUI's workspace filter")
    parser.add_argument("--saved-label", type=Path, help="Evidence directory with the 2.8× glyph trace and Godot workspace source")
    parser.add_argument("--label-density", choices=("native", "source", "font"), default="native", help="Use native, workspace-source, or font raster density for the traced label")
    parser.add_argument("--pane-edge-profile", action="store_true", help="Compare the straight right-pane edge before and after filtering")
    parser.add_argument("--replay-title", action="store_true", help="Feed captured title workspace coverage to the GPUI viewport filter")
    parser.add_argument("--replay-icon-textures", action="store_true", help="Use the captured Godot metric icon rasters as GPUI input")
    parser.add_argument("--corner-layer", choices=("card", "border", "both"), help="Isolate the card or pane border at the eight corner samples")
    parser.add_argument("--strip-label", action="store_true", help="Trace the right pane label before composition at 0.79×")
    parser.add_argument("--border-frames", action="store_true", help="Save three successive GPUI Metal frames with their projected pane bounds")
    parser.add_argument("--park-pointer", action="store_true", help="Hold the pointer at window point (800, 400) during a zoom comparison")
    parser.add_argument("--header-hover", action="store_true", help="Exercise both horizontal headers at 0.79×")
    parser.add_argument("--typing-zoom", action="store_true", help="Verify native typing animation in the single-pane fixture")
    capture = parser.add_mutually_exclusive_group()
    capture.add_argument("--zoom", type=float, choices=(0.67, 0.73, 0.79, 1.25), help="Compare settled full layouts at this effective scale")
    capture.add_argument("--narrow", action="store_true", help="Compare default-fit layouts in 800 × 800 windows")
    capture.add_argument("--pane-strip", action="store_true", help="Capture the pane strip on both sides of the screen-space header cutoff")
    capture.add_argument("--graph-ports", action="store_true", help="Compare graph sockets and native hover hints, then connect two declared ports")
    capture.add_argument("--sessions-panel", action="store_true", help="Verify a held session-row reorder and separate selection")
    capture.add_argument("--agents-panel", action="store_true", help="Compare a linked parent and child through dock width changes")
    capture.add_argument("--indicators", action="store_true", help="Capture the focused pane and Main before and after fitting")
    capture.add_argument("--settled-glyph", action="store_true", help="Compare the settled x at 1x with ripple disabled")
    capture.add_argument("--trail-ms", type=int, choices=(35,70,105,140), help="Freeze an eight-column lightning jump at this age")
    capture.add_argument("--sheet-ripple", action="store_true", help="Compare a typed x at 1x after 1.1 seconds")
    parser.add_argument("--logical-glyph-grid", action="store_true", help="Compare terminal masks using Godot's logical raster grid")
    parser.add_argument("--same-frame", action="store_true", help="Freeze and compare a marked native drawable and window")
    parser.add_argument("--godot-frame", action="store_true", help="Compare the frozen Godot terminal target with its displayed window")
    parser.add_argument("--root-replay", action="store_true", help="Replay the saved Godot terminal texture into the root viewport")
    parser.add_argument("--root-reference", type=Path, help="Saved marked Godot root capture directory for a drawable comparison")
    input_source = parser.add_mutually_exclusive_group()
    input_source.add_argument("--saved-terminal-input", action="store_true", help="Bind the saved Godot HDR terminal at the first Metal pass")
    input_source.add_argument("--matched-terminal-backing", action="store_true", help="Use the same captured background with GPUI ink as the source control")
    parser.add_argument("--physical-window", action="store_true", help="Measure both displayed fixtures at native display pixel density")
    parser.add_argument("--trace-trail", action="store_true", help="Save the frozen bolt and HDR composition for stage comparison")
    capture.add_argument("--strip-edge", choices=["native", "filtered", "indicator"], help="Compare the strip on an identical opaque background")
    args = parser.parse_args()
    if args.pane_edge_profile and not (args.strip_label and args.zoom == 0.79 and args.park_pointer):
        parser.error("--pane-edge-profile needs the parked 0.79x strip-label fixture")
    if args.corner_layer and not (args.strip_label and args.zoom == 0.79 and args.park_pointer):
        parser.error("--corner-layer requires the parked 0.79x strip-label fixture")
    if args.replay_title and not (args.strip_label and args.zoom == 0.79):
        parser.error("--replay-title needs the 0.79x strip-label fixture")
    if args.replay_icon_textures and (not args.strip_label or args.zoom != 0.79):
        parser.error("--replay-icon-textures needs the 0.79x strip-label fixture")
    if args.workspace_label and (not args.strip_label or not args.saved_label or args.label_density != "native"):
        parser.error("--workspace-label needs --strip-label and --saved-label")
    if args.label_density != "native" and not args.strip_label:
        parser.error("--label-density needs --strip-label")
    if args.strip_label and (not args.zoom or args.zoom > 0.79 or args.scene != "horizontal"):
        parser.error("--strip-label requires a visible horizontal overview strip")
    if args.border_frames and not args.park_pointer:
        parser.error("--border-frames requires --park-pointer")
    if args.park_pointer and (not args.zoom or args.header_hover):
        parser.error("--park-pointer requires a zoom comparison without hover gestures")
    if args.header_hover and (args.zoom != 0.79 or args.scene != "horizontal"):
        parser.error("--header-hover requires --scene horizontal --zoom 0.79")
    if args.strip_edge:
        args.pane_strip = True
    if args.agents_panel or args.graph_ports:
        args.scene = "horizontal"
    if args.trace_trail and args.trail_ms not in (35, 70, 105):
        parser.error("--trace-trail requires an active bolt at 35, 70, or 105 ms")
    if args.trail_ms:
        args.physical_window = True
    if args.physical_window and not args.trail_ms and not (args.godot_frame or args.same_frame or args.root_replay or args.sheet_ripple):
        parser.error("--physical-window requires a marked frame")
    if (args.saved_terminal_input or args.matched_terminal_backing) and not (args.same_frame and args.root_reference):
        parser.error("Terminal input comparisons need --same-frame --root-reference")
    if args.root_reference and not args.same_frame:
        parser.error("--root-reference requires --same-frame")
    if args.root_replay:
        args.godot_frame = True
    if args.godot_frame:
        if args.same_frame or args.sheet_ripple:
            parser.error("--godot-frame requires a settled Godot-only capture")
        args.settled_glyph = True
    if args.same_frame:
        if args.sheet_ripple:
            parser.error("--same-frame requires settled glyphs")
        args.settled_glyph = True
    glyph_fixture = args.sheet_ripple or args.settled_glyph or args.trail_ms
    if glyph_fixture and (args.scene != "single" or args.typing_zoom):
        parser.error("Glyph comparison needs the single-pane fixture with fixed zoom")
    if args.typing_zoom and args.scene != "single":
        parser.error("--typing-zoom needs the single-pane fixture")
    directory = args.evidence.resolve()
    directory.mkdir(parents=True, exist_ok=False)
    helper = directory / "capture.dylib"
    subprocess.run(["godot","--headless","--dump-gdextension-interface"], cwd=directory, check=True,
                   stdout=subprocess.DEVNULL)
    (directory / "fixture.gdextension").write_text(
        '[configuration]\nentry_symbol = "capture_godot"\ncompatibility_minimum = "4.7"\n'
        '[libraries]\nmacos = "capture.dylib"\n')
    subprocess.run(["xcrun", "clang", "-I", str(directory), "-dynamiclib", "-fobjc-arc", "-framework", "AppKit",
                    "-framework", "Metal", "-framework", "QuartzCore", "-framework", "ScreenCaptureKit", str(Path(__file__).with_name("capture_window.m")),
                    "-o", str(helper)], check=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
    if args.pane_edge_profile:
        env["GRAFFITTY_TEST_PANE_EDGE"] = "1"
    if args.strip_label:
        env["GRAFFITTY_TEST_NATIVE_MASK"] = "1"
    env.update({f"XDG_{kind}_HOME": str(directory / kind.lower())
                for kind in ("CONFIG", "CACHE", "DATA", "STATE")})
    env["GRAFFITTY_TEST_EVIDENCE"] = str(directory)
    env["GRAFFITTY_VISUAL_SCENE"] = args.scene
    if args.corner_layer:
        env["GRAFFITTY_TEST_CORNER_LAYER"] = args.corner_layer
    if args.replay_icon_textures:
        env["GRAFFITTY_TEST_ICON_REPLAY"] = "1"
    if args.strip_label:
        env["GRAFFITTY_TEST_STRIP_LABEL"] = "1"
    if args.border_frames:
        env["GRAFFITTY_TEST_BORDER_FRAMES"] = "1"
        env["GRAFFITTY_TEST_SAME_FRAME"] = "1"
    if args.park_pointer:
        env["GRAFFITTY_TEST_PARK_POINTER"] = "1"
    if args.header_hover:
        env["GRAFFITTY_TEST_HEADER_HOVER"] = "1"
    if args.zoom:
        env["GRAFFITTY_TEST_LAYOUT_ZOOM"] = str(args.zoom)
    if args.narrow:
        env["GRAFFITTY_TEST_NARROW"] = "1"
    if args.strip_edge:
        env["GRAFFITTY_TEST_STRIP_EDGE"] = args.strip_edge
    if args.pane_strip:
        env["GRAFFITTY_TEST_PANE_STRIP"] = "1"
    if args.graph_ports:
        env["GRAFFITTY_TEST_GRAPH_PORTS"] = "1"
    if args.sessions_panel:
        env["GRAFFITTY_TEST_SESSIONS_PANEL"] = "1"
    if args.agents_panel:
        env["GRAFFITTY_TEST_AGENTS_PANEL"] = "1"
    if args.indicators:
        env["GRAFFITTY_TEST_INDICATORS"] = "1"
    if args.physical_window or args.indicators or args.agents_panel or args.sessions_panel or args.graph_ports or args.pane_strip:
        env["GRAFFITTY_TEST_PHYSICAL_WINDOW"] = "1"
        if args.sheet_ripple:
            env["GRAFFITTY_TEST_RIPPLE_1100"] = "1"
    if args.trace_trail:
        env["GRAFFITTY_TEST_TRACE_TRAIL"] = "1"
    if args.trail_ms:
        env["GRAFFITTY_TEST_TRAIL_MS"] = str(args.trail_ms)
    if args.root_replay:
        env["GRAFFITTY_TEST_ROOT_REPLAY"] = "1"
    if args.godot_frame:
        env["GRAFFITTY_TEST_GODOT_FRAME"] = "1"
    if args.same_frame:
        env["GRAFFITTY_TEST_SAME_FRAME"] = "1"
    if args.saved_terminal_input or args.matched_terminal_backing:
        env["GRAFFITTY_TEST_REFERENCE_GEOMETRY"] = "1"
    if args.logical_glyph_grid:
        env["GRAFFITTY_TEST_LOGICAL_GLYPH_GRID"] = "1"
    gpui_options = []
    if glyph_fixture:
        env["GRAFFITTY_TEST_SHEET_RIPPLE"] = "1"
        ripple = 0.0 if args.settled_glyph or args.trail_ms else 3.0
        idle = "sheet.ripple=0.0\n" if args.settled_glyph else ""
        (directory / "ripple.conf").write_text(
            "[behavior]\nenter_duration=0.8\nidle_after=1.5\nleave_duration=2.5\n"
            f"[state.idle]\n{idle}camera.zoom=1.0\n[state.typing]\nsheet.ripple={ripple}\ncamera.zoom=1.0\n"
            'camera.tilt_limit_deg=0.0\ncamera.drift_px=0.0\ntyping.particles="none"\n')
        config = directory / "ripple.toml"
        disabled = ["camera.zoom", "camera.tilt", "camera.drift", "sparks", "cursor_trail", "sheet.splash"]
        if args.trail_ms:
            disabled.remove("cursor_trail")
        if args.settled_glyph or args.trail_ms:
            disabled.append("sheet.ripple")
        config.write_text(f"[effects]\ndisabled={json.dumps(disabled)}\n[effects.sheet]\nripple={ripple}\n"
                          "[effects.behavior]\nenter_duration=0.8\nidle_after=1.5\nleave_duration=2.5\n")
        gpui_options.append(f"--config={config}")
    if args.typing_zoom:
        env["GRAFFITTY_TEST_TYPING_ZOOM"] = "1"
        config = directory / "camera.toml"
        config.write_text("[effects.camera]\nadaptive_zoom_in_seconds=8.0\nadaptive_zoom_out_seconds=0.2\n"
                          "[effects.camera.adaptive_group]\nmain_view=false\n[effects.behavior]\nidle_after=5.0\n")
        gpui_options.append(f"--config={config}")
    shell = directory / "fixture-shell"
    # Keep the emitting process in the foreground. Replacing it with cat
    # races the server's foreground-title update during split creation.
    shell.write_text(f"#!{sys.executable}\n" + """import os
import select
os.write(1, b'Flat 2D fixture\\r\\n')
while True:
    os.write(1, b'\\x1b]0;Fixture\\x07')
    if select.select([0], [], [], 0.5)[0] and not os.read(0, 4096):
        break
""")
    if glyph_fixture:
        shell.write_text(f"#!{sys.executable}\n" + r"""import os, tty
tty.setraw(0)
os.write(1,b'\x1b[2J\x1b[HFlat 2D fixture\x1b]0;Fixture\x07\x1b[8;17H')
while key := os.read(0, 1):
    if key == b'x':
        os.write(1, b'\x1b[8;16H\x1b[38;2;18;232;205m' + key + b'\x1b[0m')
""")
    if args.trail_ms:
        shell.write_text(f"#!{sys.executable}\n" + r"""import os, tty
tty.setraw(0)
os.write(1,b'\x1b[2J\x1b[HFlat 2D fixture\x1b]0;Fixture\x07\x1b[2 q\x1b[8;17H')
while key := os.read(0, 1):
    os.write(1,b'\x1b[8;25H' if key == b'x' else b'\x1b[8;17H')
""")
    shell.chmod(0o700)
    with PrivateServer(env, directory, str(shell)), (directory / "godot.log").open("wb") as godot_log:
        godot = subprocess.Popen(["godot", "--path", str(ROOT / "frontends/godot/project"),
                                  "--script", "res://tests/flat_gpui_comparison.gd", "--",
                                  "--no-plugin", f"--shell={shell}"], env=env,
                                 stdout=godot_log, stderr=subprocess.STDOUT)
        try:
            wait_for(directory / ("godot-4300.png" if glyph_fixture else "godot.png"), godot)
            if args.zoom:
                wait_for(directory / "godot-camera.json", godot)
                env["GRAFFITTY_TEST_LAYOUT_CAMERA"] = (directory / "godot-camera.json").read_text()
            if args.strip_label:
                wait_for(directory / "godot-label.json", godot)
                label = json.loads((directory / "godot-label.json").read_text())
                assert label["memory"] == "7M", label
                card = label["card"]
                if args.replay_title:
                    import struct
                    layers = [struct.iter_unpack("<4e", (directory / f"title-{name}.rgba16f").read_bytes())
                              for name in ("workspace", "background")]
                    alpha = bytes(round(255 * min(1, max(0, (fg[0] - bg[0]) / (1 - bg[0]))))
                                  for fg, bg in zip(*layers, strict=True))
                    (directory / "title-control.alpha8").write_bytes(alpha)
                    env["GRAFFITTY_TEST_REPLAY_TITLE"] = str(directory)
                if args.workspace_label:
                    from strip_label import prepare_workspace
                    prepare_workspace(directory, args.saved_label, args.workspace_label)
                    env["GRAFFITTY_TEST_WORKSPACE_LABEL"] = str(directory)
                if args.label_density != "native":
                    key = "scale" if args.label_density == "source" else "viewport_oversampling"
                    env["GRAFFITTY_TEST_LABEL_DENSITY"] = str(label[key])
                env["GRAFFITTY_TEST_LABEL_CARD"] = ",".join(map(str, card))
            if args.godot_frame:
                wait_for(directory / "godot-window-marked.png", godot)
                assert godot.wait(timeout=15) == 0
                subprocess.run(["godot", "--path", str(ROOT / "frontends/godot/project"), "--script",
                                str(ROOT / "tests/gpui/controlled_glyph.gd")], env=env, check=True)
                from godot_frame import compare
                compare(directory)
                if args.root_replay:
                    from root_replay import compare as compare_root_replay
                    compare_root_replay(directory)
                return 0
            if args.saved_terminal_input or args.matched_terminal_backing:
                env["GRAFFITTY_TEST_VIEWPORT_GEOMETRY"] = (directory / "viewport-geometry.json").read_text()
                from viewport_input import configure
                configure(env, args.root_reference, directory, args.saved_terminal_input)
            if args.trace_trail or args.indicators:
                env["GRAFFITTY_TEST_SAME_FRAME"] = "1"
            if args.pane_strip:
                wait_for(directory / "godot-strip-return.png", godot)
            if args.graph_ports:
                wait_for(directory / "godot-port-unnamed.png", godot)
            if args.sessions_panel:
                wait_for(directory / "godot-click.json", godot)
            if args.agents_panel:
                wait_for(directory / "godot-expanded-child.json", godot)
            if args.indicators:
                wait_for(directory / "godot-return.png", godot)
            with (directory / "gpui.log").open("wb") as log:
                app = subprocess.Popen([os.environ.get("GRAFFITTY_TEST_GPUI", str(ROOT / "target/debug/graffitty-gpui")),
                                        "--no-config", "--visual-fixture", *gpui_options, "--workspace=" + (directory / "workspace").read_text()],
                                       env=dict(env, DYLD_INSERT_LIBRARIES=str(helper)),
                                       stdout=log, stderr=subprocess.STDOUT)
                try:
                    wait_for(directory / "gpui.png", app)
                    if args.border_frames:
                        for frame in range(3):
                            wait_for(directory / f"border-{frame}.png", app)
                    if args.header_hover:
                        wait_for(directory / "header-hover.passed", app)
                        verify_header_buttons(directory)
                    if args.pane_strip:
                        wait_for(directory / "gpui-strip-return.png", app)
                        assert app.wait(timeout=10) == 0
                    if args.graph_ports:
                        wait_for(directory / "gpui-port-unnamed.png", app)
                        assert app.wait(timeout=15) == 0
                    if args.sessions_panel:
                        drop = directory / "gpui-drop.ready"
                        wait_for(drop, app)
                        a, b = json.loads(drop.with_suffix(".json").read_text())["ids"]
                        prefs = directory / "state/graffitty/mods/shared.json"
                        saved = json.loads(prefs.read_text())["sessions.order"]["current"]
                        assert saved == [b, a], (prefs, saved)
                        print("GPUI preference after drop:", saved)
                        wait_for(directory / "gpui-click.png", app)
                        assert app.wait(timeout=10) == 0
                        # Start a new process with the original workspace, owner, and XDG store.
                        with (directory / "gpui-reopen.log").open("wb") as reopened_log:
                            subprocess.run(app.args, env=dict(env, DYLD_INSERT_LIBRARIES=str(helper),
                                           GRAFFITTY_TEST_SESSIONS_REOPEN="1"), stdout=reopened_log,
                                           stderr=subprocess.STDOUT, timeout=45, check=True)
                    if args.agents_panel:
                        wait_for(directory / "gpui-expanded-child.png", app)
                    if args.indicators:
                        wait_for(directory / "gpui-return.png", app)
                    if glyph_fixture:
                        wait_for(directory / "gpui-4300.png", app)
                    if args.same_frame or args.trace_trail:
                        wait_for(directory / "window-marked.png", app)
                    if args.typing_zoom:
                        wait_for(directory / "rest.png", app)
                    assert godot.wait(timeout=15) == 0, "Godot fixture failed"
                finally:
                    if app.poll() is None:
                        app.terminate()
                    app.wait()
        finally:
            if godot.poll() is None:
                godot.terminate()
            godot.wait()
    if args.pane_strip:
        for stage, scale in (("above", .93), ("below", .91), ("visible", .79), ("wide", .79), ("exit", .81), ("return", .93)):
            for app_name in ("godot", "gpui"):
                prefix = directory / f"{app_name}-strip-{stage}"
                sample = json.loads(prefix.with_suffix(".json").read_text())
                assert abs(sample["scale"] - scale) < .0001, sample
                assert sample["visible"] == (stage in ("visible", "wide")), sample
                # Count label ink above the pane, clear of the pane framing glow.
                ox, oy = sample["owner"]
                box = tuple(map(round, (ox+4, oy-65, ox+59, oy-41)))
                capture = Image.open(prefix.with_suffix(".png")).convert("L")
                factor = capture.width / 1280
                histogram = capture.crop(tuple(round(v * factor) for v in box)).histogram()
                assert (sum(histogram[160:]) > 25) == (sample["visible"] and args.strip_edge != "indicator"), (stage, app_name, histogram[160:])
                if sample["visible"]:
                    x, y, w, h = sample["strip"]
                    assert abs(x-ox) < 1 and abs(y+h+3-oy) < 1, sample
                    values = sample.get("texts") or [sample["values"][k] for k in ("label", "cpu", "memory")]
                    assert values == [".1 (t1)", "37%", "1024M" if stage == "wide" else "128M"], values
                    expected = (73 if stage == "wide" else 66, 63)
                    assert abs(w-expected[0]) < .001 and abs(h-expected[1]) < .001, sample
                    assert abs(oy-y-h-3) < .001, sample
                    window = prefix.with_name(prefix.name+"-window.png") if app_name == "godot" else prefix.with_suffix(".png")
                    metrics = json.loads(Path(str(window)+".json").read_text())
                    assert metrics["pixels_per_point"] == 2 and metrics["pixels"] == [2560, 1600], metrics
                    # Measure straight edges including antialiasing. Use the adjacent
                    # background on each scanline to subtract the pane's glow.
                    image = Image.open(window).convert("RGB")
                    left, top, right, bottom = map(round, (2*x, 2*y, 2*(x+w), 2*(y+h)))
                    if args.strip_edge == "indicator":
                        continue
                    def covered(col, row):
                        fg = image.getpixel((col, row))
                        bg = image.getpixel((right+12, row))
                        return max(abs(a-b) for a,b in zip(fg, bg)) >= 2
                    across = [col for col in range(left-6, right+6) if covered(col, top+12)]
                    down = [row for row in range(top-6, bottom+6) if covered((left+right)//2, row)]
                    painted = (min(across), min(down), max(across)+1, max(down)+1)
                    assert all(abs(a-b) <= 2 for a,b in zip(painted, (left,top,right,bottom))), painted
                    print(app_name, values[-1], "logical pt", expected, "painted px", painted)
                    c = sample["columns"]
                    assert c["cpu-icon"][0] == c["memory-icon"][0] == 6, c
                    assert c["cpu"][0] == c["memory"][0] == 28, c
                    assert c["cpu-icon"][2:] == c["memory-icon"][2:] == [16,16], c
                    assert c["cpu-icon"][1] == c["cpu"][1] and c["memory-icon"][1] == c["memory"][1], c
                print(app_name, scale, "visible" if sample["visible"] else "hidden")
        if args.strip_edge in ("native", "filtered"):
            from strip_edge import compare as compare_strip_edge
            compare_strip_edge(directory, args.strip_edge)
        elif args.strip_edge is None:
            from strip_edge import compare_crossing
            compare_crossing(directory)
        return 0
    if args.graph_ports:
        for app_name in ("godot", "gpui"):
            idle = Image.open(directory / f"{app_name}-port-idle.png").convert("RGB")
            for stage in ("output", "input", "unnamed"):
                prefix = directory / f"{app_name}-port-{stage}"
                x, y = map(round, json.loads(prefix.with_suffix(".json").read_text()))
                area = (x, y, x+130, y+65)
                hovered = Image.open(prefix.with_suffix(".png")).convert("RGB").crop(area)
                # Bright lettering appearing near the socket distinguishes a visible
                # tooltip from the socket dot, which also exists in the idle frame.
                ink = sum(min(pixel) > 160 and max(base) < 120
                          for pixel, base in zip(hovered.getdata(), idle.crop(area).getdata()))
                assert (ink >= 12 if stage != "unnamed" else ink == 0), (app_name, stage, ink)
        return 0
    if args.sessions_panel:
        a_id, b_id = json.loads((directory / "gpui-drop.json").read_text())["ids"]
        for stage in ("hover", "drop", "compact", "click", "reopen-expanded", "reopen-compact"):
            for app_name in (("gpui",) if stage.startswith("reopen-") else ("godot", "gpui")):
                prefix = directory / f"{app_name}-{stage}"
                data = json.loads(prefix.with_suffix(".json").read_text())
                a, b = data["rows"]
                assert (a[1] < b[1]) == (stage == "hover"), (prefix, data)
                assert data["active"] == data["ids"][stage == "click"], (prefix, data)
                if stage.startswith("reopen-"):
                    assert data["ids"] == [a_id, b_id] and data["catalog"] == [a_id, b_id], data
                    assert a[3] == b[3] == (26 if stage.endswith("compact") else 32), data
                image = Image.open(prefix.with_suffix(".png")).convert("RGB")
                for i, (x, y, w, h) in enumerate((a, b)):
                    rgb = image.getpixel((int(x+w*.7), int(y+h/2)))
                    selected = max(abs(c-v) for c,v in zip(rgb,(48,50,56))) <= 2
                    assert selected == (i == (stage == "click")), (prefix, rgb, i)
                if stage == "hover":
                    # A two-point accent line may soften in the window capture.
                    for dy in (0, 1, 4, int(a[3])-2):
                        r,g,b = image.getpixel((int(a[0]+a[2]/2), int(a[1])+dy))
                        assert (b > 180 and b > r > g+15) == (dy < 2), (prefix, dy, (r,g,b))
                print(app_name, stage, data)
        return 0
    if args.agents_panel:
        compare_agent_panels(directory)
        return 0
    if args.indicators:
        from indicator_comparison import compare
        compare(directory)
        return 0
    if glyph_fixture:
        assert "Ripple fixture zoom 1.0000" in (directory / "gpui.log").read_text()
        if args.trail_ms:
            from lightning_comparison import compare as compare_lightning
            print(compare_lightning(directory))
            return 0
        if args.sheet_ripple and args.physical_window:
            from physical_window import compare_ripple
            compare_ripple(directory)
            return 0
        if args.sheet_ripple:
            compare_strokes(directory)
        if args.same_frame:
            from same_frame import compare
            mode = "logical-glyph-grid" if args.logical_glyph_grid else "default"
            compare(directory, mode, args.root_reference)
            if args.saved_terminal_input or args.matched_terminal_backing:
                from viewport_input import compare as compare_input
                compare_input(args.root_reference, directory)
                if args.matched_terminal_backing:
                    from viewport_input import compare_glyph_mask
                    compare_glyph_mask(args.root_reference, directory)
        else:
            compare_edges(directory)
        return 0
    if args.pane_edge_profile:
        import struct
        godot = list(struct.iter_unpack("<4e", (directory / "pane-edge-combined.rgba16f").read_bytes()))
        gpui = json.loads((directory / "gpui-pane-edge.json").read_text())
        peak = max(abs(a - b) for pair in zip(godot, gpui, strict=True) for a, b in zip(*pair, strict=True))
        print(f"Straight edge workspace profile, {len(godot)} linear RGBA samples, peak difference {peak:.7f}")
    if args.replay_title:
        assert (directory / "title-control-applied.json").is_file(), "GPUI did not bind the saved title coverage"
    if args.typing_zoom:
        # Measure the bright rows of the pane title, excluding tab strip, docks and status bar.
        spans = []
        for name in ("gpui", "approaching", "zoom", "rest"):
            with Image.open(directory / f"{name}.png") as frame:
                ink = frame.convert("L").crop((65, 50, 1250, 720)).point(lambda v: 255 if v > 165 else 0)
            rows = (y for y in range(ink.height) if ink.crop((0, y, ink.width, y + 1)).getbbox())
            runs = groupby(enumerate(rows), lambda row: row[1] - row[0])
            title = [y for _, y in next(runs)[1]]
            spans.append((title[0], len(title)))
        print(json.dumps({"pane_title_top_and_height": spans}))
        assert spans[0][1] < spans[1][1] < spans[2][1], "Pane title did not progressively enlarge"
        assert spans[0] == spans[3], "Pane title did not return to its original position and size"
        return 0
    if args.workspace_label:
        from strip_label import displayed_workspace
        print(displayed_workspace(directory))
    elif args.strip_label and args.corner_layer not in ("card", "border"):
        from strip_label import compare as compare_strip_label
        print(compare_strip_label(directory))
    reference, candidate = [Image.open(directory / name).convert("RGBA")
                            for name in ("godot.png", "gpui.png")]
    expected = (800 if args.narrow else 1280, 800)
    assert candidate.size == reference.size == expected, (candidate.size, reference.size, expected)
    for name in ("godot", "gpui"):
        metrics = json.loads((directory / f"{name}.png.json").read_text())
        if args.park_pointer:
            assert metrics["pointer_before"] == metrics["pointer_after"] == [800, 400], (name, metrics)
        for key in ("content_points", "filter_points", "pixels"):
            assert tuple(metrics[key]) == expected, (name, key, metrics)
    if args.zoom:
        cameras = [json.loads((directory / f"{name}-camera.json").read_text()) for name in ("godot", "gpui")]
        assert cameras[0]["area"] == cameras[1]["area"], cameras
        for camera in cameras:
            assert all(abs(scale - args.zoom) < 0.0001 for scale in camera["zoom"]), cameras
        assert all(abs(a-b) < 0.05 for a, b in zip(cameras[0]["center"], cameras[1]["center"])), cameras
        print("Verified full-window center and zoom", cameras)
    delta = ImageChops.difference(reference, candidate)
    channels = delta.split()
    mask = channels[0]
    for channel in channels[1:]:
        mask = ImageChops.lighter(mask, channel)
    mask.save(directory / "difference.png")
    total = reference.width * reference.height
    background = Image.new("RGBA", reference.size, "#20242c")
    composited = [Image.alpha_composite(background, image).convert("RGB")
                  for image in (reference, candidate)]
    if args.corner_layer:
        coords = [(642,114), (694,114), (642,115), (643,115),
                  (694,115), (643,116), (694,116), (644,117)]
        samples = [{"xy": xy, "godot": composited[0].getpixel(xy), "gpui": composited[1].getpixel(xy)}
                   for xy in coords]
        (directory / "corner-samples.json").write_text(json.dumps(samples, indent=2))
    output = Image.new("RGB", (reference.width * 2, reference.height))
    output.paste(composited[0], (0, 0))
    output.paste(composited[1], (reference.width, 0))
    output.save(directory / "comparison.png")
    r, g, b = ImageChops.difference(*composited).split()
    rgb = ImageChops.lighter(r, ImageChops.lighter(g, b))
    print(json.dumps({"scene": args.scene, "pixels": total, "different_rgba": total - mask.histogram()[0],
                      "composited_rgb_difference_over_8": sum(rgb.histogram()[9:])}))
    return int(bool(mask.getbbox()))


if __name__ == "__main__":
    sys.exit(main())
