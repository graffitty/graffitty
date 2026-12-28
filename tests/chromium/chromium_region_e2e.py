#!/usr/bin/env python3
# /// script
# dependencies = ["websocket-client>=1.8,<2", "pillow>=11", "nvidia-ml-py>=13,<14"]
# ///
"""A page zoomed past its window draws only the visible part, sharper.

Every frame must show exactly the part its header names, also while that part
moves. Set GRAFFITTY_CAPTURE=software to test a computer without a usable GPU.
"""
import argparse
from io import BytesIO
from pathlib import Path
import sys
import time

from PIL import Image
import websocket

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "platform/linux"))
from linux_chromium_lifecycle_e2e import Fixture
from chromium_video_e2e import evaluate
from headless_remote_e2e import Client

CSS = (1200, 800)
# Colours name their position: red is x/5 and green is y/4 in CSS pixels.
PAGE = """document.head.innerHTML="<style>::-webkit-scrollbar{display:none}</style>";document.body.style.margin=0;
document.body.innerHTML='<canvas id=c width=1200 height=800 style="display:block"></canvas><div style="height:3000px"></div>';
{const g=c.getContext('2d');for(let y=0;y<800;y+=4)for(let x=0;x<1200;x+=5){g.fillStyle=`rgb(${x/5},${y/4},128)`;g.fillRect(x,y,5,4)}}
window.hits=[];window.sizes=[];addEventListener('mousedown',e=>hits.push([e.clientX,e.clientY]));
addEventListener('resize',()=>sizes.push([innerWidth,innerHeight]));true"""


