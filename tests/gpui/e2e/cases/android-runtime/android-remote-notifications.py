"""Programs on the server notify with OSC 9 and OSC 99. The app must take both
without trouble: a phone has no desktop helper to pass them to.
GPUI shows no Android notification for them."""
import time

from _touch import python, released
from phone import PACKAGE, shell

SEND = r"""import sys
sys.stdout.write('\x1b]9;Android remote notification\x07\x1b]99;i=android-e2e;Remote Unicode 한글\x1b\\\nNOTIFICATION_' + 'DONE\n')
sys.stdout.flush()
"""


def play(t):
    pane = t.state()["pane"]
    t.say("A program sends OSC 9 and OSC 99")
    python(t, SEND, "NOTIFICATION_DONE")
    time.sleep(1)  # A failing helper would report by now.
    text = t.text(pane)
    t.check("Android remote" not in text and "Remote Unicode" not in text, "Neither text is printed in the terminal")
    t.check(not t.messages() and not t.has("dismiss-messages"), "The app reports no problem")
    t.check(PACKAGE in t.focused(), "The app stays in front")
    t.check(f"pkg={PACKAGE}" not in shell("dumpsys", "notification", "--noredact").split("Notification List:")[-1].split("\n\n")[0],
            "Android shows no notification of its own")
    t.shot("after")
    t.say("The terminal goes on")
    t.type("printf 'NOTIFICATION_%s\\n' RECOVERED", enter=True)
    t.wait(lambda: "NOTIFICATION_RECOVERED" in t.text(pane), "It takes typing", 15)
    released(t, pane)
