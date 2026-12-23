"""A wrong password is corrected without disturbing the server already connected,
and the saved server signs in again after a restart.

Whole numbers cannot be read back as fractions here;
instead the saved list must be the same after each sign-in."""
import json
from urllib.parse import urlsplit

from _phone import SERVERS, choose
from _touch import released
from phone import PACKAGE, shell

WRONG = "intentionally-incorrect"
TIMEOUT = 400


def saved(t):
    """The app's saved servers, as text."""
    found = shell("run-as", PACKAGE, "find", ".", "-name", "remote-connections.json").split()
    return shell("run-as", PACKAGE, "cat", found[0]) if found else "[]"


def picture(t, name):
    return t.pixels(t.capture(), t.find(name).visible).convert("RGB")


def green(t, index):
    return sum(g > 180 and r < 140 and b < 190 for r, g, b in picture(t, f"server-card-{index}").get_flattened_data()) > 20


def bright(part):
    """Dots are low; letters are not. The eye at the right end is left out."""
    return sum(min(c) > 150 for c in part.crop((0, 0, part.width * 3 // 4, part.height)).get_flattened_data())


def servers(t, count):
    choose(t, SERVERS)
    t.wait(lambda: t.has(f"server-card-{count - 1}"), "The server list opens", quiet=True)
    t.settle_page()


def opened(t, message):
    t.wait(lambda: sum(w["desktop"] for w in t.windows()) == 2 and not t.has("server-card-0") and t.state()["ready"], message, 40)
    t.settle(30)


def ask_password(t):
    t.wait(lambda: t.has("server-password-eye"), "The form asks for the password")
    t.settle_page()
    t.reveal("server-field-3", "server-form")


def play(t):
    port = urlsplit(t.remote()["url"]).port
    pane, shell_pid = t.state()["pane"], t.pid(t.state()["pane"])

    t.say("Add a server with a wrong password, and do not remember it")
    servers(t, 1)
    t.tap("add-server")
    t.wait(lambda: t.has("server-field-2"), "The form opens", quiet=True)
    t.settle_page()
    for index, text in ((2, f"127.0.0.1:{port}/recovery"), (3, WRONG)):
        t.reveal(f"server-field-{index}", "server-form")
        t.fill(f"server-field-{index}", text, clear=True)  # The form opens with the address already chosen.
    t.reveal("server-remember", "server-form")
    ticked = picture(t, "server-remember").tobytes()
    t.tap("server-remember")
    t.settle_page()
    t.need(picture(t, "server-remember").tobytes() != ticked, "Remember password is switched off")
    t.shot("wrong")
    t.tap("server-save")
    t.wait(lambda: t.has("server-card-1") and not t.has("server-form"), "Its card is in the list", 30)
    t.settle_page()
    t.check(green(t, 0) and not green(t, 1), "It is not connected; the first server still is")
    t.shot("failed")
    entries = json.loads(saved(t))
    t.check(entries[1]["url"] == f"ws://127.0.0.1:{port}/recovery", "The bare address is saved in full")
    t.check(WRONG not in json.dumps(entries) and not entries[1]["remember"], "The password is not saved")

    t.say("Open it again and correct the password")
    t.tap("server-more-1")
    t.wait(lambda: t.has("server-edit"), "Its menu opens", quiet=True)
    t.tap("server-edit")
    ask_password(t)
    hidden = bright(picture(t, "server-field-3"))
    t.shot("masked")
    t.check(hidden > 100, "The rejected password is still in the field")
    t.tap("server-password-eye")
    t.wait(lambda: bright(picture(t, "server-field-3")) > hidden * 1.3, "It was masked: the eye shows its letters")
    t.shot("shown")
    t.tap("server-password-eye")
    t.fill("server-field-3", t.remote()["token"], clear=True)
    t.tap("server-save")
    opened(t, "The corrected password connects it, and its workspace opens")
    t.check(t.pid(pane) == shell_pid, "It is the same server's terminal")
    text = saved(t)
    entry = json.loads(text)[1]
    t.check(WRONG not in text and t.remote()["token"] not in text, "No password is in the saved list")
    t.check(entry["url"] == f"ws://127.0.0.1:{port}/recovery" and entry["hostname"], "The list has the full address and the server's name")
    servers(t, 2)
    t.check(green(t, 0) and green(t, 1), "Both servers are connected")
    t.shot("both")

    t.say("Restart, and use the saved server")
    t.relaunch()
    t.wait(lambda: t.window_kind(), "The first server connects again", 40)
    t.enter()
    t.wait(lambda: str(pane) in t.state()["panes"], "Its terminal is there", quiet=True)
    servers(t, 2)
    t.check(green(t, 0) and not green(t, 1), "The other one is in the list, not connected")
    t.tap("server-select-1")
    ask_password(t)
    t.fill("server-field-3", t.remote()["token"], clear=True)
    t.shot("again")
    t.tap("server-save")
    opened(t, "The saved server signs in again")
    t.check(json.loads(saved(t))[1] == entry, "Its saved settings are unchanged")
    t.check(t.pid(pane) == shell_pid, "The terminal is still the same")
    t.type("echo KEPT-$((40+2))", enter=True)
    t.wait(lambda: "KEPT-42" in t.text(pane), "It takes typing")
    released(t, pane)
