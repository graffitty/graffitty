"""Everything around the terminal answers to a finger: tabs, messages, the server list,
the floating menu and its buttons, two-finger moves, and coming back from an outage.

Not covered: recording with the microphone, which has no sound source here and would
use a speech account; the case only checks that a tap asks Android's permission."""
import runpy
import time
from pathlib import Path
from urllib.parse import urlsplit

import _agents  # noqa: F401  (finds the other suites' helpers)
from _phone import INFO, SERVERS, choose, screen_texts
from _touch import KEYBOARD, MICROPHONE, TEXT_SIZE, Finger, Relay, apart, calm, inside, main_view, new_tab, pan, released, tap_tab
from phone import PACKAGE, adb

lifecycle = runpy.run_path(str(Path(__file__).parent / "android-lifecycle.py"))
shared = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/android-ui.py"))
green, message = lifecycle["green"], shared["message"]
SETUP = {"connect": False, "client": shared["REFUSED"]}
TIMEOUT = 500


def play(t):
    relay = Relay(urlsplit(t.remote()["url"]).port)
    adb("reverse", f"tcp:{relay.port}", f"tcp:{relay.port}")
    try:
        t.sign_in(url=f"ws://127.0.0.1:{relay.port}")
        t.allow_message("Touch dismissal fixture")
        first = t.state()["pane"]
        around(t, first)
        menus(t)
        buttons(t, first)
        recover(t, relay, first)
        released(t, first)
    finally:
        adb("reverse", "--remove", f"tcp:{relay.port}", check=False)
        relay.close()


def on_screen(t, *names):
    """All of each target is inside the app's window."""
    width, height = t.windows()[0]["bounds"][2:]
    return all(inside([0, 0, width, height], t.find(name).bounds, 1) for name in names)


def around(t, first):
    t.say("Tabs, messages and the server list")
    home = t.state()["tab"]
    second = new_tab(t)
    tap_tab(t, home)
    tap_tab(t, second)
    tap_tab(t, home)
    t.type("printf 'UI_%s\\n' OK", enter=True)
    t.wait(lambda: "UI_OK" in t.text(first), "Typed text arrives")
    calm(t)
    message(t, "messages")
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-card-0"), "The server list opens")
    t.settle_page()
    t.check(on_screen(t, "server-card-0", "add-server"), "The list fits the screen")
    t.shot("servers")
    t.tap("add-server")
    t.wait(lambda: t.has("server-field-2"), "Add server opens the form")
    t.settle_page()
    t.check(t.find("server-form").bounds[2] <= t.windows()[0]["bounds"][2] + 1, "The form fits the screen")
    t.shot("form")
    if t.keyboard():
        t.key("BACK")
        t.wait(lambda: not t.keyboard(), "The keyboard closes", quiet=True)
        t.settle_page()
    t.tap("server-back")
    t.wait(lambda: t.has("server-select-0") and not t.has("server-form"), "Back leaves it")
    t.settle_page()
    t.tap("server-select-0")
    time.sleep(1.5)
    t.check(t.has("server-card-0"), "A tap on the connected server stays on the list")
    t.enter()
    t.check(t.state()["pane"] == first, "Touch to start opens the workspace")


def menus(t):
    t.say("The floating menu")
    area = t.state()["area"]
    if t.has("collapse-menu"):  # The way to the server list left it open.
        t.tap("collapse-menu")
        t.wait(lambda: t.has("expand-menu"), "It folds", quiet=True)
    t.tap("expand-menu")
    t.wait(lambda: t.has("collapse-menu"), "It opens")
    for number, name in ((1, "Shell"), (3, "View"), (5, "Help")):
        t.tap(f"menu-group-{number}")
        t.wait(lambda: t.has("main-menu"), f"Its {name} icon opens a menu")
        time.sleep(.4)
        t.check(on_screen(t, "main-menu"), f"The {name} menu is on screen")
        t.shot(f"menu-{name.lower()}")
        t.tap((3, t.state()["size"][1] * .6))  # Beside the menu.
        t.wait(lambda: not t.has("main-menu"), "A tap beside it closes it")
        if not t.has("collapse-menu"):
            t.tap("expand-menu")
            t.wait(lambda: t.has("collapse-menu"), "The icons open again", quiet=True)
        time.sleep(.4)
    t.tap("collapse-menu")
    t.wait(lambda: t.has("expand-menu"), "Its arrow folds it")
    t.check(t.state()["area"] == area, "It never takes room from the workspace")
    choose(t, INFO)
    t.wait(lambda: t.has("about-text"), "About opens")
    t.shot("about")
    t.tap("close-log")
    t.wait(lambda: not t.has("about-text"), "OK closes it")
    t.settle(30)


