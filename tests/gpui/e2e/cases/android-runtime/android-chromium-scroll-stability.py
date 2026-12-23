"""A tall page goes to its end and back three times by finger and three times by a
mouse wheel: it reaches both ends, the phone shows the end's own colours, and the top
edge is never left black.
Not covered: a trackpad, and black strips that show only while the page moves."""
import time

from _browser import Page, near, serve
from _touch import released

TOP, MIDDLE, END = (20, 200, 80), (60, 60, 200), (220, 60, 180)
PAGE = f"""<!doctype html><meta charset=utf-8><title>-</title><style>body{{margin:0;background:#f08060}}
section{{height:240px;font:64px sans-serif;color:white;background:linear-gradient(110deg,#20ffff,#ffcc40)}}
section:nth-child(even){{background:linear-gradient(20deg,#ff80ff,#80ff40)}}
#mark{{position:fixed;left:0;top:60px;width:240px;height:240px;background:rgb{TOP}}}</style><div id=mark></div><script>
for(let i=0;i<40;i++)document.write(`<section>Scroll row ${{i}}: 한글 日本語</section>`);
const end=()=>document.documentElement.scrollHeight-innerHeight;
const tell=()=>{{mark.style.background=scrollY<=1?'rgb{TOP}':scrollY>=end()-1?'rgb{END}':'rgb{MIDDLE}';
document.title=JSON.stringify({{y:Math.round(scrollY),top:scrollY<=1,end:scrollY>=end()-1}})}};
addEventListener('scroll',tell);addEventListener('load',tell)</script>"""


def play(t):
    owner = t.state()["pane"]
    page = Page.open(t, owner, serve(t, scroll=PAGE) + "/scroll.html")
    codecs = page.codecs()
    t.check(codecs, f"The page comes as video ({codecs})")
    x, y, w, h = page.content()
    middle = x + w * .6

    def finger(down):
        t.swipe((middle, y + h * (.85 if down else .15)), (middle, y + h * (.15 if down else .85)), .15)
        time.sleep(.25)

    def wheel(down):
        t.move((middle, y + h / 2))
        for _ in range(8):
            t.scroll(-4 if down else 4, lines=True)

    for name, step in (("Finger", finger), ("Wheel", wheel)):
        t.say(f"{name}: to the end and back, three times")
        for cycle in range(3):
            for down in (True, False):
                before, steps, start = page.host()["captureFrames"], 0, time.monotonic()
                while not page.told()["end" if down else "top"] and steps < 40:
                    step(down)
                    steps += 1
                place = f"{name} {cycle + 1}: the {'end' if down else 'top'}"
                page.tells(f"{place} is reached", **{"end" if down else "top": True})
                page.shows(END if down else TOP, f"{place} is on the phone's screen", u=.09, v=180 / page.host()["previewSize"][1], seconds=5)
                edge = [page.color(u, .006) for u in (.25, .5, .75)]
                t.check(min(max(color) for color in edge) > 127, f"{place} has no black strip above it")
                new = page.host()["captureFrames"] - before
                t.check(new >= 2, f"{place}: {new} pictures in {time.monotonic() - start:.1f} s, {steps} steps")
        t.shot(name.lower())
    t.check(page.codecs() == codecs and not page.host()["error"], "The video never changed its kind, and the browser has no error")
    page.close()
    released(t, owner)
