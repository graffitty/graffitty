"""Find in page with the keyboard: next, previous, the count, and closing."""
from _page import Browser, serve

SETUP = {"client": '[effects]\nprofile = "off"\n'}
PAGE = """<!doctype html><title>-</title><body style="font:32px sans-serif;background:white">
<p>needle one, Needle two, needle three</p><script>let keys=0;
const tell=()=>document.title=JSON.stringify({keys,picked:String(getSelection()),at:getSelection().rangeCount?getSelection().getRangeAt(0).startOffset:null});
addEventListener('keydown',e=>{if(e.key.length===1&&!e.metaKey)keys++;tell()});for(const n of['load','selectionchange'])addEventListener(n,tell,true)</script>"""


def play(t):
    site = serve(t, find=PAGE, other="<!doctype html><title>other</title><body>needle")
    browser = Browser.open(t, t.state()["pane"], f"{site}/find.html")
    pane = browser.pane
    box = f"find-field-{pane}"

    def found():
        result = browser.host()["findResult"] or {}
        return result.get("active"), result.get("count")

    x, y, w, h = browser.content()
    t.click(x + w / 2, y + h * .8)
    t.say("Cmd+F, then type")
    t.keys("cmd+f")
    t.wait(lambda: t.has(box), "The find box opens")
    t.type("needle")
    t.wait(lambda: found() == (1, 3), "Three matches, the first is active: 1/3", 10)
    t.check(browser.told()["keys"] == 0, "The page gets none of the typing")
    t.settle()
    t.shot("find")

    t.say("Next and previous")
    for key, match in (("enter", 2), ("f3", 3), ("cmd+g", 1), ("shift+enter", 3), ("cmd+shift+g", 2), ("shift+f3", 1)):
        t.keys(key)
        t.wait(lambda: found() == (match, 3), f"{key} goes to {match}/3")
    t.click(f"find-{pane}-1")
    t.wait(lambda: found() == (2, 3), "So does the button for the next match")

    t.say("Escape")
    t.keys("escape")
    t.wait(lambda: not t.has(box), "The box closes")
    browser.tells("The match stays selected in the page", picked="Needle")
    t.keys("k")
    browser.tells("The page has the keyboard again", keys=1)
    t.keys("cmd+f")
    t.wait(lambda: found() == (1, 3) or found()[1] == 3, "Cmd+F finds the last word again", 10)

    t.say("Open another page tab")
    pages = len(browser.pages())
    t.keys("cmd+t")
    t.wait(lambda: len(browser.pages()) == pages + 1, "The pane has another page tab", 10)
    t.wait(lambda: not t.has(box), "The find box closes with its page")
    t.shot("other-page")
