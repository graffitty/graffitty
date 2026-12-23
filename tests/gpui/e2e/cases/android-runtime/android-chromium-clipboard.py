"""Copy, cut and paste between Android's clipboard and pages on the Mac, with a
keyboard's Ctrl+C, Ctrl+X and Ctrl+V: Unicode, several lines, passwords, read-only
fields and texts that are too long.
Not covered: pictures and formatted text, a page's own clipboard code, and files."""
import time

from _browser import Page, calm, serve
from _touch import clipboard, released, uncovered

PAGE = """<!doctype html><meta charset=utf-8><title>Clipboard</title><style>body{margin:0;background:#183044}
.f{position:absolute;left:0;width:1200px;height:150px;font:60px sans-serif;background:white}</style>
<input class=f id=field style="top:200px"><textarea class=f id=multi style="top:400px"></textarea>
<div class=f id=editable contenteditable style="top:600px"></div><input class=f id=readonly readonly value=READ_ONLY style="top:800px">
<script>let inputs=0;field.oninput=()=>inputs++</script>"""
LINES = "FIRST_한글_😀\nSECOND_é_終"


def play(t):
    owner = t.state()["pane"]
    page = Page.open(t, owner, serve(t, clipboard=PAGE) + "/clipboard.html")
    value = lambda name: page.eval(f"{name}.value ?? {name}.textContent")

    def press(key):
        t.key("CTRL_LEFT", key)

    def select(name, text=None):
        """Setup: focus a field, with this text all selected."""
        page.eval((f"{name}.value={text!r};" if text is not None else "") + f"{name}.focus();{name}.select?.();1")

    def pastes(name, text, message):
        clipboard(t, text)
        press("V")
        t.wait(lambda: value(name) == text, message, 10)

    def copies(key, before, wanted, message):
        clipboard(t, before)
        press(key)
        if before == wanted:
            time.sleep(1.5)  # Nothing should happen.
            t.check(clipboard(t) == wanted, message)
        else:
            t.wait(lambda: clipboard(t) == wanted, message, 10)

    t.say("One line")
    t.tap(page.at(600, 275))
    t.wait(lambda: page.eval("document.activeElement.id") == "field", "A tap puts the keyboard in the page's field")
    pastes("field", "CLIENT_PASTE_한글_😀", "Ctrl+V pastes Android's text into the page")
    time.sleep(1)  # The page's next picture is on its way.
    t.shot("pasted")
    select("field", "BROWSER_COPY_한글_😀")
    copies("C", "before", "BROWSER_COPY_한글_😀", "Ctrl+C copies the page's text to Android")
    select("field", "CUT_한글_😀")
    page.eval("inputs=0;1")
    copies("X", "before", "CUT_한글_😀", "Ctrl+X takes the text")
    t.check(value("field") == "" and page.eval("inputs") > 0, "It is gone from the field, and the page got an input event")
    page.eval("field.type='password';1")
    select("field", "PASSWORD_MUST_NOT_COPY")
    copies("C", "safe", "safe", "A password is not copied")

    t.say("Several lines, and text without a field")
    page.eval("multi.focus();1")
    pastes("multi", LINES, "Lines and Unicode arrive whole")
    page.eval("multi.select();1")
    copies("C", "before", LINES, "They are copied whole")
    page.eval("multi.setSelectionRange(0,0);1")
    copies("C", "kept", "kept", "Nothing selected leaves the clipboard alone")
    page.eval("editable.focus();1")
    pastes("editable", "EDITABLE_한글_😀", "Editable text takes a paste")
    page.eval("getSelection().selectAllChildren(editable);1")
    copies("X", "before", "EDITABLE_한글_😀", "Ctrl+X takes it")
    t.check(value("editable") == "", "It is gone from the page")
    select("readonly")
    copies("X", "before", "READ_ONLY", "Ctrl+X copies a read-only field")
    clipboard(t, "MUST_NOT_INSERT")
    press("V")
    time.sleep(1)
    t.check(value("readonly") == "READ_ONLY", "It keeps its text, also after Ctrl+V")

    t.say("Six pastes in a row")
    select("multi", "")
    clipboard(t, "R")
    for _ in range(6):
        press("V")
    t.wait(lambda: value("multi") == "RRRRRR", "All six arrive", 10)

    t.say("A text that is too long")
    select("multi", "SIZE_GUARD")
    uncovered(t)
    calm(t)
    # The error shows in a line over the top of the page.
    x, y, w, _ = page.content()
    line = lambda: t.pixels(t.capture(), (x + 10, y + 4, w - 20, 14)).tobytes()
    clean = line()
    clipboard(t, "x" * 70000)
    uncovered(t)
    press("V")
    t.wait(lambda: t.has(f"browser-info-{page.pane}") and line() != clean, "The page shows an error")
    t.shot("too-long")
    t.check(value("multi") == "SIZE_GUARD", "The field keeps its text")
    error = line()
    page.eval("multi.value='x'.repeat(70000);multi.select();1")
    clipboard(t, "kept")
    uncovered(t)
    press("C")
    t.wait(lambda: line() != error, "The next shortcut clears the error at once", 3)
    time.sleep(1)
    t.check(clipboard(t) == "kept", "A copy that is too long leaves the clipboard alone")
    page.close()
    released(t, owner)
