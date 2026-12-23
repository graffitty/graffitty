"""Desktop notifications of programs (OSC 99 and OSC 9) and the visual bell.
Only the desktop banner is replaced, by this case's helper. Ported from a
Windows replay: Windows and its banners are not covered, nor is a sound."""
import json
import sys
import time
from pathlib import Path

from _tty import Tty

GRAPH = Path(__file__).parents[1] / "agent-graph"
sys.path.append(str(GRAPH))
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    # The same stand-in for `gft --desktop-notification` as that case.
    import importlib.util
    spec = importlib.util.spec_from_file_location("system_notification", GRAPH / "system-notification.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    folder = t.home / "helper"
    folder.mkdir()
    # The real helper also takes a banner away after its time limit.
    timer = """        limit = message["show"]["timeout"]
        if limit > 0: threading.Timer(limit / 1000, answer, [json.dumps({"native_id": message["show"]["native_id"], "clicked": False})]).start()
"""
    (folder / "helper.py").write_text(module.HELPER.replace('    elif "close" in message', timer + '    elif "close" in message'))
    wrapper = folder / "gft"
    wrapper.write_text(f'#!/bin/sh\n[ "$1" = --desktop-notification ] && exec python3 "{folder}/helper.py"\nexec "{t.env["GRAFFITTY_BIN"]}" "$@"\n')
    wrapper.chmod(0o755)
    t.env["GRAFFITTY_BIN"] = str(wrapper)
    t.relaunch(video=True)

    def shown():
        log = folder / "shown"
        return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

    def notice(text):
        t.wait(lambda: any(text in json.dumps(n, ensure_ascii=False) for n in shown()), f"The desktop gets “{text}”", 15)
        return next(n for n in shown() if text in json.dumps(n, ensure_ascii=False))

    def answer(notification, clicked=True, **more):
        with (folder / "answers").open("a") as out:
            out.write(json.dumps({"native_id": notification["native_id"], "clicked": clicked, **more}) + "\n")

    osc = lambda meta, text="": f"\x1b]99;{meta};{text}\x1b\\"
    tty = Tty(t)
    home, owner = t.state()["tab"], tty.pane
    t.say("A program asks what notifications can do, then sends one")
    tty.write(osc("i=cap:p=?") + "\x1b[c")
    t.wait(lambda: "\x1b[?" in tty.received, "The program gets its answers")
    capabilities, attributes = tty.received.split("\x1b[?", 1)
    parts = dict(part.split("=", 1) for part in capabilities.removeprefix("\x1b]99;i=cap:p=?;").removesuffix("\x1b\\").split(":"))
    want = dict(a="focus,report", c="1", o="always,unfocused,invisible", p="title,body,icon,buttons,alive,close,?",
                s="system,silent,error,warn,warning,info,question", w="1")  # And `u` elsewhere: macOS has no urgency levels.
    t.check(parts == want, f"The capabilities come first, complete ({capabilities!r})")
    t.check(attributes.endswith("c"), f"The device attributes follow ({attributes!r})")
    since = len(tty.received)
    tty.write(osc("i=notice:a=focus,report:c=1:d=0", "완료 café") + osc("i=notice:p=body:d=0", "Readable body")
              + osc("i=notice:p=buttons", "Inspect\u2028Continue"))
    first = notice("완료 café")
    text = json.dumps(first, ensure_ascii=False)
    t.check(all(part in text for part in ("Readable body", "Inspect", "Continue")), f"It has the title, the body and both buttons ({text[:300]})")
    tty.write(osc("i=alive:p=alive"))
    expected = osc("i=alive:p=alive", "notice")
    tty.got(expected, "The program sees that it is alive", since)

    t.say("Choose a visual bell in a second tab")
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2 and t.state()["tab"] != home, "The second tab opens")
    t.settle()
    other = t.state()["pane"]
    editor = lambda: t.state()["editor"] or {}
    t.menu("Terminal Bell…")
    t.wait(editor, "Terminal Bell opens", quiet=True)
    t.settle()

    def fill(value):
        t.keys("cmd+a")
        t.type(value)
        t.wait(lambda: editor()["text"] == value, f"The field reads {value}", quiet=True)
    fill("-1")
    t.click("submit-editor")
    t.settle()
    t.check("between" in str(editor().get("message")), f"A negative duration is refused ({editor().get('message')})")
    fill("1600")
    t.click("bell-inactive-field")
    fill("#ff000080")
    t.click("submit-editor")
    t.settle()
    t.check(editor().get("message") == "Bell preferences applied.", f"The new bell is applied ({editor().get('message')})")
    t.shot("bell-dialog")
    t.click("cancel-rename")

    t.say("Click a button of the notification")
    answer(first, button=2)
    t.wait(lambda: t.state()["pane"] == owner and t.state()["tab"] == home, "The first terminal comes back")
    t.settle()
    expected += osc("i=notice", "2") + osc("i=notice:p=close")
    tty.got(expected, "The program gets the button, then the closing", since)
    answer(first, button=2)
    # Its reply would come before that of a later question.
    tty.write(osc("i=alive:p=alive"))
    expected += osc("i=alive:p=alive")
    tty.got(expected, "A second click on it does nothing", since)

    t.say("Replace, expire and close notifications")
    tty.write(osc("i=replace:a=report", "Old one"))
    old = notice("Old one")
    tty.write(osc("i=replace:a=report", "New one"))
    new = notice("New one")
    t.check(new["native_id"] != old["native_id"], "The new one replaces the old")
    answer(old)
    tty.write(osc("i=alive:p=alive"))
    expected += osc("i=alive:p=alive", "replace")
    tty.got(expected, "A click on the replaced one does nothing", since)
    answer(new, clicked=False)
    tty.write(osc("i=expiry:a=report:c=1:w=100", "Expires"))
    late = notice("Expires")
    expected += osc("i=expiry:p=close")
    tty.got(expected, "One with a time limit closes by itself", since)
    answer(late)
    tty.write(osc("i=close:c=1", "Close me"))
    notice("Close me")
    tty.write(osc("i=close:p=close"))
    expected += osc("i=close:p=close")
    tty.got(expected, "The program can close one; the late click sent nothing", since)

    t.say("Ring the bell")
    tty.write("\x1b]9;OSC9 terminator is not bell\x07\x1b[2J\x1b[2;1HBELL STABLE TEXT\x1b[?25l", "BELL STABLE TEXT")
    answer(notice("OSC9 terminator is not bell"), clicked=False)
    t.settle()
    body = t.find(f"terminal-surface-{owner}").bounds
    empty = tty.box(20, 10, 40, 10)
    red = lambda picture: (lambda p: p[0] - p[2])(t.pixels(picture, empty).resize((1, 1)).getpixel((0, 0)))
    before = t.shot("bell-before")
    t.check(t.changed(before, body) == 0 and abs(red(before)) < 15, "The byte that ends OSC 9 rings no bell")
    levels, pictures, deadline = [], [], time.monotonic() + 10
    banners = len(shown())
    base = red(before)
    tty.send("\x07")
    while time.monotonic() < deadline and not (levels and max(levels) > 40 and levels[-1] <= 1):
        pictures.append(t.capture())
        levels.append(red(pictures[-1]) - base)
    peak = levels.index(max(levels))
    t.check(max(levels) > 40, f"The terminal flashes red ({[round(n) for n in levels]})")
    fading = levels[peak:]
    t.check(len({round(n) for n in fading}) >= 4 and all(b <= a + 1 for a, b in zip(fading, fading[1:])), "The flash fades evenly")
    for name, index in (("bell-peak", peak), ("bell-middle", peak + len(fading) // 2)):
        pictures[index].convert("RGB").save(t.folder / f"{name}.png")
        t.shots.append(f"{name}.png")
    t.settle()
    t.shot("bell-after")
    t.check(t.changed(before, body) == 0, "The terminal looks as before afterwards")
    t.check(len(shown()) == banners, "A bell alone sends no banner to the desktop")

    t.say("Close a terminal that has a notification")
    t.select_tab(1)
    t.wait(lambda: t.state()["pane"] == other, "The second tab is shown", quiet=True)
    t.type(r"printf '\033]99;i=closed:a=report;closed\007'; exit", enter=True)
    closed = notice('"closed"')
    t.wait(lambda: len(t.order()) == 1, "Its tab closes")
    t.settle()
    answer(closed)
    tty.write(osc("i=alive:p=alive"))
    expected += osc("i=alive:p=alive")
    tty.got(expected, "A click on its notification does nothing", since)
    t.check(t.state()["pane"] == owner, "The first terminal keeps the focus")
    tty.finish()