def buttons(t, first):
    t.say("Drag the keyboard button")
    main_view(t)
    before, view, start = t.text(first), t.state()["view"], t.find(KEYBOARD).at()
    finger = Finger(t, start)
    time.sleep(.45)  # The hold that unlocks a floating button.
    finger.by(-120, -160)
    t.soon(lambda: apart(t.find(KEYBOARD).at(), finger.at) < 4, "It follows the finger")
    finger.lift()
    t.settle(30)
    placed = t.find(KEYBOARD).at()
    t.check(apart(placed, (start[0] - 120, start[1] - 160)) < 4, "It stays where it was dropped")
    t.check(t.text(first) == before and t.state()["view"] == view and not t.keyboard(), "The terminal and the keyboard never noticed")

    t.say("Android's keyboard lifts the buttons it would cover")
    low = t.find(MICROPHONE).bounds
    t.tap(KEYBOARD)
    t.wait(lambda: t.keyboard() and t.has("touch-keys"), "A tap opens the keyboard")
    t.settle(30)
    top = t.find("touch-keys").bounds[1]
    lowest = lambda name: t.find(name).bounds[1] + t.find(name).bounds[3]
    t.soon(lambda: all(lowest(n) <= top + 1 for n in (KEYBOARD, TEXT_SIZE, MICROPHONE, "floating-control-3")), "Every button is above the keys")
    t.shot("keyboard")
    t.key("BACK")
    t.wait(lambda: not t.keyboard() and not t.has("touch-keys"), "Back closes it")
    t.settle(30)
    t.soon(lambda: apart(t.find(KEYBOARD).at(), placed) < 1 and apart(t.find(MICROPHONE).bounds[:2], low[:2]) < 1, "They return")

    t.say("The microphone asks first")
    t.tap(MICROPHONE)
    asked = t.wait(lambda: [text for text in screen_texts() if "record audio" in text.lower()] or t.messages(), "A tap answers", 15)
    t.check("record audio" in str(asked).lower(), "Android asks whether the app may record")
    t.shot("microphone")
    t.key("BACK")
    t.wait(lambda: PACKAGE in t.focused() and "record audio" not in str(screen_texts()).lower(), "Back refuses it", 15)
    t.settle(30)

    t.say("Two fingers move the view")
    before = t.state()["view"]
    pan(t, 90, 60)
    now = t.settle(30)["view"]
    t.check(abs(now["x"] - before["x"]) + abs(now["y"] - before["y"]) > 10, "The view moves")
    t.check(not t.state()["moving"], "No finger is left down")
    main_view(t)
    t.check(inside(t.state()["area"], t.box(t.state()["pane"])), "Main View shows the whole terminal")
    t.check(on_screen(t, KEYBOARD, TEXT_SIZE, MICROPHONE), "Every floating button is on screen")


def recover(t, relay, first):
    t.say("Lose the server, then get it back")
    shell = t.pid(first)
    relay.cut()
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-card-0"), "The server list opens", quiet=True)
    t.settle_page()
    t.wait(lambda: not green(t), "Its card no longer says connected", 20)
    t.shot("lost")
    relay.open = True
    t.wait(lambda: green(t), "It connects again by itself", 60)
    t.enter()
    t.wait(lambda: str(first) in t.state()["panes"] and t.pid(first) == shell, "The same terminal is back", 20)
    t.type("echo BACK-$((40+2))", enter=True)
    t.wait(lambda: "BACK-42" in t.text(first), "It takes typing")
