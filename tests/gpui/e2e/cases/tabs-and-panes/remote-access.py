import json
import socket
from urllib.parse import urlsplit

from harness import free_port

PORT = free_port()
CONFIG = '[remote]\nenabled = {}\nbind_address = "127.0.0.1"\nport = {}\n'
SETUP = {"server_config": CONFIG.format("false", PORT)}


def reaches(address=("127.0.0.1", PORT)):
    try:
        return socket.create_connection(address, timeout=2)
    except OSError:
        return None


def closed(client):
    """Whether the server hung up."""
    client.settimeout(3)
    try:
        return client.recv(1) == b""
    except TimeoutError:
        return False
    except OSError:
        return True


class Dialog:
    """Remote Access Settings, opened from the command line."""
    def __init__(self, t):
        self.t = t

    def __enter__(self):
        t = self.t
        known = {w["id"] for w in t.windows()}
        t.menu("Remote Access Settings…")
        t.wait(lambda: {w["id"] for w in t.windows()} - known, "Remote access settings open")
        t.window = ({w["id"] for w in t.windows()} - known).pop()
        t.wait(lambda: t.has("remote-enabled"), "The settings are ready", quiet=True)
        return self

    def field(self, index, text):
        t = self.t
        t.click(t.find(f"remote-field-{index}"))
        t.keys("cmd+a")
        t.type(text)

    def save(self):
        t, window = self.t, self.t.window
        t.click(t.find("remote-save"))
        t.window = None
        t.wait(lambda: window not in {w["id"] for w in t.windows()}, "The settings are saved")

    def __exit__(self, *_):
        self.t.window = None


def toggle(t, change=None):
    before = t.remote() is not None
    with Dialog(t) as dialog:
        t.click(t.find("remote-enabled").at(.05))
        if change:
            change(dialog)
        t.shot(f"settings-{len(t.shots)}")
        dialog.save()
    t.wait(lambda: (t.remote() is not None) != before, f"Remote access turns {'off' if before else 'on'}")


def sharing(t, enabled):
    pane = t.state()["pane"]
    pid = t.pid(pane)
    t.check((t.remote() is not None) == enabled, f"Remote access starts {'on' if enabled else 'off'}, as configured")
    t.check(bool(reaches()) == enabled, f"Its port is {'open' if enabled else 'closed'}")
    if not enabled:
        t.say("Turn it on in the settings")
        toggle(t)
    first = t.remote()
    t.check(urlsplit(first["url"]).port == PORT, "It listens on the configured port")
    client = reaches()
    t.need(client, "A client can connect")
    t.say("Turn it off")
    toggle(t)
    t.check(closed(client), "The client is disconnected")
    t.check(not reaches(), "The port is closed")
    t.check(t.server.descriptor.is_file(), "The private server file stays")
    private = json.loads(t.server.descriptor.read_text())
    t.check(private["remote"] is None and private["local"], "It has no network password any more")
    t.say("Turn it on again")
    toggle(t)
    t.check(t.remote()["token"] and t.remote()["token"] != first["token"], "The temporary password is new")
    t.check(t.pid(pane) == pid, "The local terminal is untouched")
    t.run("echo still-$((40+2))", pane, "still-42")

    t.say("Set a permanent password")
    password = "test-only permanent password"

    def permanent(dialog):
        t.click(t.find("remote-mode-1"))
        t.wait(lambda: t.has("remote-field-3"), "The password fields show", quiet=True)
        dialog.field(2, password)
        dialog.field(3, password)

        def draft():
            x, y, w, h = t.find("remote-field-2").bounds
            picture = t.capture(draw=True)
            scale = picture.width / next(win["bounds"][2] for win in t.windows() if win["id"] == t.window)
            area = (x + 8, y + 4, x + min(148, w - 8), y + h - 4)
            return picture.crop([round(n * scale) for n in area]).convert("RGB").tobytes()

        masked = draft()
        t.click("remote-eye-2")
        t.wait(lambda: draft() != masked, "The eye reveals the test draft")
        t.click("remote-mode-0")
        t.wait(lambda: not t.has("remote-field-2"), "Temporary mode hides the manual draft")
        t.click("remote-mode-1")
        t.wait(lambda: t.has("remote-field-2") and draft() == masked, "The same password returns masked")
    toggle(t)
    toggle(t, permanent)
    for turn in (1, 2):
        t.check(not t.remote().get("token"), "There is no temporary password")
        with t.guest(f"guest-{turn}", t.remote()["url"], password) as guest:
            guest.wait(lambda: "still-42" in guest.text(), f"The permanent password signs in, time {turn}")
            guest.shot("signed-in")
        toggle(t)
        if turn == 1:
            toggle(t)
    t.check(t.pid(pane) == pid, "The local terminal is untouched")


def play(t):
    sharing(t, False)
    t.say("An unavailable address changes nothing")
    toggle(t)
    before = t.remote()
    with Dialog(t) as dialog:
        dialog.field(0, "192.0.2.1")
        t.click(t.find("remote-save"))
        t.wait(lambda: t.find("remote-settings/remote-enabled").bounds[1] > 30, "The settings show the failure")
        t.shot("bad-address")
        t.click(t.find("remote-cancel"))
    t.check(t.remote() == before and reaches(), "The listener that worked still works")

    t.say("Listen on every address")
    with Dialog(t) as dialog:
        dialog.field(0, "0.0.0.0")
        dialog.save()
    probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    probe.connect(("192.0.2.1", 9))  # Sends nothing; it only picks this computer's own address.
    own = probe.getsockname()[0]
    t.wait(lambda: reaches((own, PORT)), "It can be reached at this computer's network address")
    t.say("Listen on that address only")
    with Dialog(t) as dialog:
        dialog.field(0, own)
        dialog.save()
    t.wait(lambda: not reaches(), "It cannot be reached at 127.0.0.1")
    client = reaches((own, PORT))
    t.check(client, "It can be reached at its own address")
    toggle(t)
    t.check(closed(client) and not reaches((own, PORT)), "Turning it off closes it")
