"""Live terminals through splits, tabs, scrolling and copying, in Flat 3D.
The last stages need the Chromium host app (`mise run gpui:e2e:build`). GPUI
has no undo for a tile divider or a dropped tile: those steps are not covered."""
import secrets
import sys
from pathlib import Path

from PIL import ImageChops

from harness import address

sys.path.insert(0, str(Path(__file__).parents[1] / "flat-world"))
from _pictures import GREEN, Spot, crop, from_here  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}
# Echoes the bytes it gets in hexadecimal until Return.
RAW = ("import os,sys,termios,tty; old=termios.tcgetattr(0); tty.setraw(0); os.write(1,b'\\033[?2004hRAW-READY\\r\\n'); got=b''\n"
       "while not got.endswith(b'\\r'): got+=os.read(0,1000)\n"
       "termios.tcsetattr(0,termios.TCSANOW,old); print('\\033[?2004l\\nGOT:'+got.hex()+':END')\n")


def play(t):
    t.set_world("flat-3d")
    t.set_physics(False)
    first, home = t.state()["pane"], t.state()["tab"]
    look = lambda pane: t.state()["panes"][str(pane)]
    lines = lambda pane: t.text(pane).splitlines()
    alive = lambda pid: __import__("subprocess").run(["kill", "-0", str(pid)], capture_output=True).returncode == 0

    t.say("Use a real shell")
    marker = secrets.token_hex(4)
    t.type(f"echo {marker}:$$:$(pwd)", enter=True)
    t.wait(lambda: any(line.startswith(f"{marker}:") for line in lines(first)), "The shell answers")
    _, pid, folder = next(line for line in lines(first) if line.startswith(f"{marker}:")).strip().split(":")
    t.check(int(pid) == t.pid(first), "Its process id is the server's")
    t.check(Path(folder).resolve().is_relative_to(t.home.resolve()), "It runs in the test's own folder")
    t.type("printf '\\033[2J\\033[H\\033[48;2;0;255;0m      \\033[0m \\346\\274\\242\\345\\255\\227 \\355\\225\\234\\352\\270\\200 \\303\\251\\n\\033]0;LIVE-TITLE\\007'", enter=True)
    t.wait(lambda: "漢字 한글 é" in t.text(first), "Wide and accented letters arrive")
    t.wait(lambda: any("LIVE-TITLE" in n for n in t.titles()), "The program's title is on the tab")
    t.settle(20)
    picture = t.shot("shell")
    t.check(Spot(t, picture, GREEN).box, "Its colour is painted")

    t.say("The cursor changes its shape")
    looks = []
    for shape in (2, 4, 6):  # Block, underline and bar, none blinking.
        t.type(f"clear; printf '\\033[{shape} q'", enter=True)
        t.settle(20)
        x, y, w, h = t.find(f"terminal-surface-{first}").visible
        part = crop(t, t.capture(draw=True), (x, y, 60, 40)).convert("L")
        looks.append(sum(part.point(lambda v: v > 200).histogram()[1:]))
    t.check(looks[0] > looks[1] * 1.5 and looks[0] > looks[2] * 1.5 and looks[1] != looks[2], f"Block, underline and bar are painted apart ({looks} bright pixels)")
    t.type("printf '\\033[2 q'", enter=True)

    t.say("Split right, then down")
    second = t.split(first)
    third = t.split(second, "split_down")
    panes = [first, second, third]
    pids = {p: t.pid(p) for p in panes}
    t.check(len(set(pids.values())) == 3, "Each pane has a shell of its own")
    for pane in panes:
        t.type_into(pane, f"echo only-$(({pane}+900)); stty size")
        t.wait(lambda: f"only-{pane + 900}" in t.text(pane), "The shell answers", quiet=True)
        t.check(all(f"only-{pane + 900}" not in t.text(other) for other in panes if other != pane), f"t{pane} alone gets the text")
        t.soon(lambda: f"{look(pane)['rows']} {look(pane)['columns']}" in t.text(pane), f"t{pane}'s shell knows its size ({look(pane)['rows']} x {look(pane)['columns']})")

    t.say("Drag the divider")
    x, y, w, h = t.rect(first)
    before = look(first)["columns"]
    t.drag(t.on_sheet(x + w + 4, y + h / 2), t.on_sheet(x + w + 124, y + h / 2))
    t.settle(20)
    t.check(t.rect(first)[2] > w + 80 and look(first)["columns"] > before, "The first pane is wider")
    t.type_into(first, "clear; stty size")
    t.soon(lambda: f"{look(first)['rows']} {look(first)['columns']}" in t.text(first), "Its shell knows the new size")
    left, top, width, height = t.state()["area"]
    x, y, w, h = t.rect(first)
    t.drag(t.on_sheet(x + w + 4, y + h / 2), t.on_sheet(left + width - 5, y + h / 2))
    t.settle(20)
    t.check(all(t.rect(p)[2] > 60 and look(p)["columns"] > 2 for p in panes), "No pane collapses at the edge")
    t.check({p: t.pid(p) for p in panes} == pids, "Every shell runs on")
    x, y, w, h = t.rect(first)
    t.drag(t.on_sheet(x + w + 4, y + h / 2), t.on_sheet(left + width / 2, y + h / 2))
    t.settle(20)

    t.say("Drop a tile on another's bottom edge")
    t.move(t.find(f"pane-header-{first}").at(.2))
    t.press()
    x, y, w, h = t.rect(second)
    t.move(t.on_sheet(x + w / 2, y + h - 12), seconds=.6)
    # The outline keeps pulsing: wait for it, not for stillness.
    calm = []
    t.wait(lambda: calm.append(t.state()["rects"]) or len(calm) > 8 and all(r == calm[-1] for r in calm[-8:]), "The proposal holds still", quiet=True)
    preview = t.shot("tiling-drop-preview")
    t.release()
    t.settle(20)
    t.shot("tiling-drop-committed")
    share = t.outlined(preview, t.rect(first), (142, 202, 255))
    t.check(share > .7, f"It lands where its outline was drawn ({share:.0%})")
    t.check({p: t.pid(p) for p in panes} == pids, "Every shell runs on")

    t.say("Move a pane beyond the edge, fit it and return")
    t.set_tiling(False)
    t.click(t.find(f"pane-header-{third}").at(.2))
    from_here(t)
    t.gft("pane", "list")  # It clears the terminal once.
    t.type_into(third, "clear; echo KEEP_$((40+2)); stty size")
    t.wait(lambda: "KEEP_42" in t.text(third), "The shell answers")
    size, start = (look(third)["rows"], look(third)["columns"]), t.rect(third)
    t.place(third, left + width * .7, start[1], start[2], start[3])
    t.settle(20)
    t.check((look(third)["rows"], look(third)["columns"]) == size, "Being partly off screen does not resize it")
    view = t.state()["view"]
    t.double_click(t.find(f"pane-header-{third}").at(.2))
    t.settle(20)
    t.check(t.state()["view"] != view, "A double click on its title fits it")
    t.double_click(t.find(f"pane-header-{third}").at(.2))
    now = t.settle(20)["view"]
    t.check(all(abs(now[k] - view[k]) < .5 for k in ("scale", "x", "y")), "Another returns to the view before")
    t.place(third, *start)
    t.settle(20)
    t.check(t.pid(third) == pids[third] and "KEEP_42" in t.text(third), "Its shell and output are kept")
    t.say("Close that pane")
    t.header(third, "close")
    t.wait(lambda: third not in t.tab_panes(), "It is gone")
    t.soon(lambda: not alive(pids[third]), "Its shell has ended")
    for pane in (first, second):
        t.type_into(pane, "echo STILL_$((40+2))")
        t.soon(lambda: "STILL_42" in t.text(pane), f"t{pane} still answers")

    t.say("Tabs keep views of their own")
    t.set_tiling(True)
    t.settle(20)
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2 and t.state()["tab"] != home and t.state()["pane"] not in panes, "A second tab opens")
    t.settle(20)
    other, tab = t.state()["pane"], t.state()["tab"]
    shell = t.pid(other)
    t.move((left + width / 2, top + height / 2))
    t.pinch(.6)
    t.pan(50, 30)
    away = t.settle(20)["view"]
    t.select_tab(t.order().index(home))
    t.check(t.settle(20)["view"]["scale"] == 1 and t.tab_panes() == [first, second], "The first tab has its layout and view")
    t.drag(t.find(f"tab-{tab}").at(.3), t.find(f"tab-{home}").at(.05))
    t.wait(lambda: t.order() == [tab, home], "The second tab moves to the front")
    t.select_tab(0) if t.state()["tab"] != tab else None
    now = t.settle(20)["view"]
    t.check(all(abs(now[k] - away[k]) < .5 for k in ("scale", "x", "y")) and t.pid(other) == shell, "It has its own view and shell")
    t.click(t.find(f"tab-{home}").at(.3))
    t.click(t.find(f"tab-{tab}").at(.3))
    t.type("clear; echo ARRIVED_$((40+2))", enter=True)
    t.settle(20)
    t.soon(lambda: [line.strip() for line in lines(other)].count("ARRIVED_42") == 1, "Text typed during the flight arrives once")
    t.check(all("ARRIVED" not in t.text(p) for p in (first, second)) if t.state()["tab"] == home else True, "It reaches no other pane")

    t.say("Scroll half a row")
    t.action("FitToMainView") if t.state()["view"]["scale"] != 1 else None
    t.settle(20)
    t.run("seq 1 200", other, "200")
    t.settle(20)
    surface = t.find(f"terminal-surface-{other}")
    before = crop(t, t.capture(draw=True), surface.visible)
    t.move(surface.at(.5, .5))
    t.scroll(10, steps=4)
    t.settle(20)
    at = look(other)["scroll"]
    after = crop(t, t.shot("half-a-row"), surface.visible)
    t.check(0 < at < 1.5 and at % 1 > .05, f"The view is between two rows ({at:.2f} rows up)")
    t.check(ImageChops.difference(before, after).getbbox() is not None and t.has("terminal-scroll-bar"), "The rows move, and the scroll bar shows")
    t.keys("escape") if t.state()["prefix"] else None
    t.scroll(-400, steps=8)

    t.say("A full-screen program")
    rows = look(other)["rows"]
    t.type("printf '\\033[?1049h\\033[?1000h\\033[?1006h\\033[2J\\033[HFULL-SCREEN'; read -rsd m; printf '\\033[?1006l\\033[?1000l\\033[?1049l'", enter=True)
    t.wait(lambda: "FULL-SCREEN" in t.text(other), "It takes the screen")
    t.settle(20)
    t.check(look(other)["rows"] == rows and look(other)["history"] == 0 and "200" not in t.text(other), "It has the whole grid, and shows no older output")
    t.click(surface.at(.5, .5))
    t.wait(lambda: look(other)["history"] > 0, "It gets the mouse press")
    t.soon(lambda: "200" in t.text(other), "The older output is back")

    t.say("Copy text and paste it")
    word = "漢字한글é"
    octal = "".join(f"\\{b:03o}" for b in word.encode())
    t.type(f"clear; printf '{octal}\\n'", enter=True)
    t.wait(lambda: t.text(other).strip().splitlines()[:1] == [word], "The word is on the first row")
    t.settle(20)
    x, y, w, h = t.find(f"terminal-surface-{other}").bounds
    cell = h / look(other)["rows"]
    t.double_click((x + 14, y + cell * .5))
    t.action("Copy")
    t.soon(lambda: t.ask("clipboard")["text"] == word, f"A double click selects the word ({t.ask('clipboard')['text']!r})")
    script = t.home / "raw.py"
    script.write_text(RAW)
    t.type(f"clear; python3 {script}", enter=True)
    t.wait(lambda: "RAW-READY" in t.text(other), "The program reads raw bytes")
    t.action("Paste")
    t.keys("enter")
    want = (b"\x1b[200~" + word.encode() + b"\x1b[201~\r").hex()
    t.soon(lambda: f"GOT:{want}:END" in t.text(other).replace("\n", ""), "The paste arrives in brackets, byte for byte")

    t.say("A Chromium pane and its owner")
    from_here(t)
    owner = t.state()["pane"]
    page = t.home / "page.html"
    page.write_text("<title>FORM</title><body style='margin:0;background:#0f0'><textarea style='position:fixed;inset:20%'></textarea>")
    blocked = ""
    try:
        t.gft("chromium", "open", str(page))
    except RuntimeError as error:
        blocked = f" (blocked: {str(error)[-200:]})"
    t.need(not blocked, "A Chromium pane opens beside its owner" + blocked)
    t.wait(lambda: len(t.tab_panes()) == 2, "It is in its owner's tab")
    browser = next(p for p in t.tab_panes() if p != owner)
    page_at = f"pane-{browser}"
    green = lambda: Spot(t, t.capture(), "0;255;0", t.find(page_at).visible).box
    t.wait(lambda: t.has(page_at) and green(), "Its page is painted", 25)
    x, y, w, h = t.find(page_at).bounds
    t.click((x + w / 2, y + h / 2))
    t.type("typed text")
    typed = lambda: '"typed text"' in t.gft("chromium", "eval", "-t", address(browser), "--expression", "document.querySelector('textarea').value")
    t.wait(typed, "What is typed reaches the page")
    t.click(t.find(f"pane-header-{owner}").at(.2))
    t.keys("cmd+t")
    t.wait(lambda: t.state()["tab"] not in (home, tab), "An unrelated tab opens")
    t.settle(20)
    unrelated, elsewhere = t.state()["pane"], t.state()["tab"]
    shells = t.pid(owner), t.pid(unrelated)
    t.gft("pane", "run", "--side", "right", "--of", address(browser))
    t.wait(lambda: len(t.tab_panes(tab)) == 3, "A terminal asked for beside the browser joins its tab")
    temporary = next(p for p in t.tab_panes(tab) if p not in (browser, owner))
    shell = t.pid(temporary)
    t.check(shell not in shells, "It has a shell of its own")
    t.select_tab(t.order().index(tab)) if t.state()["tab"] != tab else None
    t.shot("browser")
    t.header(temporary, "close")
    t.soon(lambda: not alive(shell), "Closing it ends its shell")
    t.settle(20)
    t.check(set(t.tab_panes(tab)) == {browser, owner} and t.tab_panes(elsewhere) == [unrelated] and (t.pid(owner), t.pid(unrelated)) == shells, "The browser, its owner and the other tab are untouched")

    t.say("Drag the owner to another tab: the browser goes along")
    t.move(t.find(f"pane-header-{owner}").at(.2))
    t.press()
    t.move((t.at[0] + 30, t.at[1] + 20), seconds=.3)
    t.move(t.find(f"tab-{elsewhere}").at(.4), seconds=.6)
    t.wait(lambda: "tabs" not in t.state()["moving"], "The tabs make room", quiet=True)
    t.move(t.find(f"tab-{elsewhere}").at(.5), seconds=.3)  # It made room for a new tab.
    t.wait(lambda: (t.state()["view"] or {}).get("tab") == elsewhere, "The other tab opens under the pointer")
    x, y, w, h = t.state()["area"]
    t.move((x + w * .8, y + h * .5), seconds=.4)
    t.release()
    t.wait(lambda: {browser, owner} <= set(t.tab_panes(elsewhere)), "Both are in the other tab")
    t.settle(20)
    t.soon(lambda: t.has(page_at) and green(), "The page is painted there")
    t.check(typed(), "The page keeps what was typed")
    t.check((t.pid(owner), t.pid(unrelated)) == shells, "Every shell runs on")
    t.shot("browser-moved")
