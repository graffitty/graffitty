"""Find in page with a USB keyboard's shortcuts, and again with fingers and the
on-screen keyboard.
Not covered: Korean in the find box, and Chrome's own find bar in a native window."""
import time

from _browser import Page, calm, serve
from _phone import Gboard
from _touch import released

PAGE = """<!doctype html><title>-</title><body style="font:60px sans-serif;background:white"><p id=p>needle one, Needle two, needle three</p><script>
const tell=()=>{const s=getSelection();document.title=JSON.stringify({picked:String(s),at:s.rangeCount?s.getRangeAt(0).startOffset:null,keys})};let keys=0;
addEventListener('keydown',e=>{if(e.key.length===1&&!e.ctrlKey)keys++;tell()});for(const n of['load','selectionchange'])addEventListener(n,tell,true)</script>"""


def play(t):
    owner = t.state()["pane"]
    page = Page.open(t, owner, serve(t, find=PAGE) + "/find.html")
    box = f"find-field-{page.pane}"
    def found():
        result = page.host()["findResult"] or {}
        return result.get("active"), result.get("count")
    x, y, w, h = page.content()
    t.tap((x + w / 2, y + h * .8))  # The page has the keyboard.
    time.sleep(.6)

    t.say("Ctrl+F on a USB keyboard")
    with t.usb_keyboard() as keys:
        keys.press("LEFTCTRL", "F")
        t.wait(lambda: t.has(box), "The find box opens")
        calm(t)
        field, close = t.find(box).bounds, t.find(f"find-{page.pane}-2").bounds
        t.check(field[1] >= y and field[1] - y < 24 and x + w - close[0] - close[2] < 40, "It is in the page's top right corner")
        for letter in "NEEDLE":
            keys.press(letter)
        t.wait(lambda: found() == (1, 3), "Three matches, the first is active", 10)
        t.check(page.told().get("keys", 0) == 0, "The typing went to the box, not to the page")
        t.shot("find")
        keys.press("ENTER")
        t.wait(lambda: found() == (2, 3), "Enter goes to the second")
        keys.press("LEFTCTRL", "LEFTSHIFT", "G")
        t.wait(lambda: found() == (1, 3), "Shift+Ctrl+G goes back to the first")
        keys.press("ESC")
        t.wait(lambda: not t.has(box), "Escape closes the box")
        page.tells("The first match stays selected in the page", picked="needle", at=0)
        keys.press("K")
        page.tells("The page has the keyboard again", keys=1)

        keys.press("LEFTCTRL", "F")
        t.wait(lambda: t.has(box), "The box opens again")
    calm(t)

    t.say("The on-screen keyboard and the box's own buttons")
    t.tap(box)
    t.wait(t.keyboard, "A tap in the box opens Android's keyboard")
    board = Gboard(t).open()
    t.check(t.has(box), "The box stays while the keyboard opens")
    board.tap("⌫" * 6 + "two")
    t.wait(lambda: found()[1] == 1, "The new word has one match", 10)
    if found()[0] != 1:  # Chromium can count a match without choosing it while letters still come.
        t.say(f"The box says {found()[0]}/1: go to the next match")
        t.tap(f"find-{page.pane}-1")
    t.wait(lambda: found() == (1, 1), "It is the active match", 10)
    t.shot("find-touch")
    board.close()
    t.tap(f"find-{page.pane}-2")
    t.wait(lambda: not t.has(box), "A tap closes the box")
    page.close()
    released(t, owner)
