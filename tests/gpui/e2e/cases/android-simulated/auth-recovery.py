import json
import time
from urllib.parse import urlsplit

from _touch import dot, page_picture, phone, remote_server, servers_page, workspace

SETUP = {"server_config": remote_server()}


def play(t):
    port = urlsplit(t.remote()["url"]).port
    with phone(t) as p:
        pane, shell = p.state()["pane"], t.pid(t.state()["pane"])
        first = servers_page(p)
        file = lambda: next((p.home / "state").rglob("remote-connections.json"))
        p.say("Add a server with a wrong password, and do not remember it")
        p.tap("add-server")
        p.wait(lambda: p.has("server-field-3"), "The form opens")
        p.tap("server-field-2")
        p.type(f"127.0.0.1:{port}/recovery")
        p.tap("server-field-3")
        p.type("intentionally-incorrect")
        ticked = page_picture(p, "server-remember").tobytes()
        p.tap("server-remember")
        p.need(page_picture(p, "server-remember").tobytes() != ticked, "Remember password is switched off")
        p.shot("wrong")
        p.tap("server-save")
        p.wait(lambda: p.has("server-card-1") and dot(p, 1) == "orange", "The new server's card reports the failure")
        p.check(dot(p, 0) == "green", "The first server stays connected")
        p.shot("failed")
        saved = json.loads(file().read_text())
        p.check([s["url"] for s in saved][1:] == [f"ws://127.0.0.1:{port}/recovery"], "The bare address is saved in full")
        p.check("intentionally-incorrect" not in json.dumps(saved) and not saved[1]["remember"], "The password is not")

        p.say("Open it again to correct the password")
        # On a computer the card offers a retry; the phone's page asks for the password at once.
        p.tap("server-more-1")
        p.wait(lambda: p.has("server-edit"), "The card's menu opens")
        p.tap("server-edit")
        p.wait(lambda: p.has("server-password-eye"), "Edit opens that server's form")
        hidden = page_picture(p, "server-field-3")
        p.shot("masked")
        # Dots all look alike and are low; letters are not.
        bright = lambda picture: sum(min(c) > 150 for c in picture.crop((0, 0, picture.width * 3 // 4, picture.height)).get_flattened_data())
        p.check(bright(hidden) > 100, "The rejected password is still in the field")
        p.tap("server-password-eye")
        p.wait(lambda: bright(page_picture(p, "server-field-3")) > bright(hidden) * 1.3, "It was masked: the eye shows its letters")
        p.shot("shown")

        p.say("Correct it, and open the server in a window of its own")
        password = t.remote()["token"]
        retype(p, password)
        open_apart(p)
        window = p.wait(lambda: next((w["id"] for w in p.windows() if w["desktop"] and w["id"] != first), None), "The corrected password opens the server", 20)
        workspace(p, "The form closes")
        joined(p, window, pane, shell)
        p.window = None
        p.check("intentionally" not in file().read_text() and password not in file().read_text(), "No password is in the saved list")
        entry = json.loads(file().read_text())[1]
        p.check(entry["url"] == f"ws://127.0.0.1:{port}/recovery" and entry["hostname"], "The list has the full address and now the server's name")

        p.say("The first server never noticed")
        p.window = first
        p.check(p.state()["pane"] == pane and p.pid(pane) == shell, "Its workspace and terminal are the same")
        p.type("echo KEPT-$((40+2))", enter=True)
        p.wait(lambda: "KEPT-42" in p.text(pane), "It takes typing")

        p.say("Restart, and use the saved server")
        p.relaunch()
        p.wait(lambda: str(pane) in p.state()["panes"] and "KEPT-42" in p.text(pane), "The first server connects again", 20)
        first = servers_page(p)
        p.check(p.has("server-card-1") and dot(p, 1) == "grey", "The other one is still in the list, not connected")
        p.tap("server-select-1")
        p.wait(lambda: p.has("server-password-eye"), "Tapping it asks for the password that was not remembered")
        retype(p, password)
        p.shot("again")
        open_apart(p)
        window = p.wait(lambda: next((w["id"] for w in p.windows() if w["desktop"] and w["id"] != first), None), "The saved server signs in again", 20)
        workspace(p, "The form closes")
        joined(p, window, pane, shell)
        p.window = None
        p.check(json.loads(file().read_text())[1] == entry, "Its saved settings are unchanged")
        p.window = first
        p.wait(lambda: p.pid(pane) == shell, "The first server is still connected")


def open_apart(p):
    """Scroll the form to Open in new window, and tap it."""
    x, y, w, h = p.find("server-form").bounds
    place = lambda: next(e.bounds[1] for e in p.elements() if e.name == "server-open-new")
    while place() + 48 > y + h:
        before = place()
        p.swipe((x + 40, y + h - 60), (x + 40, y + h - 220))
        p.wait(lambda: place() < before - 50 or place() + 48 <= y + h, "The form scrolls", quiet=True)  # Less is left near its end.
        last = [None]
        def still():
            last.append(place())
            time.sleep(.1)
            return len(set(last[-4:])) == 1
        p.wait(still, "It comes to rest", quiet=True)  # A tap would only stop it.
    p.tap("server-open-new")


def retype(p, password):
    """Replace what is in the password field."""
    p.tap("server-field-3")
    p.keys("cmd+a")
    p.type(password)


def joined(p, window, pane, shell):
    """The window shows the same server's terminal, live."""
    p.window = window
    p.wait(lambda: p.state()["ready"] and str(pane) in p.state()["panes"], "Its workspace appears", 20)
    p.check(p.pid(pane) == shell, "It is the same server's terminal")
