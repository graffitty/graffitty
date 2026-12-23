"""Ctrl+D ends the shell of the open tab, and the leaving tab keeps its coloured
text until it is gone, in Flat 2D and Flat 3D.

Not covered: that the memory of the closed terminal and of the 3D world is given
back, which the app does not tell; and asking a leaving picture for more detail,
which the app cannot do. The text's sharpness on the way stands in for that."""
import os
import runpy
import sys
import time
from pathlib import Path

CASES = Path(__file__).parents[1]
sys.path.append(str(CASES / "flat-world"))
import _phone  # Finds the other suites' helpers.
from _pictures import MAGENTA, Spot, steep
from _touch import calm, main_view, new_tab, released

menus = runpy.run_path(str(CASES / "android-runtime/android-touch-menus.py"))
WORLDS = {"flat-2d": "main-menu-1-2", "flat-3d": "main-menu-1-3"}
TIMEOUT = 400


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def worlds(t):
    """Open the list of worlds, and tell which are chosen."""
    menus["open_view"](t)
    for _ in range(8):  # The row is below the fold.
        if t.has("main-menu-23") and t.find("main-menu-23").visible[3] >= 39:
            break
        x, y = t.find("main-menu").at(.5, .8)
        t.swipe((x, y), (x, y - 180), end_hold=.2)
        menus["rest"](t)
    t.tap("main-menu-23")
    t.wait(lambda: t.has(WORLDS["flat-2d"]), "The list of worlds opens", quiet=True)
    time.sleep(.4)
    return [world for world, row in WORLDS.items() if menus["mark"](t, row)[1]]


def select(t, world):
    worlds(t)
    t.tap(WORLDS[world])
    t.wait(lambda: t.state()["world"] == world, f"A tap in the menu selects {world}")
    t.check(worlds(t) == [world], "The menu marks it, and no other")
    t.shot(f"{world}-menu")
    t.key("BACK")
    t.wait(lambda: not t.has("menu-icons"), "Back closes the menu", quiet=True)


def leave_tab(t, world):
    t.say(f"{world}: a second tab with coloured text")
    select(t, world)
    t.action("TabTransitionNone")
    tab = new_tab(t)
    if t.state()["world"] != world:
        select(t, world)
    t.action("TabTransitionPushPull")
    pane = t.state()["pane"]
    shell = t.pid(pane)
    t.type("clear; printf '\\033[38;2;255;0;255mRETAINED_STATE_0123456789\\nABCDEFGHIJKLMN\\n\\033[0m'", enter=True)
    t.wait(lambda: "RETAINED_STATE_0123456789" in t.text(pane) and "printf" not in t.text(pane), "The text arrives", quiet=True)
    calm(t)
    main_view(t)
    before = t.capture()
    still = Spot(t, before, MAGENTA)
    t.need(still.box and still.bright > 80, "The text is painted in its colour")
    t.shot(f"{world}-before")

    t.say(f"{world}: Ctrl+D, in slow motion")
    seen = []
    with t.slow_motion(12) as slow:
        t.key("CTRL_LEFT", "D")
        begun = time.monotonic()
        while time.monotonic() - begun < 1.5 * slow:
            dead, picture, moving = not alive(shell), t.capture(), "tab" in t.state()["moving"]
            if moving:
                spot = Spot(t, picture, MAGENTA)
                seen.append((dead, spot, picture))
            elif seen:
                break
    t.check(tab not in t.order() and not alive(shell), "The shell has ended, and its tab is gone")
    late = [(spot, picture) for dead, spot, picture in seen if dead and spot.box and spot.bright > 40]
    t.need(len(late) >= 3, f"With the shell dead, the leaving tab still shows its text ({len(late)} of {len(seen)} pictures)")
    first, picture = late[0]
    picture.convert("RGB").save(t.folder / f"{world}-leaving.png")
    t.shots.append(f"{world}-leaving.png")
    t.check(first.weight > still.weight * .4, f"The text is whole, not a part of it ({first.weight / still.weight:.0%} of its colour)")
    area = t.state()["area"]
    sharp = [steep(t.pixels(p, area).convert("RGB")) for p in (before, picture)]
    t.check(sharp[1] > sharp[0] * .5, f"It is still drawn sharp ({sharp[0]:.2f} before, {sharp[1]:.2f} leaving)")
    t.check(any(abs(spot.width / still.width - 1) > .02 for spot, _ in late), "It moves away in depth")
    t.settle(30)
    left = Spot(t, t.capture(), MAGENTA)
    t.check(not left.box or left.weight < still.weight * .02, "Nothing of it is left")


def play(t):
    first = t.state()["pane"]
    shell = t.pid(first)
    t.check(t.state()["world"] == "flat-2d", "A phone starts in Flat 2D")
    t.check(worlds(t) == ["flat-2d"] and t.has(WORLDS["flat-3d"]), "Both built-in worlds are in the menu, and Flat 2D is chosen")
    t.key("BACK")
    t.wait(lambda: not t.has("menu-icons"), "Back closes the menu", quiet=True)
    for world in WORLDS:
        leave_tab(t, world)
    t.say("Back to Flat 2D")
    select(t, "flat-2d")
    t.type("printf 'SURVIVOR_%s\\n' OK", enter=True)
    t.wait(lambda: "SURVIVOR_OK" in t.text(first), "The first terminal still takes typing")
    t.check(t.pid(first) == shell, "It kept its shell")
    released(t, first)
