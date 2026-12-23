"""Korean composition in both PowerShell versions and Neovim, then the window at
150 %: hit targets, resizing, maximizing, moving, a tab in a window of its own.
Composition goes to the same handler as Windows' input-method messages, and
150 % arrives as the message a display change sends.
Not covered: a physical keyboard with the Korean input method, its own candidate
window, a display that really scales by 150 %, the default Chrome-style pages
(this uses `backend = "alloy"`), and a separate Chrome window (Graffitty keeps
pages in its panes)."""
from pathlib import Path
import re
import sys

sys.path.append(str(Path(__file__).parents[1] / "chromium"))
from _page import INPUTS, Browser, serve
from _powershell import interrupts
from _windows import STILL, Pipe, cell, command, frame, move, program, quote, server, set_scale, shows, window
from harness import number

SETUP = {"client": STILL, "shell": None, "server_config": server("powershell.exe") + "[chromium]\nbackend = \"alloy\"\n"}
TIMEOUT = 400
PHRASE = "한글 입력 테스트"
INITIALS = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ"
FINALS = ["", *"ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ"]


def syllable(initial, vowel, final=0):
    return chr(0xAC00 + (initial * 21 + vowel) * 28 + final)


def strokes(text):
    """What a two-set Korean keyboard composes: (committed, composing) after each key.
    A consonant first joins the syllable before it: 테스 passes through 텟."""
    done = ""
    for i, char in enumerate(text):
        if char == " ":
            yield done + " ", ""
            done = ""
            continue
        code = ord(char) - 0xAC00
        initial, vowel, final = code // 588, code % 588 // 28, code % 28
        before = text[i - 1] if i else " "
        joins = before != " " and (ord(before) - 0xAC00) % 28 == 0 and INITIALS[initial] in FINALS
        if joins:
            yield "", chr(ord(before) + FINALS.index(INITIALS[initial]))
        else:
            yield done, INITIALS[initial]
            done = ""
        yield done, syllable(initial, vowel)
        if final:
            yield "", syllable(initial, vowel, final)
        done = char
    yield done, ""


def compose(t, text, commit=False):
    return t.ask("compose", text=text, commit=commit)["candidates"]


def enter_korean(t, text):
    """Type through the input method; returns where it was told to draw."""
    places = []
    for done, composing in strokes(text):
        t.overlay.key(composing or done)
        if done:
            compose(t, done, True)
        if composing:
            places.append(compose(t, composing))
        t.settle(3)
    return places


def play(t):
    first = t.state()["pane"]
    check_shell(t, first, "powershell.exe")
    t.say("Do the same in PowerShell 7")
    t.type("pwsh.exe -NoLogo -NoProfile", enter=True)
    # What is typed before its prompt may be lost.
    t.wait(lambda: t.text(first).rstrip().endswith(">"), "Its prompt appears", 20, quiet=True)
    t.settle()
    t.type("Write-Output ('INSIDE=' + $PSVersionTable.PSVersion.Major)", enter=True)
    shows(t, "INSIDE=7", "PowerShell 7 starts")
    check_shell(t, first, "pwsh.exe")
    neovim(t, first)
    t.type("exit", enter=True)
    scaled(t, first)


def check_shell(t, pane, shell):
    t.say(f"Compose Korean in {shell}")
    t.type("clear", enter=True)
    t.wait(lambda: "IME=" not in t.text(pane), "The terminal is clear", quiet=True)
    t.type("Write-Output ('IME=' + '")
    t.settle()
    text, plain = t.text(pane), t.capture(draw=True)
    surface = t.find(f"terminal-surface-{pane}").visible
    place = compose(t, "하")
    t.settle()
    t.need(place, "The input method gets a place for its candidates")
    x, y, w, h = place
    t.check(surface[0] <= x <= surface[0] + surface[2] and surface[1] <= y <= surface[1] + surface[3], "It is inside the terminal")
    t.check(t.text(pane) == text, "The shell gets nothing while composing")
    t.check(t.changed(plain, (x, y, max(w, 12), max(h, 12)), t.capture(draw=True)) > .02, "The unfinished syllable is drawn there")
    t.shot(f"composing-{shell.removesuffix('.exe')}")
    compose(t, "")
    t.settle()
    t.check(t.text(pane) == text, "Deleting it all leaves the line unchanged")

    places = enter_korean(t, PHRASE)
    t.check((places[-1][1], places[-1][0]) > (places[0][1], places[0][0] + 8), "The candidates' place follows the text")
    enter_korean(t, "끝")
    t.keys("backspace")
    t.type(" abc')", enter=True)  # Latin input again.
    shows(t, f"IME={PHRASE} abc", "Each syllable arrives once, Backspace removes one, and Latin follows", pane)
    t.check(t.text(pane).count(f"IME={PHRASE} abc") == 1, "The output appears once")
    t.shot(f"korean-{shell.removesuffix('.exe')}")


def neovim(t, pane):
    t.say("Compose Korean in Neovim")
    path = t.home / "korean.txt"
    t.type(f"& {quote(program(t, 'nvim'))} --clean {quote(path)}", enter=True)
    t.wait(lambda: "[New]" in t.text(pane) or "~" in t.text(pane), "Neovim opens", 20, quiet=True)
    t.type("i")
    enter_korean(t, PHRASE)
    enter_korean(t, "끝")
    t.keys("backspace")
    t.wait(lambda: PHRASE in t.text(pane), "Neovim shows the phrase")
    t.shot("korean-neovim")
    t.keys("escape")
    t.type(":wq\n")
    t.wait(path.is_file, "It saves the file")
    t.check(path.read_text("utf-8").strip() == PHRASE, "The file has exactly the phrase")


