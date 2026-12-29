"""The packaged app from sign-in to typing: menus, dialogs, Fit to Pane, and
editing with the real keyboard.
Unicode, menus and restarts have their own cases.
Not covered: a physical phone, and icons as pictures (they are only on the screenshots)."""
from _phone import FIT_PANE, INFO, KEYBOARD, SERVERS, Gboard, choose, full_height, reachable
from _touch import calm, grid, inside, main_view, released, split, zoom

# A menu item the app refuses, which raises a warning.
SETUP = {"client": """
[[menu.items]]
label = "View::Refused setting"
action = "SetWorldSetting"
world = "flat-2d"
setting = "nothing"
value = "Native dismissal fixture"
"""}


def play(t):
    pane, shell = t.state()["pane"], t.pid(t.state()["pane"])
    t.allow_message("Native dismissal fixture")
    t.geometry()
    t.check(t.insets[1] > 0 and t.insets[3] > 0, f"The window leaves room for Android's bars ({t.insets})")

    t.say("Dismiss a message")
    t.menu("Refused setting")
    t.wait(lambda: t.has("dismiss-messages"), "The Messages panel opens")
    t.settle(30)
    reachable(t, "dismiss-messages")
    t.shot("message")
    t.tap("dismiss-messages")
    t.wait(lambda: not t.has("dismiss-messages"), "A tap dismisses it")
    t.settle(30)

    t.say("Servers, and back through the logo")
    choose(t, SERVERS)
    t.wait(lambda: t.has("home-start") and t.has("server-card-0"), "The menu opens the server list")
    t.settle_page()
    reachable(t, "home-start", "server-card-0", "add-server", "home-connection", "home-settings")
    t.shot("servers")
    t.tap("home-settings")
    t.wait(lambda: t.has("home-font-cache"), "Settings shows the cache control")
    t.settle_page()
    t.shot("font-cache-hint")
    t.tap("home-connection")
    t.wait(lambda: t.has("server-select-0"), "The server list returns")
    t.tap("server-select-0")
    t.settle_page()
    t.check(t.has("home-start"), "Tapping a connected server stays in the list")
    for turn in (0, 1):
        t.rotate(turn)
        t.settle_page()
        t.need(t.has("home-start-bubble"), "A server is ready")
        t.tap(t.find("home-header").at(.04))
        t.settle_page()
        t.check(t.has("home-start"), "Blank header space leaves the server list open")
    t.rotate(0)
    t.settle_page()
    t.tap("home-start")
    t.wait(lambda: not t.has("home-start") and t.state()["ready"], "The logo opens the workspace")
    t.settle(30)

    t.say("The Info dialog")
    choose(t, INFO)
    t.wait(lambda: t.has("about-text"), "The dialog opens")
    reachable(t, "close-log")
    t.shot("info")
    t.tap("close-log")
    t.wait(lambda: not t.has("about-text"), "OK closes it")
    t.settle(30)

    t.say("Fit one of two panes")
    second = split(t, pane, "split_down")
    zoom(t, .5)  # A pane that already fits would go to the overview instead.
    before = t.box(second)
    choose(t, FIT_PANE)
    t.wait(lambda: t.box(second)[2] > before[2] * 1.5, "Fit to Pane makes the focused pane larger")
    t.settle(30)
    t.check(inside(t.state()["area"], t.box(second), 6), "It is whole in the main area")
    t.shot("fitted")
    main_view(t)
    t.tap(f"pane-header-{second}-close")
    t.wait(lambda: t.state()["closing"] or second not in t.tab_panes(), "The close button acts", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: second not in t.tab_panes(), "The second pane closes")
    calm(t)
    main_view(t)

    t.say("Type, correct and commit with the real keyboard")
    size = grid(t)
    reachable(t, KEYBOARD)
    t.type("printf '<%s>\\n' '")
    t.settle(30)
    board = Gboard(t).open()
    t.wait(lambda: grid(t)[1] < size[1], "The terminal gives up rows for the keyboard")
    t.settle(30)
    t.check(grid(t)[0] == size[0], f"It keeps its columns ({size} to {grid(t)})")
    keys = t.find("touch-keys").bounds
    t.check(t.box(pane)[1] + t.box(pane)[3] <= keys[1] + 1, "The whole terminal is above the keyboard")
    board.tap("cat⌫r ")
    t.wait(lambda: "' 'car" in " ".join(t.text(pane).split("\n")) or "'car" in t.text(pane), "The corrected word is on the command line")
    t.shot("typed")
    board.close()
    full_height(t, size, "Every row returns")
    t.type("'", enter=True)
    t.wait(lambda: "<car >" in t.text(pane), "The shell got exactly <car >")
    t.check(t.pid(pane) == shell, "The shell is the same throughout")
    calm(t)
    released(t, pane)
