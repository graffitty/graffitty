"""A page's last change always arrives, also right after a scroll."""
import time

from _halves import Halves  # Also finds the two helpers below.
from _graph import Graph
from _page import Browser, serve

TOP, MIDDLE, END = (20, 200, 80), (60, 60, 200), (220, 60, 180)
PAGE = f"""<!doctype html><meta charset=utf-8><title>-</title><style>body{{margin:0;background:#f08060}}
section{{height:240px;font:64px sans-serif;color:white;background:linear-gradient(110deg,#20ffff,#ffcc40)}}
section:nth-child(even){{background:linear-gradient(20deg,#ff80ff,#80ff40)}}
#mark{{position:fixed;left:0;top:60px;width:240px;height:240px;background:rgb{TOP}}}</style><div id=mark></div><script>
for(let i=0;i<40;i++)document.write(`<section>Scroll row ${{i}}: 한글 日本語</section>`);
const end=()=>document.documentElement.scrollHeight-innerHeight;
const tell=()=>{{mark.style.background=scrollY<=1?'rgb{TOP}':scrollY>=end()-1?'rgb{END}':'rgb{MIDDLE}';
document.title=JSON.stringify({{top:scrollY<=1,end:scrollY>=end()-1}})}};
window.noticed=0;for(const target of [window,visualViewport])target.addEventListener('resize',()=>++noticed);
matchMedia(`(resolution:${{devicePixelRatio}}dppx)`).addEventListener('change',()=>++noticed);
addEventListener('scroll',tell);addEventListener('load',tell)</script>"""


def play(t):
    owner = t.state()["pane"]
    page = Browser.open.__func__(Halves, t, owner, serve(t, scroll=PAGE) + "/scroll.html")
    page.owner, page.graph = owner, Graph(t)
    x, y, w, h = page.content()
    t.move((x + w / 2, y + h / 2))

    def shown():
        x, y, w, h = page.content()
        return t.pixels(t.capture(draw=True), (x + w * .09, y + 180 * h / page.size()[1], 4, 4)).getpixel((3, 3))[:3]

    page.eval("noticed=0")
    lost, scrolls = [], 0
    until = time.monotonic() + 45
    while time.monotonic() < until:
        side, color, step = ("end", END, -4) if scrolls % 2 == 0 else ("top", TOP, 4)
        for _ in range(40):
            if page.told()[side]:
                break
            for _ in range(8):
                t.scroll(step, lines=True)
            time.sleep(.05)
        t.need(page.told()[side], f"The page scrolls to its {side}") if not page.told()[side] else None
        time.sleep(.7)
        seen = shown()
        scrolls += 1
        if max(abs(a - b) for a, b in zip(seen, color)) > 30:
            lost.append((scrolls, side, seen))
    t.check(scrolls >= 25, f"The page was scrolled {scrolls} times")
    t.check(not lost, f"The last picture arrives after every scroll ({len(lost)} lost: {lost[:3]})")
    t.check(page.eval("noticed") == 0, "The page sees no resize or density change")

    # A still page is left alone. After input it is drawn once more, which brings
    # a withheld picture, and then left alone again.
    frames = lambda: page.host()["captureFrames"]
    time.sleep(2.5)
    before = frames()
    time.sleep(3)
    t.check(frames() == before, "A still page sends no more pictures")
    x, y, w, h = page.content()
    t.click((x + w / 2, y + h / 2))
    t.soon(lambda: frames() > before, "The page is drawn again after input", 1)
    time.sleep(1)
    after = frames()
    t.check(after - before <= 4, f"It is drawn only once more ({after - before} pictures)")
    time.sleep(2)
    t.check(frames() == after, "Then it is left alone again")
    t.check(page.eval("noticed") == 0, "The page sees no resize or density change from it")
    t.shot("scrolled")
