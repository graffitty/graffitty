"""A program that asks for focus events (DECSET 1004) hears when its pane gets
and loses the keyboard, once per change. A program that does not ask hears nothing.

Not covered: another app coming to the front, which a windowless run cannot show."""
from _osc import Tty

SETUP = {"client": '[effects]\nprofile = "off"\n'}
ON, IN, OUT = "\x1b[?1004h", b"\x1b[I", b"\x1b[O"


def play(t):
    desks = lambda: [w["id"] for w in t.windows() if w["desktop"]]
    first = t.state()["pane"]
    second = t.split(first)
    t.type_into(first, "true")
    asks = Tty(t, first, "asks")
    asks.send(ON)
    t.wait(lambda: asks.title().startswith("write 1,"), "A program asks for focus events", quiet=True)
    t.click(t.find(f"pane-header-{second}").at(.3))
    t.wait(lambda: t.state()["pane"] == second, "The other pane gets the keyboard", quiet=True)
    silent = Tty(t, second, "silent")
    heard = lambda tty: (tty.folder / "received").read_bytes()
    t.wait(lambda: heard(asks) == OUT, f"The program hears that its pane lost the keyboard {heard(asks)}")

    t.say("Go back to it")
    t.click(t.find(f"pane-header-{first}").at(.3))
    t.wait(lambda: heard(asks) == OUT + IN, f"It hears that the keyboard is back {heard(asks)}")
    t.settle()
    t.check(heard(asks) == OUT + IN, "It hears it once")
    t.check(heard(silent) == b"", "The program that did not ask hears nothing")

    t.say("Another window comes to the front")
    window = desks()[0]
    t.action("NewWindow")
    t.wait(lambda: len(desks()) == 2, "It opens")
    t.wait(lambda: heard(asks) == OUT + IN + OUT, f"The program hears that it lost the keyboard {heard(asks)}")
    t.window = window
    t.ask("activate")
    t.wait(lambda: heard(asks) == (OUT + IN) * 2, f"It hears that its window is in front again {heard(asks)}")

    t.say("Leave the tab without a transition and return")
    t.open_tabs(2)
    t.wait(lambda: heard(asks) == (OUT + IN) * 2 + OUT, "The departing terminal hears focus-out before it stops streaming")
    t.select_tab(0)
    t.wait(lambda: heard(asks) == (OUT + IN) * 3, "The returning terminal hears focus-in once its mode is known")
    t.check(heard(silent) == b"", "The silent terminal stays silent across tabs")
    t.window = None
    for tty in (asks, silent):
        (tty.folder / "finish").touch()
