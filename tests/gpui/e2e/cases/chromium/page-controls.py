"""A page's keyboard shortcuts: history, reload, zoom, undo in a text field, and
its own dropdown list, and the question before its last page closes."""
from _page import Browser, serve

from harness import WINDOWS

SETUP = {"client": '[effects]\nprofile = "off"\n'}
PAGE = """<!doctype html><title>-</title><style>body{margin:0;font:24px sans-serif;background:white}
input,select{position:absolute;left:30px;width:300px;height:45px}input{top:30px}select{top:110px}</style>
<input id=i value="one two"><select id=s><option>First<option>Second<option>Third</select><script>
let loads=+sessionStorage.n||0;sessionStorage.n=++loads;
const tell=()=>document.title=JSON.stringify({loads,text:i.value,choice:s.value,focus:document.activeElement.id,wide:innerWidth});
for(const n of['input','change','resize','load','focusin','focusout'])addEventListener(n,tell,true);
</script>"""


def play(t):
    command = "ctrl" if WINDOWS else "cmd"
    site = serve(t, one=PAGE, two="<!doctype html><title>Page two</title>")
    browser = Browser.open(t, t.state()["pane"], f"{site}/one.html")
    browser.tells("The page is loaded", loads=1, text="one two")

    t.say("Edit its text field")
    t.click(browser.at(200, 52))
    browser.tells("One click on it gives it the keyboard", focus="i")
    t.keys(f"{command}+a")
    t.type("three")
    browser.tells("Select All, then typing replaces the text", text="three")
    t.keys("backspace")
    browser.tells("Backspace deletes one letter", text="thre")
    for _ in range(9):
        if browser.told()["text"] == "one two":
            break
        t.keys(f"{command}+z")
        t.settle(3)
    browser.tells("Undo brings the first text back", text="one two")
    t.keys(f"{command}+shift+z")
    t.soon(lambda: browser.told()["text"] != "one two", "Redo goes forward again")

    t.say("Choose from its list")
    t.click(browser.at(200, 132))
    t.wait(lambda: t.has("browser-menu-item") or any(e.name.startswith("browser-menu") for e in t.elements()), "The page's list opens")
    t.settle()
    t.shot("list")
    for key in ("down", "down", "enter"):  # The first press marks the current choice.
        t.keys(key)
    t.soon(lambda: browser.told()["choice"] == "Second", "The arrow keys and Return choose the next one")

    t.say("Zoom the page")
    wide = browser.told()["wide"]
    t.keys(f"{command}+=")
    t.wait(lambda: browser.told()["wide"] < wide, "Zooming in leaves the page less room")
    t.keys(f"{command}+0")
    browser.tells("Its shortcut restores the size", wide=wide)
    t.keys(f"{command}+-")
    t.wait(lambda: browser.told()["wide"] > wide, "Zooming out gives it more")
    t.keys(f"{command}+0")
    browser.tells("And back", wide=wide)

    t.say("Reload, then go back and forward")
    t.keys("f5")
    browser.tells("F5 loads the page again", 10, loads=2)
    browser.go(f"{site}/two.html")
    t.wait(lambda: browser.page()["title"] == "Page two", "Another page opens")
    t.keys("alt+left" if WINDOWS else "cmd+[")
    t.wait(lambda: browser.page()["url"].endswith("one.html"), "Back returns", 10)
    t.keys("alt+right" if WINDOWS else "cmd+]")
    t.wait(lambda: browser.page()["title"] == "Page two", "Forward goes on", 10)
    t.check(len(browser.pages()) == 1, "It is one page tab throughout")

    t.say("Close one of two pages, then the last one")
    owner, = (p for p in t.tab_panes() if p != browser.pane)
    shell, last = t.pid(owner), browser.page()["id"]
    t.keys(f"{command}+t")
    t.wait(lambda: len(browser.pages()) == 2 and browser.page()["id"] != last, "A second page opens", 20)
    t.settle()
    t.click(t.find(f"page-{browser.pane}-{browser.page()['id']}").at(.4), button="middle")
    t.wait(lambda: [p["id"] for p in browser.pages()] == [last], "A middle click closes it")
    t.check(not t.state()["closing"], "Closing it asks nothing")
    t.settle()
    for how, close in (("Its shortcut", lambda: t.keys(f"{command}+w")),
                       ("A middle click", lambda: t.click(t.find(f"page-{browser.pane}-{last}").at(.4), button="middle"))):
        t.click(browser.at(200, 300))
        close()
        t.wait(lambda: t.has("close-dialog"), f"{how} on the last page asks first")
        t.settle()
        t.shot("last-page")
        t.keys("escape")
        t.wait(lambda: not t.has("close-dialog"), "Escape closes the question", quiet=True)
        t.check([p["title"] for p in browser.pages()] == ["Page two"], "The page stays")
    t.keys(f"{command}+w")
    t.wait(lambda: t.has("close-dialog"), "It asks again", quiet=True)
    t.settle()
    t.click("confirm-close")
    t.wait(lambda: t.tab_panes() == [owner], "Confirming closes the Chromium pane", 10)
    t.check(t.pid(owner) == shell, "The terminal beside it lives on")