def scaled(t, pane):
    t.say("Move the window to a display at 150 %")
    pid, handle = t.pid(pane), window(t)
    url = serve(t, page=INPUTS) + "/page.html"
    page = number(Pipe(t).ask(pane, "chromium.create", {"url": url})["pane"])
    browser = Browser(t, page)
    browser.ready()
    chromium = browser.host()["pid"]
    before = t.capture(draw=True).size
    set_scale(t, handle, 1.5)
    t.settle()
    now = t.capture(draw=True).size
    t.check(abs(now[0] / before[0] - 1.5) < .02 and abs(now[1] / before[1] - 1.5) < .02, f"Its picture has 1.5 times the pixels each way ({before} to {now})")
    t.shot("scaled")

    def continuous(message):
        t.wait(lambda: t.pid(pane) == pid and browser.host()["pid"] == chromium, f"{message}: the shell and Chromium are the same processes")

    t.say("Click and type at 150 %")
    browser.fits("The page fills its pane")
    t.click(*browser.at(130, 52))
    browser.tells("A click reaches the page's button", clicks=1)
    t.click(t.find(f"pane-header-{pane}").at(.3))
    t.wait(lambda: t.state()["pane"] == pane, "A click on the title focuses the shell")
    t.type("clear", enter=True)
    t.type("Write-Output ('SCALED=' + '")
    places = enter_korean(t, "한글")
    x, y, w, h = t.find(f"terminal-surface-{pane}").visible
    t.check(all(x <= p[0] <= x + w and y <= p[1] <= y + h for p in places), "The candidates' place is inside the terminal")
    t.type("')", enter=True)
    shows(t, "SCALED=한글", "Composed text arrives", pane)

    t.say("Copy, paste and interrupt")
    row = next(i for i, line in enumerate(t.text(pane).splitlines()) if line.startswith("SCALED="))
    t.ask("clipboard", text="(nothing copied)")
    t.drag(cell(t, pane, .1, row + .5), cell(t, pane, 10.9, row + .5))
    t.keys("ctrl+shift+c")
    t.wait(lambda: t.ask("clipboard")["text"] == "SCALED=한글", f"The selection is copied exactly")
    t.keys("escape")
    t.ask("clipboard", text="Write-Output ('PASTED=' + 'OK')")
    t.keys("ctrl+shift+v")
    t.keys("enter")
    shows(t, "PASTED=OK", "Ctrl+Shift+V pastes", pane)
    interrupts(t, pane, pid)

    t.say("Resize, maximize, restore and move the window")
    x, y, w, h = frame(handle)
    size = lambda: tuple(t.state()["size"])
    start = size()
    move(handle, x, y, w - 240, h - 150)
    t.wait(lambda: abs(size()[0] - start[0] + 160) < 2 and abs(size()[1] - start[1] + 100) < 2, "Resizing by 240 x 150 pixels takes 160 x 100 points")
    small = size()
    t.settle()
    continuous("Resized")
    command(handle, "maximize")
    t.wait(lambda: size() != small, "It maximizes")
    t.settle()
    t.shot("maximized")
    continuous("Maximized")
    command(handle, "restore")
    t.wait(lambda: size() == small, "It is restored to its size")
    x, y, *_ = frame(handle)
    move(handle, x + 60, y + 30)
    t.wait(lambda: frame(handle)[:2] == (x + 60, y + 30), "It moves")
    t.settle()
    continuous("Moved")
    browser.tells("The page kept its state", clicks=1)

    tear(t, pane, pid)
    continuous("At the end")


def tear(t, pane, pid):
    t.say("Drag a tab into a window of its own")
    main = t.windows()[0]["id"]
    t.action("NewTab")
    t.wait(lambda: len(t.order()) == 2 and t.state()["pane"] != pane and t.state()["ready"], "A second tab opens", 20)
    t.settle()
    tab, moved = t.state()["tab"], t.pid(t.state()["pane"])
    x, y, w, h = t.state()["area"]
    state = lambda window: t.ask("state", window=window)
    pids = lambda window: [m.get("pid") for m in state(window)["metadata"].values()]
    others = lambda: [n for n in t.windows() if n["id"] != main and n["desktop"] and n["shown"]]
    t.window = main
    t.move(t.find(f"tab-{tab}").at(.3))
    t.press()
    t.move((x + w * .5, y + h * .5), seconds=1)
    # Only the Mac carries a live window; here a preview stands in until the drop.
    t.check(not others(), "No window opens before the drop")
    t.shot("carried")
    t.release()
    t.wait(others, "The drop opens a window", 15)
    t.wait(lambda: len(t.order()) == 1, "The tab leaves the first window", 15)
    new = others()[0]["id"]
    t.wait(lambda: state(new)["ready"] and moved in pids(new), "The new window has its same shell", 15)
    t.window = new
    t.settle()
    t.shot("own-window")
    t.say("Drag it back")
    home = next(n for n in t.windows() if n["id"] == main)["bounds"]
    here = next(n for n in t.windows() if n["id"] == new)["bounds"]
    t.window = main
    bar = t.find(f"tab-{t.order()[0]}").at(.9)
    t.window = new
    back = next(e for e in t.elements() if re.fullmatch(r"tab-\d+", e.path[-1]))
    t.move(back.at(.3))
    t.press()
    t.move((home[0] - here[0] + bar[0], home[1] - here[1] + bar[1]), seconds=1)
    t.release()
    t.window = main
    t.wait(lambda: len(t.order()) == 2 and moved in pids(main), "The tab is in the first window again, with its same shell", 15)
    t.select_tab(0)
    t.settle()
