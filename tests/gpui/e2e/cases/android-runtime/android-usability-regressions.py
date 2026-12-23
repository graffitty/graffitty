"""Letters are really drawn, the server's CPU reading moves, Android's keyboard hides
nothing you need, and after leaving the only server you can come back to the same shell.

Not covered: keyboards of phone makers; this one is Gboard."""
import runpy
from pathlib import Path

from _phone import SERVERS, choose, full_height
from _touch import KEYBOARD, calm, cell, grid, main_view, middle, released

shared = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/usability-regressions.py"))
SETUP = {"client": shared["REFUSED"]}
TIMEOUT = 500


def play(t):
    pane = t.state()["pane"]
    shell = t.pid(pane)
    t.allow_message("Keyboard inset fixture")
    t.type("GFT_RECONNECT_TOKEN=kept", enter=True)
    shared["glyphs"](t, pane)
    shared["readings"](t, t, pane)
    keyboard(t, pane)
    detach(t, pane, shell)
    released(t, pane)


def keyboard(t, pane):
    t.say("Android's keyboard shortens the terminal")
    t.tap(middle(t))
    calm(t)
    main_view(t)
    size = grid(t)
    t.tap(KEYBOARD)
    t.wait(lambda: t.keyboard() and t.has("touch-keys"), "The keyboard opens")
    calm(t)
    top = t.find("touch-keys").bounds[1]
    area = t.state()["area"]
    t.check(area[1] + area[3] <= top + 1, "The workspace ends above the keys")
    t.soon(lambda: grid(t)[1] < size[1], "The terminal loses rows", 10)
    t.check(grid(t)[0] == size[0], f"And no columns ({size} to {grid(t)})")
    lines = t.text(pane).split("\n")
    prompt = cell(t, pane, 1, max(i for i, line in enumerate(lines) if line.strip()))[1]
    t.check(area[1] < prompt < top, "The prompt is between the tabs and the keys")
    t.shot("keyboard")
    t.menu("Refused setting")
    t.wait(lambda: t.has("dismiss-messages"), "The Messages panel opens")
    t.settle(30)
    # The menu may have closed the keyboard.
    limit = t.find("touch-keys").bounds[1] if t.has("touch-keys") else t.state()["size"][1]
    t.check(t.find("dismiss-messages").at()[1] < limit, "Dismiss is not covered")
    t.shot("message")
    t.tap("dismiss-messages")
    t.wait(lambda: not t.has("dismiss-messages"), "A tap dismisses the message")
    t.settle(30)
    if t.keyboard():
        t.key("BACK")
    full_height(t, size, "Without the keyboard every row is back")


def detach(t, pane, shell):
    t.say("Disconnect the only server")
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-more-0"), "The server list opens", quiet=True)
    t.settle_page()
    t.tap("server-more-0")
    t.wait(lambda: t.has("server-disconnect"), "The card's menu opens")
    t.tap("server-disconnect")
    t.wait(lambda: not t.window_kind(), "The app leaves the server, and the list stays")
    t.settle_page()
    t.shot("disconnected")

    t.say("Open the form, and leave it again")
    t.tap("add-server")
    t.wait(lambda: t.has("server-field-2") and t.keyboard(), "Add server opens the form and the keyboard")
    t.settle_page()
    bottom = t.windows()[0]["bounds"][3]
    for name in ("server-field-3", "server-save"):
        x, y, w, h = t.reveal(name, "server-form").visible
        t.check(y >= 0 and y + h <= bottom + 1 and h > 20, f"{'The password' if name.endswith('3') else 'Connect'} can be scrolled into view above the keyboard")
    t.shot("form")
    if t.keyboard():
        t.key("BACK")
        t.wait(lambda: not t.keyboard(), "Back closes only the keyboard", quiet=True)
    t.settle_page()
    if not t.has("server-back"):
        t.need(False, "The form is still open")
    t.tap("server-back")
    t.wait(lambda: t.has("server-card-0") and not t.has("server-form"), "Its Back button returns to the list")
    t.settle_page()

    t.say("Connect again")
    t.tap("server-select-0")
    t.enter()
    t.wait(lambda: str(pane) in t.state()["panes"] and t.pid(pane) == shell, "The same shell is there", 20)
    t.type("printf 'RECONNECTED_%s\\n' \"$GFT_RECONNECT_TOKEN\"", enter=True)
    t.wait(lambda: "RECONNECTED_kept" in t.text(pane), "It kept its variable and takes typing")
    t.shot("reconnected")
