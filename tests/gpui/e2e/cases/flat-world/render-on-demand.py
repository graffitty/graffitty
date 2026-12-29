"""Frames are drawn only when something changes. The last stage needs the
Chromium host app, which `mise run gpui:e2e:build` makes."""
import time

from PIL import ImageChops

from _pictures import crop

SETUP = {"client": "[terminal]\ncursor_blink = \"off\"\n"}


def play(t):
    pane = t.state()["pane"]

    def drawn(seconds):
        """The frames drawn in a while. Nothing else is asked of the app meanwhile."""
        before = t.state()["frames"]
        time.sleep(seconds)
        return t.state()["frames"] - before

    def idle(label, seconds=45):
        t.wait(lambda: drawn(1) <= 2, f"{label}: the app stops drawing (2 frames a second at most)", seconds)
        frames = drawn(2)
        t.check(frames <= 4, f"{label}: it stays idle ({frames} frames in 2 seconds)")

    def differs(a, b):
        return ImageChops.difference(a.convert("RGB"), b.convert("RGB")).convert("L").point(lambda v: 255 * (v > 25)).getbbox() is not None

    # The recorder's own pictures do not draw frames, so the video can run on.
    for world in ("flat-3d", "flat-2d"):
        t.say(f"{world}: an idle terminal")
        t.set_world(world)
        idle("After start")

        t.say(f"{world}: delayed output wakes the app")
        t.type("clear; sleep 3; echo ON_DEMAND_$((40+2))", enter=True)
        before = t.capture()
        frames = t.state()["frames"]
        t.wait(lambda: "ON_DEMAND_42" in t.text(pane), "The output arrives without any input")
        t.soon(lambda: t.state()["frames"] > frames, "It is drawn")
        t.soon(lambda: differs(crop(t, before, t.find(f"terminal-surface-{pane}").visible), crop(t, t.capture(), t.find(f"terminal-surface-{pane}").visible)), "The window's pixels change")
        idle("After the output")

        t.say(f"{world}: menus and buttons after a long idle time")
        before = t.capture()
        t.click(t.find(f"pane-header-{pane}").at(.2), button="right")
        t.soon(lambda: differs(before, t.capture()), "A right click on the title shows its menu")
        t.shot(f"{world}-menu")
        t.keys("escape")
        idle("After the menu")
        header = t.find(f"pane-header-{pane}")
        before = crop(t, t.capture(), header.visible)
        t.move(header.at(.5))
        t.soon(lambda: differs(before, crop(t, t.capture(), header.visible)), "Hovering the title bar shows its buttons")

        t.say(f"{world}: pan, zoom and fit")
        x, y, w, h = t.state()["area"]
        t.move((x + w / 2, y + h / 2))
        t.pinch(.5)
        t.pan(60, 30)
        idle("After panning and zooming")
        rest = t.state()["view"]
        for label, end in (("Fit the pane", None), ("Return", rest)):
            frames, scales = t.state()["frames"], []
            t.keys("cmd+enter")
            t.wait(lambda: scales.append(t.state()["view"]["scale"]) or (len(scales) > 3 and not t.state()["moving"] and scales[-1] == scales[-2] != scales[0]), f"{label}: the view arrives")
            t.check(len(set(scales)) > 4, f"{label}: it moves through {len(set(scales))} different zooms")
            t.check(t.state()["frames"] - frames >= 5, f"{label}: {t.state()['frames'] - frames} frames are drawn")
            idle(label)
            view = t.state()["view"]
            if end:
                t.check(all(abs(view[k] - end[k]) < .01 for k in ("scale", "x", "y")), "The view is exactly as before")
        t.action("FitToMainView")
        idle("In Main View")

        t.say(f"{world}: typing effects")
        before, frames, begun = t.capture(), t.state()["frames"], time.monotonic()
        for letter in "effects":
            t.type(letter)
        t.soon(lambda: "effects" in t.text(pane), "The echo appears")
        time.sleep(.5)  # A sample of the effect, not a wait for the app.
        frames, spent = t.state()["frames"] - frames, time.monotonic() - begun
        t.check(frames >= 10 and differs(before, t.capture()), f"The effect is animated ({frames} frames)")
        t.check(frames / spent <= 126, f"It keeps to the limit of 120 frames a second ({frames / spent:.0f})")
        t.keys("ctrl+u")
        idle("After the last particle")

        t.say(f"{world}: leave the app and come back")
        t.ask("deactivate")
        idle("In the background")
        t.ask("activate")
        t.type("x")
        frames, begun = t.state()["frames"], time.monotonic()
        time.sleep(1)
        rate = (t.state()["frames"] - frames) / (time.monotonic() - begun)
        t.check(rate <= 126, f"The limit still holds ({rate:.0f} frames a second)")
        t.keys("ctrl+u")
        idle("Back again")

    t.say("A blinking cursor draws only its own frames")
    t.relaunch('[terminal]\ncursor_blink = "on"\ncursor_blink_interval_ms = 250\n[effects]\nprofile = "off"\n', video=True)
    t.settle()
    surface = t.find(f"terminal-surface-{pane}").visible
    t.wait(lambda: drawn(1) <= 12, "Only the cursor is drawn", 30)
    frames, looks = drawn(2), set()
    for _ in range(20):
        looks.add(crop(t, t.capture(), surface).tobytes())
        time.sleep(.06)
    t.check(4 <= frames <= 24, f"The blinking wakes the app {frames} times in 2 seconds")
    t.check(len(looks) >= 2, "The cursor visibly blinks")
    t.relaunch('[terminal]\ncursor_blink = "off"\n', video=True)
    idle("With blinking off again")

    t.say("A Chromium page that changes by itself")
    page = t.home / "colors.html"
    # Red, blue after 6 seconds, both in turn from 12 to 16 seconds, then blue.
    page.write_text("""<body style="margin:0;background:red"><script>
const paint = color => document.body.style.background = color;
setTimeout(() => paint("blue"), 6000);
let n = 0, timer;
setTimeout(() => timer = setInterval(() => paint(++n % 2 ? "red" : "blue"), 80), 12000);
setTimeout(() => { clearInterval(timer); paint("blue"); }, 16000);
</script>""")
    others, blocked = set(t.tab_panes()), ""
    try:
        t.gft("chromium", "open", str(page))
    except RuntimeError as error:
        blocked = f" (blocked: {str(error)[-200:]})"
    t.need(not blocked, "A Chromium pane opens" + blocked)
    t.wait(lambda: set(t.tab_panes()) - others, "Its pane is there")
    browser = (set(t.tab_panes()) - others).pop()
    t.wait(lambda: t.elements(f"pane-{browser}"), "It is drawn")

    def shows(name):
        x, y, w, h = t.find(f"pane-{browser}").visible
        r, g, b = crop(t, t.capture(), (x + w / 2, y + h / 2, 8, 8)).resize((1, 1)).getpixel((0, 0))
        return (r > 180 and b < 60) if name == "red" else (b > 180 and r < 60)
    t.wait(lambda: shows("red"), "The page is red", 25)
    t.wait(lambda: shows("blue"), "It turns blue in the window without any input", 10)
    frames = t.state()["frames"]
    t.wait(lambda: shows("red"), "Its animation starts", 10)
    t.soon(lambda: t.state()["frames"] - frames >= 5, "Its animation keeps drawing")
    t.click(t.find(f"pane-header-{browser}").at(.3))
    t.action("ClosePane")
    t.wait(lambda: t.state()["closing"], "GPUI asks first, as the page's state would be lost")
    t.keys("enter")
    t.wait(lambda: browser not in t.tab_panes(), "The Chromium pane closes")
    idle("Without the Chromium pane")
    t.type("echo ALIVE_$((40+2))", enter=True)
    t.soon(lambda: "ALIVE_42" in t.text(pane), "The terminal still answers")
