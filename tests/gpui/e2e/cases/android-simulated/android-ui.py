"""Not covered here: the floating ⋯ menu and Touch to start, which only phone builds
have, and the microphone's gestures, which would record from the real microphone."""
import time
from urllib.parse import urlsplit

from _touch import KEYBOARD, MICROPHONE, TEXT_SIZE, Finger, Relay, apart, calm, dot, inside, main_view, pan, phone, remote_server, servers_page, strip, tap_tab, workspace

SETUP = {"server_config": remote_server()}
# A menu item the app refuses, which raises a warning.
REFUSED = """
[[menu.items]]
label = "View::Refused setting"
action = "SetWorldSetting"
world = "flat-2d"
setting = "nothing"
value = "Touch dismissal fixture"
"""


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO")
    relay = Relay(urlsplit(t.remote()["url"]).port)
    p = phone(t, f"ws://127.0.0.1:{relay.port}")
    p.client = REFUSED
    with p:
        p.wait(lambda: len(p.order()) == 2 and p.state()["ready"], "The phone connects and lists both tabs")
        p.allow_message("Touch dismissal fixture")
        wide(p)
        buttons(p)
        narrow(p)
        recover(p, relay)
    relay.close()


def message(p, name):
    """Raise a warning, and tap Dismiss."""
    p.menu("Refused setting")
    p.wait(lambda: p.has("dismiss-messages"), "The Messages panel opens")
    p.settle(30)
    p.check(inside([0, 0, *p.state()["size"]], p.find("dismiss-messages").bounds, 0), "Dismiss is on screen")
    p.shot(name)
    p.tap("dismiss-messages")
    p.wait(lambda: not p.has("dismiss-messages"), "A tap dismisses it")
    p.settle(30)


def server_list(p, width):
    """Open the page, look into the form and tap the connected card."""
    home = servers_page(p)
    p.ask("resize", width=width, height=700)
    p.soon(lambda: abs(p.find("server-brand").bounds[2] - width) < 1, f"The page is {width} wide")
    fits = lambda *names: all(p.find(n).bounds[0] >= -1 and sum(p.find(n).bounds[::2]) <= width + 1 for n in names)
    p.check(fits("server-card-0", "add-server", "done"), "The list fits the page")
    p.shot(f"servers-{width}")
    p.tap("add-server")
    p.wait(lambda: p.has("server-save"), "Add server opens the form")
    p.check(fits("server-field-2", "server-save", "server-back"), "The form fits the page")
    p.shot(f"form-{width}")
    p.tap("server-back")
    p.wait(lambda: p.has("server-select-0") and not p.has("server-save"), "Back leaves it")
    # On a computer the connected card shows its workspace; on a phone the page stays.
    p.tap("server-select-0")
    workspace(p, "Tapping the connected server shows its workspace")
    p.check(next(w["id"] for w in p.windows()) == home, "No other window opened")
    p.settle(30)


def wide(p):
    first, second = p.order()
    tap_tab(p, second)
    tap_tab(p, first)
    pane = p.settle(30)["pane"]
    p.type("printf 'UI_%s\\n' 한글", enter=True)
    p.wait(lambda: "UI_한글" in p.text(pane), "Typed text and Korean arrive")
    calm(p)
    p.say("Messages, Servers and About answer to a finger")
    message(p, "messages")
    server_list(p, 841)
    p.action("Info")
    p.wait(lambda: p.has("about-text"), "About opens")
    p.shot("about")
    p.tap("close-log")
    p.wait(lambda: not p.has("about-text"), "OK closes it")
    p.settle(30)


def buttons(p):
    p.say("Drag the keyboard button")
    pane, start = p.state()["pane"], p.find(KEYBOARD).at()
    before, view = p.text(pane), p.state()["view"]
    finger = Finger(p, start)
    time.sleep(.45)  # The hold that unlocks a floating button.
    finger.by(-160, -120)
    p.soon(lambda: apart(p.find(KEYBOARD).at(), finger.at) < 4, "It follows the finger")
    finger.lift()
    p.settle(30)
    placed = p.find(KEYBOARD).at()
    p.check(apart(placed, (start[0] - 160, start[1] - 120)) < 4, "It stays where it was dropped")
    p.check(p.text(pane) == before and p.state()["view"] == view and not p.has("touch-keys"), "The terminal and the keyboard never noticed")

    p.say("The keys lift the buttons that they would cover")
    low = p.find(MICROPHONE).bounds
    strip(p, True)
    top = p.find("touch-keys").bounds[1]
    p.check(all(p.find(n).bounds[1] + p.find(n).bounds[3] <= top + 1 for n in (KEYBOARD, TEXT_SIZE, MICROPHONE)), "Every button is above the keys")
    p.shot("keys")
    strip(p, False)
    p.check(apart(p.find(KEYBOARD).at(), placed) < 1 and p.find(MICROPHONE).bounds == low, "They return when the keys close")

    p.say("Two fingers move the view")
    before = p.state()["view"]
    pan(p, 90, 60)
    now = p.settle(30)["view"]
    p.check(abs(now["x"] - before["x"]) + abs(now["y"] - before["y"]) > 10, "The view moves")
    p.check(not p.state()["moving"], "No finger is left down")
    main_view(p)


def narrow(p):
    p.say("Fold the phone to 400 by 800")
    p.ask("resize", width=400, height=800)
    p.settle(30)
    p.check(all(inside([0, 0, 400, 800], p.find(n).bounds, 0) for n in (KEYBOARD, TEXT_SIZE, MICROPHONE)), "Every floating button stays on screen")
    message(p, "messages-narrow")
    server_list(p, 400)
    main_view(p)
    p.settle(30)
    p.check(inside(p.state()["area"], p.box(p.state()["pane"])), "Main View shows the whole terminal")
    p.shot("narrow")


def recover(p, relay):
    p.say("Lose the server, then reconnect")
    # GPUI keeps the lost workspace on screen; the card tells that it is lost.
    pane, shell = p.state()["pane"], p.pid(p.state()["pane"])
    relay.cut()
    servers_page(p)
    p.soon(lambda: dot(p, 0) != "green", "The server's card no longer says connected", 10)
    p.shot("lost")
    relay.open = True
    p.soon(lambda: dot(p, 0) == "green", "It connects again", 40)
    p.shot("recovered")
    p.tap("done")
    workspace(p)
    p.wait(lambda: str(pane) in p.state()["panes"], "The workspace is back")
    p.check(p.pid(pane) == shell, "Its shell is the same")
    p.type("echo BACK-$((40+2))", enter=True)
    p.wait(lambda: "BACK-42" in p.text(pane), "It takes typing")
