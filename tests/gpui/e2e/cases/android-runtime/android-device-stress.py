"""Twelve rounds of pinching, panning, tabs, the keyboard, Home and the lock screen,
with a graph and pictures: the app survives, its memory settles, and nothing stays
held.
Not covered: what only a real phone shows, such as its GPU driver, heat, folding, low
memory, touch hardware and the maker's own keyboard."""
import base64
import re
import sys
import threading
import time
from pathlib import Path

from _phone import KEYBOARD, PACKAGE, Gboard, adb, back, calm, leave, main_view, pid, shell
from _touch import middle, new_tab, no_physics, pan, released, split, tap_tab

from _tty import Tty

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _graph import Graph

EMULATOR_ONLY = "it locks the phone"
TIMEOUT = 900
ROUNDS = 12


def memory():
    """The app's memory in MB: all of it, and the part Android counts as graphics."""
    text = shell("dumpsys", "meminfo", PACKAGE, timeout=60)
    number = lambda name: int(re.search(rf"{name}:\s+(\d+)", text)[1]) // 1024
    return number("TOTAL PSS"), number("Graphics")


def exits():
    """Android's own list of how the app has ended."""
    return shell("dumpsys", "activity", "exit-info", PACKAGE).count("ApplicationExitInfo #")


def play(t):
    first = t.state()["pane"]
    phone = [shell("getprop", name).strip() for name in ("ro.product.model", "ro.build.version.release", "ro.hardware.egl")]
    print(f"    {', '.join(phone)}; display scale {shell('wm', 'density').split()[-1]}")
    t.say("Setup: two tabs, a graph and terminal pictures")
    graph = Graph(t)
    graph.node(first)
    second = split(t, first, "split_down")
    graph.node(second)
    graph.connect(first, second)
    other = new_tab(t)
    program = Tty(t)
    for row in range(3):
        pixels = base64.b64encode(bytes((40 + 60 * row, 180, 90)) * 64 * 64).decode()
        parts = [pixels[i:i + 4096] for i in range(0, len(pixels), 4096)]
        for i, part in enumerate(parts):
            program.send(f"\x1b_G{'a=T,f=24,s=64,v=64,q=2,' if i == 0 else ''}m={int(i < len(parts) - 1)};{part}\x1b\\")
    program.write("")
    calm(t)
    t.shot("pictures")
    tabs = t.order()
    app, ended, used = pid(), exits(), []

    t.say(f"{ROUNDS} rounds")
    for turn in range(ROUNDS):
        tap_tab(t, tabs[turn % 2])
        main_view(t)
        t.spread(middle(t), 300, 120)
        pan(t, 60, 90, seconds=.2)
        t.spread(middle(t), 100, 330)
        # The third finger ends the two fingers' gesture.
        x, y = middle(t)
        for phase in ("started", "ended"):
            for finger, dx in ((1, -60), (2, 0), (3, 60)):
                t.touch(phase, x + dx, y, finger)
        t.action("FitToPane")
        t.settle(30)
        t.tap(KEYBOARD)
        t.wait(t.keyboard, "The keyboard opens", quiet=True)
        if turn % 3 == 0:
            leave(t)
            back(t)
        elif turn % 3 == 1:
            t.key("SLEEP")
            time.sleep(1)
            t.key("WAKEUP")
            shell("wm", "dismiss-keyguard")
            t.wait(lambda: PACKAGE in t.focused(), "The screen unlocks", quiet=True)
        else:
            t.key("BACK")
        t.wait(lambda: not t.keyboard() and not t.has("touch-keys"), "The keyboard closes", quiet=True)
        t.settle(30)
        t.need(not t.state()["moving"] and pid() == app, f"Round {turn + 1}: the app is alive and at rest")
        used.append(memory())
        print(f"    round {turn + 1}: {used[-1][0]} MB, {used[-1][1]} MB of it graphics")

    t.say("Back at once, 20 times, while the keyboard still slides in")
    for turn in range(20):
        # The phone itself waits for the keyboard and presses Back, which takes no time.
        watch = "until dumpsys input_method | grep -q mInputShown=true; do sleep .01; done; sleep {}; input keyevent 4"
        back_key = threading.Thread(target=adb, args=("shell", watch.format(turn % 4 * .03)))
        back_key.start()
        t.tap(KEYBOARD)
        back_key.join(30)
        t.wait(lambda: not t.keyboard() and not t.has("touch-keys"), f"Time {turn + 1}: the key strip leaves with the keyboard", 6, quiet=True)
        t.need(not t.has("home-start"), "The workspace stays")
        t.settle(30)
    t.check(pid() == app, "The app is the same all along")
    middle_rounds, last = max(used[3:7]), max(used[-4:])
    t.check(last[0] < middle_rounds[0] * 1.25, f"Memory settles ({middle_rounds[0]} MB in rounds 4 to 7, {last[0]} MB in the last four)")
    t.check(exits() == ended, "Android ended nothing of the app")
    main_view(t)
    t.settle(30)
    look = t.capture().convert("RGB").resize((40, 80))
    t.check(len(set(look.get_flattened_data())) > 20, "The screen shows the workspace, not a blank surface")
    t.shot("after")
    if t.state()["tab"] != tabs[1]:  # A tap on the open tab would arm the prefix key.
        tap_tab(t, tabs[1])
    board = Gboard(t).open()
    start = len(program.received)
    board.tap("ok")
    program.got("ok", "The keyboard types as before", start)
    board.close()
    program.finish()
    released(t, first)
