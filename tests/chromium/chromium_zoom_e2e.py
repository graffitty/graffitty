#!/usr/bin/env python3
# /// script
# dependencies = ["websocket-client>=1.8,<2", "pillow>=11", "nvidia-ml-py>=13,<14"]
# ///
"""A zoomed-in page renders sharper without changing its layout or input.

Set GRAFFITTY_CAPTURE=software to test a computer without a usable GPU.
"""
import argparse
from io import BytesIO
import os
from pathlib import Path
import sys
import time

from PIL import Image
import websocket

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "platform/linux"))
from linux_chromium_lifecycle_e2e import Fixture
from chromium_video_e2e import evaluate
from headless_remote_e2e import Client

CSS = (600, 400)
PAGE = """document.body.innerHTML='<div id=t style="font:12px sans-serif;margin:20px">Readable 안녕 0123456789</div>'
+'<button id=b style="position:absolute;left:500px;top:340px;width:60px;height:30px">go</button><div style="height:9000px"></div>';
document.body.style.margin=0;document.body.style.background='#fff';window.hits=[];window.sizes=[];
document.getElementById('b').onclick=e=>hits.push([e.clientX,e.clientY]);
addEventListener('resize',()=>sizes.push([innerWidth,innerHeight]));true"""

RAMP = """document.body.innerHTML='<canvas id=c width=600 height=400 style="display:block"></canvas>';
document.body.style.overflow='hidden';
{const g=c.getContext('2d');for(let y=0;y<400;y+=2)for(let x=0;x<600;x+=3){g.fillStyle=`rgb(${x/3},${y/2},128)`;g.fillRect(x,y,3,2)}};true"""


