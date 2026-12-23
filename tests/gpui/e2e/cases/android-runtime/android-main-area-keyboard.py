"""The shared main area follows the phone: turned, with Android's keyboard, and
against a computer on the same server.

The server list belongs to the phone alone, so the case signs in there.
Not covered: Overview itself. A view moved by hand stands in for it, and it must keep
the shared area too."""
import runpy
import time
from pathlib import Path

from _touch import middle, remote_server

SETUP = {"server_config": remote_server(), "client": "[effects]\nprofile = \"off\"\n"}
TIMEOUT = 480
turned = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/main-area-keyboard.py"))["turned"]


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO")
    t.select_tab(0)
    pane = t.settle(30)["pane"]
    shell, font = t.pid(pane), t.state()["metadata"][str(pane)]["font_metrics"]
    remote = t.remote()
    with t.guest("computer", remote["url"], remote["token"]) as other:
        other.wait(lambda: str(pane) in other.state()["panes"], "The computer shows the first tab", quiet=True)
        other.settle(30)
        time.sleep(3.2)  # The server keeps the size for whoever used it in the last 3 seconds.
        t.tap(middle(t))
        for name, turn in (("portrait", 0), ("landscape", 1)):
            turned(other, t, pane, name, lambda: t.rotate(turn))
            size = t.state()["size"]
            t.check((size[0] > size[1]) == bool(turn), f"The app is drawn {name} ({size[0]:.0f} by {size[1]:.0f})")
        t.check(t.pid(pane) == shell, "The shell is the same throughout")
        t.check(t.state()["metadata"][str(pane)]["font_metrics"] == font, "So is the text size")
        t.rotate(0)