def run(args):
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

        class Viewer(Client):
            ramp, checked, blank, unfinished = False, 0, 0, False

            def receive(self):
                old = self.payloads.get(sid)
                super().receive()
                data = self.payloads.get(sid)
                if data is old or not self.ramp:
                    return
                image = Image.open(BytesIO(data)).convert("RGB")
                part = self.frames[sid].get("region") or {"x": 0, "y": 0, "width": CSS[0], "height": CSS[1]}
                for fx, fy in ((.02, .02), (.98, .98), (.5, .5)):
                    red, green, blue = image.getpixel((int(image.width * fx), int(image.height * fy)))
                    want = part["x"] + part["width"] * fx, part["y"] + part["height"] * fy
                    if min(red, green, blue) > 245 or max(red, green, blue) < 10:
                        # Chromium has not drawn this corner yet; another frame follows.
                        self.blank += 1
                        self.unfinished = True
                        return
                    # Colours step every 5x4 CSS pixels; JPEG and the GPU shift them slightly.
                    assert abs(red * 5 - want[0]) <= 24 and abs(green * 4 - want[1]) <= 24, (
                        "A frame shows another part than it names", part, image.size, (red, green, blue), want)
                self.checked += 1
                self.unfinished = False

            def show(self, part=None, height=1440, lines=1200):
                regions = {} if part is None else {str(sid): [*part, lines]}
                self.action("chromium_stream", viewports={str(sid): height}, regions=regions)

            def drain(self, seconds):
                end = time.monotonic() + seconds
                self.ws.settimeout(.05)
                while time.monotonic() < end:
                    try:
                        self.receive()
                    except websocket.WebSocketTimeoutException:
                        pass
                self.ws.settimeout(5)

        def covers(viewer, part):
            region = viewer.frames.get(sid, {}).get("region")
            return region and all(abs(region[key] - wanted) <= 5 for key, wanted in (
                ("x", part[0] * CSS[0]), ("y", part[1] * CSS[1]), ("width", part[2] * CSS[0]), ("height", part[3] * CSS[1])))

        def wait(viewer, part):
            started = time.monotonic()
            try:
                viewer.until((lambda: covers(viewer, part)) if part else (lambda: sid in viewer.frames and "region" not in viewer.frames[sid]))
            except (AssertionError, TimeoutError, websocket.WebSocketTimeoutException) as error:
                raise AssertionError((str(error)[:300], part, viewer.frames.get(sid), record()["state"].get("captureTransport"),
                                      record()["state"].get("captureError"))) from None
            return round((time.monotonic() - started) * 1000)

        def layout():
            return evaluate(rpc, pane, "[innerWidth,innerHeight,scrollX,scrollY,devicePixelRatio,...sizes.flat()]")

        command("resize", width=CSS[0], height=CSS[1])
        eventually("[innerWidth,innerHeight].join()", "1200,800")
        viewer = Viewer(fixture.descriptor, chromium_video=[], chromium_image_format="png")
        viewer.action("subscribe", sessions=[sid])
        time.sleep(.5)
        assert evaluate(rpc, pane, PAGE)
        viewer.show()
        viewer.drain(1)
        assert "region" not in viewer.frames[sid]
        viewer.ramp = True
        before = layout()

        for part in ((.1, .1, .25, .25), (.12, .14, .25, .25), (.5, .5, .2, .25), (.75, .75, .25, .25)):
            viewer.show(part)
            took = wait(viewer, part)
            viewer.drain(.4)
            assert not viewer.unfinished, "The last frame of a still page is complete"
            region = viewer.frames[sid]["region"]
            size = Image.open(BytesIO(viewer.payloads[sid])).size
            assert size[0] / region["width"] > 4, (size, region)
            assert layout() == before, f"Drawing a part changed the page: {before} {layout()}"
            print(f"PASS part {part}: {size[0]}x{size[1]}, {size[0] / region['width']:.1f} pixels per CSS pixel, after {took} ms", flush=True)
            for x, y in ((530, 355), (1190, 790)):
                count = evaluate(rpc, pane, "hits.length")
                for kind in ("mousePressed", "mouseReleased"):
                    mouse(kind, x, y)
                eventually("hits.length", count + 1)
                assert evaluate(rpc, pane, "hits.at(-1)") == [x, y], "Clicks stay in CSS pixels"
        print("PASS the page keeps its layout and pointer positions", flush=True)

        checked = viewer.checked
        for step in range(40):
            part = (.02 + step * .015, .02 + step * .01, .25, .25)
            viewer.show(part)
            viewer.drain(.04)
        took = wait(viewer, part)
        viewer.drain(.5)
        assert covers(viewer, part) and not viewer.unfinished
        assert took < 2500, f"The part lags the view by {took} ms"
        assert viewer.checked - checked >= 3, "The part follows a moving view"
        print(f"PASS panning: {viewer.checked - checked} frames all show the part they name; the last one after {took} ms; {viewer.blank} partly blank", flush=True)

        second = Viewer(fixture.descriptor, chromium_video=[], chromium_image_format="png")
        second.ramp = True
        second.action("subscribe", sessions=[sid])
        second.show()
        wait(second, None)
        wait(viewer, None)
        second.ws.close()
        wait(viewer, part)
        print("PASS a second viewer gets the whole page, and leaving restores the part", flush=True)

        viewer.show()
        wait(viewer, None)
        viewer.drain(.5)
        assert layout() == before
        viewer.show(part, lines=300)
        viewer.drain(.6)
        assert "region" not in viewer.frames[sid], "A small part gains nothing over the whole page"
        viewer.show(part)
        wait(viewer, part)

        # The page's size and selection can change while a part is drawn.
        viewer.ramp = False
        command("resize", width=900, height=700)
        eventually("[innerWidth,innerHeight].join()", "900,700")
        viewer.until(lambda: (viewer.frames[sid].get("region") or {}).get("page_width") == 900)
        command("resize", width=CSS[0], height=CSS[1])
        eventually("[innerWidth,innerHeight].join()", "1200,800")
        wait(viewer, part)
        evaluate(rpc, pane, "sizes.length=0;true")
        first = record()["state"]["tabs"][0]["id"]
        command("tab-new", url="about:blank")
        eventually("[innerWidth,innerHeight].join()", "1200,800")
        command("tab-select", chromium_id=first)
        viewer.drain(1)
        assert all(size == list(CSS) for size in evaluate(rpc, pane, "sizes")), evaluate(rpc, pane, "sizes")
        evaluate(rpc, pane, "c.getContext('2d').fillRect(0,0,1,1);true")
        viewer.ramp = True
        wait(viewer, part)
        viewer.drain(.5)
        assert covers(viewer, part)
        print("PASS resizing and switching pages keep the part", flush=True)

        mouse("mouseWheel", 700, 400, button="none", clickCount=0, deltaX=0, deltaY=200)
        viewer.ramp = False
        eventually("Math.abs(scrollY-200)<=5", True)
        evaluate(rpc, pane, "scrollTo(0,0);window.n=0;(function f(){document.body.style.background=`rgb(${200+n++%50},240,240)`;"
                 "c.style.opacity=.99+n%2/100;requestAnimationFrame(f)})();true")
        for wanted in (None, part):
            viewer.show(wanted)
            viewer.drain(1)
            start, begun, bytes_, frames, last = evaluate(rpc, pane, "n"), time.monotonic(), 0, 0, None
            while time.monotonic() < begun + 3:
                viewer.receive()
                if viewer.payloads.get(sid) is not last:
                    last = viewer.payloads[sid]
                    bytes_, frames = bytes_ + len(last), frames + 1
            took = time.monotonic() - begun
            print(f"INFO animated {'part' if wanted else 'page'}: draws {(evaluate(rpc, pane, 'n') - start) / took:.0f}/s, "
                  f"PNG viewer receives {frames / took:.0f}/s", flush=True)
        viewer.ws.close()
        print(f"PASS {args.backend} {record()['state'].get('captureTransport')}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--backend", default="chrome", choices=("alloy", "chrome"))
    parser.add_argument("--platform", default="headless", choices=("", "x11", "wayland", "headless"))
    run(parser.parse_args())