def run(args):
    software = os.getenv("GRAFFITTY_CAPTURE") == "software"
    with Fixture(args) as fixture:
        rpc = fixture.rpc
        pane = rpc("chromium.create", url="about:blank")["chromium"]

        def record():
            return next((p for p in fixture.owner.topology.get("chromiums", [])
                         if p["state"].get("chromiumId", -1) > 0), None)
        fixture.owner.until(record)
        sid = record()["id"]

        def command(action, **params):
            ticket = rpc("chromium.command", chromium=pane, action=action, args=params)["ticket"]
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                reply = rpc("chromium.result", chromium=pane, ticket=ticket)
                if reply is not None:
                    assert "error" not in reply, reply
                    return reply.get("result")
                time.sleep(.01)
            raise AssertionError(f"{action} timed out")

        def mouse(kind, x, y, **extra):
            rpc("chromium.input", chromium=pane, event={"method": "Input.dispatchMouseEvent", "params": {
                "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1, **extra}})

        def eventually(expression, expected):
            deadline = time.monotonic() + 5
            while (value := evaluate(rpc, pane, expression)) != expected and time.monotonic() < deadline:
                time.sleep(.03)
            assert value == expected, (expression, value, expected)

        command("resize", width=CSS[0], height=CSS[1])
        eventually("[innerWidth,innerHeight].join()", "600,400")
        viewer = Client(fixture.descriptor, chromium_video=[], chromium_image_format="png")
        viewer.action("subscribe", sessions=[sid])
        time.sleep(.5)  # Pages report the resize above once they become visible.
        assert evaluate(rpc, pane, PAGE)

        def shown():
            data = viewer.payloads.get(sid)
            return Image.open(BytesIO(data)).size if data else None

        # A Retina window already draws several pixels per CSS pixel.
        dense = record()["state"].get("backingScale", 1)

        def close(actual, wanted):
            # A fractional display scale rounds each side.
            return actual and all(abs(a - b) <= (dense % 1 > 0) for a, b in zip(actual, wanted))

        def picture(height, size):
            viewer.action("chromium_stream", viewports={str(sid): height})
            started = time.monotonic()
            try:
                viewer.until(lambda: close(shown(), size))
            except (AssertionError, TimeoutError):
                state = next(p["state"] for p in viewer.topology["chromiums"] if p["id"] == sid)
                log = Path(state["runtimeDirectory"]) / "cef.log"
                if log.is_file():
                    print(log.read_text()[-3000:], flush=True)
                raise AssertionError((height, size, shown(), {key: state.get(key) for key in (
                    "captureTransport", "captureError", "gpuFrames", "sentFrames", "errors", "previewSize")})) from None
            took = time.monotonic() - started
            # Let the last repaint at this size arrive.
            time.sleep(.4)
            viewer.ws.settimeout(.3)
            try:
                while True:
                    viewer.receive()
            except Exception:
                viewer.ws.settimeout(5)
            image = Image.open(BytesIO(viewer.payloads[sid])).convert("L")
            assert close(image.size, size), (image.size, size)
            image.save(fixture.out / f"page-{height}.png")
            layout = evaluate(rpc, pane, "[innerWidth,innerHeight,Math.round(devicePixelRatio*1000)/1000,...sizes.flat()]")
            # Alloy can repeat a resize event at the unchanged size.
            assert layout[:3] == [*CSS, dense if sys.platform == "darwin" else 1] and set(layout[3:]) <= set(CSS), f"Zooming changed the page layout: {layout}"
            print(f"PASS shown at {height}: {size[0]}x{size[1]} after {took * 1000:.0f} ms", flush=True)
            return image

        def detail(image):
            """Sharp text keeps strong steps between neighbouring pixels when shown at one common size."""
            scale = image.width / CSS[0]
            text = image.crop([round(v * scale) for v in (15, 12, 240, 44)]).resize((1350, 192), Image.BICUBIC)
            pixels = text.load()
            return sum((pixels[x, y] - pixels[x + 1, y]) ** 2 for y in range(192) for x in range(1349)) / (1349 * 192)


        def rendered(scale):
            return tuple(round(round(side * max(1, scale / dense)) * dense) for side in CSS)

        window = evaluate(rpc, pane, "outerWidth")
        plain = detail(picture(360, rendered(1)))
        sizes = {720: rendered(1.8), 1080: rendered(2.7), 2160: rendered(3)}
        for height, size in sizes.items():
            sharp = detail(picture(height, size))
            print(f"     text detail {sharp / plain:.1f}x the page at 100%", flush=True)
            assert sharp > (1.5 if dense == 1 else .9) * plain, (height, sharp, plain)
            # A window wider than its page looks like an open developer-tools panel.
            assert evaluate(rpc, pane, "outerWidth") <= max(window, CSS[0]), "Zooming enlarged the page's window"
            before = evaluate(rpc, pane, "hits.length")
            for kind in ("mousePressed", "mouseReleased"):
                mouse(kind, 530, 355)
            eventually("hits.length", before + 1)
            assert evaluate(rpc, pane, "hits.at(-1)") == [530, 355], "Clicks stay in CSS pixels"
        viewer.action("chromium_stream", viewports={str(sid): 144})
        viewer.until(lambda: close(shown(), tuple(round(side * .36 * dense) for side in CSS)))
        for kind in ("mousePressed", "mouseReleased"):
            mouse(kind, 530, 355)
        eventually("hits.length", len(sizes) + 1)
        assert evaluate(rpc, pane, "[...hits.at(-1),innerWidth]") == [530, 355, CSS[0]], "A small pane keeps CSS pixels"
        picture(2160, sizes[2160])
        evaluate(rpc, pane, "scrollTo(0,0);true")
        mouse("mouseWheel", 300, 200, button="none", clickCount=0, deltaX=0, deltaY=200)
        eventually("Math.abs(scrollY-200)<=5", True)
        evaluate(rpc, pane, "scrollTo(0,0);true")
        snapshot = command("chromium.snapshot")
        button = next(e for e in snapshot["elements"] if e.get("name") == "go" or e.get("text") == "go")
        command("chromium.click", ref=button["ref"])
        eventually("hits.length", len(sizes) + 2)
        print("PASS clicks and wheel distances stay in CSS pixels", flush=True)

        command("resize", width=800, height=500)
        eventually("[innerWidth,innerHeight].join()", "800,500")
        command("resize", width=CSS[0], height=CSS[1])
        eventually("[innerWidth,innerHeight].join()", "600,400")
        evaluate(rpc, pane, "sizes.length=0;true")
        first = record()["state"]["tabs"][0]["id"]
        command("tab-new", url="about:blank")
        eventually("[innerWidth,innerHeight].join()", "600,400")
        command("tab-select", chromium_id=first)
        eventually("[innerWidth,innerHeight].join()", "600,400")
        seen = evaluate(rpc, pane, "sizes")
        assert all(size == list(CSS) for size in seen), f"Switching pages exposed the rendered size: {seen}"
        picture(2160, sizes[2160])
        print("PASS resizing and switching pages keep the zoomed resolution", flush=True)

        if args.backend == "chrome" and args.platform in ("x11", "wayland"):
            command("chrome-native")
            time.sleep(1)
            command("chrome-world")
            eventually("[innerWidth,innerHeight].join()", "600,400")
            evaluate(rpc, pane, "sizes.length=0;true")
            viewer.payloads.pop(sid, None)
            picture(2160, sizes[2160])
            print("PASS returning from the native window restores the zoomed resolution", flush=True)

        # Chromium can stretch the last frame over the new size. No viewer may see that.
        evaluate(rpc, pane, RAMP)
        time.sleep(.5)
        checked, wrong = 0, []
        for height in (360, 720, 360, 1080, 720, 144, 2160, 360, 2160, 720) * 2:
            viewer.action("chromium_stream", viewports={str(sid): height})
            end, last = time.monotonic() + .6, viewer.payloads.get(sid)
            viewer.ws.settimeout(.05)
            while time.monotonic() < end:
                try:
                    viewer.receive()
                except websocket.WebSocketTimeoutException:
                    continue
                if (data := viewer.payloads.get(sid)) is last:
                    continue
                last, image = data, Image.open(BytesIO(data)).convert("RGB")
                near, far = (image.getpixel((int(image.width * at), int(image.height * at))) for at in (.1, .9))
                if min(*near, *far) > 245:
                    continue  # Not drawn yet.
                # Red is x/3 and green is y/2 in CSS pixels.
                error = max(abs(color[0] * 3 - CSS[0] * at) + abs(color[1] * 2 - CSS[1] * at) for color, at in ((near, .1), (far, .9)))
                checked += 1
                if error > 30:
                    wrong.append((height, image.size, near, far))
        viewer.ws.settimeout(5)
        assert not wrong and checked >= 20, f"{len(wrong)} of {checked} frames show another scale than their size: {wrong[:4]}"
        print(f"PASS {checked} frames while zooming all show the whole page", flush=True)

        # Every frame repaints the whole page: the worst case for a CPU.
        evaluate(rpc, pane, "window.n=0;(function f(){document.body.style.background=`rgb(${200+n++%50},240,240)`;requestAnimationFrame(f)})();true")
        for height in (360, 2160):
            viewer.action("chromium_stream", viewports={str(sid): height})
            time.sleep(1)
            start, begun, received = evaluate(rpc, pane, "n"), time.monotonic(), 0
            while time.monotonic() < begun + 3:
                last = viewer.payloads.get(sid)
                viewer.receive()
                received += viewer.payloads.get(sid) is not last
            took = time.monotonic() - begun
            print(f"INFO animated page at {height}: draws {(evaluate(rpc, pane, 'n') - start) / took:.0f}/s, "
                  f"PNG viewer receives {received / took:.0f}/s", flush=True)
        viewer.action("chromium_stream", viewports={str(sid): 240})
        eventually("innerWidth", 600)
        viewer.ws.close()
        print(f"PASS {args.backend} {'software' if software else record()['state']['captureTransport']}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--backend", default="chrome", choices=("alloy", "chrome"))
    parser.add_argument("--platform", default="headless", choices=("", "x11", "wayland", "headless"))
    run(parser.parse_args())
