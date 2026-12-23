"""Depth of field tints terminal text away from the cursor. The text at the
cursor and web pages keep their colours."""
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "chromium"))
from _camera import seen  # noqa: E402
from _page import Browser, serve  # noqa: E402

# A pure blue tint, at full strength, shows as missing red and green.
LOOK = '''[effects.behavior]
idle_after = 60.0
[effects.camera]
zoom = 1.0
zoom_mode = "typing"
tilt_limit_deg = 16.0
drift_px = 0.0
dof_blur_amount = 1.0
dof_blur_tint = "#0000ff"
dof_blur_tint_strength = {}
[effects.sheet]
ripple = 0.0
content_gloss = 0.0
[effects.terminal.typing_particles]
preset = "none"
[effects.terminal.typing_pane_zoom]
scale = 1.0
'''
SETUP = {"client": LOOK.format(1.0)}
BLOCKS = "clear; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do printf '%090d\\n' 0 | sed 's/0/\\xe2\\x96\\x88/g'; done"


def play(t):
    pane = t.state()["pane"]
    t.gft("pane", "list")  # Learns the shell's access while the shell has the keyboard.
    t.set_world("flat-3d")
    t.set_physics(False)
    t.set_tiling(False)
    site = serve(t, white="<!doctype html><title>white</title><body style='background:white'>")
    page = Browser.open(t, pane, f"{site}/white.html").pane
    x, y, w, h = t.state()["area"]
    t.place(pane, x + 10, y + 10, w * .45, h - 20)
    t.place(page, x + w * .55, y + 10, w * .42, h - 20)
    t.action("FitToMainView")
    t.settle(30)
    t.click(t.find(f"pane-header-{pane}").at(.3))
    t.wait(lambda: t.state()["pane"] == pane, "The terminal has the keyboard", quiet=True)

    def colors(name):
        """The spread of text and page colours: how blue each part is."""
        t.type(BLOCKS, enter=True)
        t.wait(lambda: t.text(pane).count("█") > 500, "The terminal is full of white blocks", quiet=True)
        t.type("echo a b c")
        last = []
        t.wait(lambda: last.append(t.state()["wall"]) or len(last) > 8 and all(v == last[-1] for v in last[-8:]), "The camera comes to rest", 15, quiet=True)
        picture, state = t.shot(name), t.state()
        def blue(rect, u, v):
            a, b = seen(state, rect[0] + rect[2] * u, rect[1] + rect[3] * v)
            r, g, bl = t.pixels(picture, (a - 5, b - 5, 10, 10)).resize((1, 1)).getpixel((0, 0))
            return bl - (r + g) / 2
        text = {v: blue(t.rect(pane), .3, v) for v in (.15, .3, .45, .6, .75, .85)}
        web = [blue(t.rect(page), .5, v) for v in (.3, .5, .7, .9)]
        return text, web

    t.say("With the tint at full strength")
    text, web = colors("tinted")
    top, bottom = text[.15], text[.85]
    t.check(top > 15, f"Text far from the cursor is tinted ({', '.join(f'{v:.0f}' for v in text.values())} from top to bottom)")
    t.check(bottom < top / 2, "Text at the cursor's height hardly is")
    t.check(max(map(abs, web)) < 6, f"The web page stays white ({', '.join(f'{v:.0f}' for v in web)})")

    t.say("With the tint at zero")
    t.relaunch(LOOK.format(0.0), video=True)
    t.wait(lambda: str(page) in t.state()["metadata"], "The page is back", quiet=True)
    if t.state()["pane"] != pane:
        t.click(t.find(f"pane-header-{pane}").at(.3))
    text, web = colors("plain")
    t.check(max(map(abs, text.values())) < 6, f"No text is tinted ({', '.join(f'{v:.0f}' for v in text.values())})")
