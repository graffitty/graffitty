"""One finger moves a page as far as it moves itself, a tap clicks once and leaves the keyboard closed,
and the key strip's Ctrl, Alt and Shift reach a click.
Not covered: a physical touch screen."""
import time

from _browser import Page, serve
from _phone import Gboard
from _touch import Finger, key, key_look, released

PAGE = """<!doctype html><title>-</title><style>body{margin:0}
section{height:320px;font:64px sans-serif;background:linear-gradient(#20ffff,#ffcc40)}</style><script>
for(let i=0;i<60;i++)document.write(`<section>Touch row ${i}</section>`);
const clicks=[],downs=[];const tell=()=>document.title=JSON.stringify({clicks,downs,y:Math.round(scrollY),picked:String(getSelection())});
addEventListener('click',e=>{clicks.push([e.clientX,e.clientY]);tell()});
for(const n of['mousedown','mouseup'])addEventListener(n,e=>{downs.push([n,e.ctrlKey,e.altKey,e.shiftKey,e.metaKey]);tell()});
for(const n of['scroll','selectionchange','load'])addEventListener(n,tell,true);</script>"""


def play(t):
    owner = t.state()["pane"]
    page = Page.open(t, owner, serve(t, touch=PAGE) + "/touch.html")
    x, y, w, h = page.content()
    width, height = page.host()["previewSize"]

    t.say("Drag the page with one finger")
    finger = Finger(t, (x + w / 2, y + h * .75))
    finger.by(0, -h * .4, .6)
    time.sleep(1)  # Held still, so nothing coasts on, even on a slow Mac.
    finger.lift()
    time.sleep(.8)
    expected, told = height * .4, page.told()
    t.check(abs(told["y"] - expected) <= expected * .25, f"The page goes as far as the finger ({told['y']} of {expected:.0f} page points)")
    t.check(not told["clicks"] and not told["picked"], "The drag neither clicks nor selects")
    t.shot("dragged")

    t.say("Tap the page")
    t.tap((x + w / 2, y + h / 2))
    t.wait(lambda: page.told()["clicks"], "The tap clicks", 5, quiet=True)
    time.sleep(.6)
    clicks = page.told()["clicks"]
    t.check(len(clicks) == 1, "The tap clicks the page once")
    middle = width / 2, height / 2
    t.check(max(abs(a - b) for a, b in zip(clicks[0], middle)) < width * .05, f"It lands under the finger ({clicks[0]}, middle {middle})")

    time.sleep(1)  # A keyboard would come now.
    t.check(not t.keyboard() and not t.has("touch-keys"), "A tap on the page leaves the keyboard closed")

    t.say("A held key of the strip with a tap")
    board = Gboard(t).open()
    rest = {name: key_look(t, name) for name in ("ctrl", "alt", "shift")}
    for index, name in enumerate(rest):
        before = len(page.told()["downs"])
        key(t, name)
        t.wait(lambda: key_look(t, name) != rest[name], f"{name.capitalize()} is held", quiet=True)
        area = page.content()
        t.tap((area[0] + area[2] / 2, area[1] + 40))
        flags = [index == n for n in range(3)] + [False]
        t.wait(lambda: page.told()["downs"][before:] == [["mousedown", *flags], ["mouseup", *flags]], f"The page's click has {name}, down and up", 5)
        t.wait(lambda: key_look(t, name) == rest[name], f"{name.capitalize()} is released after one click", 5)
        time.sleep(.5)  # Two close taps are a double tap.
    t.shot("key-strip")
    board.close()
    page.close()
    released(t, owner)
