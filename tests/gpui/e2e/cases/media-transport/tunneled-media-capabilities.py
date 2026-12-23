"""Through a tunnel the app looks local, but cannot share the GPU: a page then
comes as video, and never as PNG pictures. The tunnel passes on only bytes, as
`ssh -L` does. Real SSH, a second computer and a failing GPU import are not
covered here."""
import base64
import io
import json
import re
import socket
import threading
from collections import Counter

from PIL import Image

from _halves import Halves, Trace

from harness import free_port

PORT = free_port()
SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {PORT}\n'}
LOSSY = 45  # Video changes colours a little.
ORANGE = 255, 128, 0


class Tunnel:
    """A Unix socket that forwards bytes to the server's, and counts the page's pictures by format."""
    def __init__(self, path, target):
        self.target, self.used, self.formats = target, 0, Counter()
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(str(path))
        self.listener.listen()
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            near, _ = self.listener.accept()
            far = socket.socket(socket.AF_UNIX)
            far.connect(self.target)
            self.used += 1
            for a, b, back in ((near, far, False), (far, near, True)):
                threading.Thread(target=self.copy, args=(a, b, back), daemon=True).start()

    def copy(self, source, target, back):
        tail = b""
        try:
            while data := source.recv(65536):
                target.sendall(data)
                if back:
                    seen, tail = tail + data, (tail + data)[-300:]
                    for header in re.finditer(rb'\{[^{}]{0,280}"type":"chromium"[^{}]{0,280}\}', seen):
                        if header.end() > len(seen) - len(data):
                            self.formats[json.loads(header[0])["format"]] += 1
        except OSError:
            pass
        for link in (source, target):
            try:
                link.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def orange(t):
    data = t.capture(draw=True).convert("RGB").getdata()
    return sum(all(abs(a - b) < 40 for a, b in zip(p, ORANGE)) for p in data)


def play(t):
    owner = t.state()["pane"]
    t.gft("pane", "list")  # Learns the shell's access while the shell has the keyboard.
    pid, direct = t.pid(owner), t.env["GRAFFITTY_SERVER_DESCRIPTOR"]
    t.say("Without a tunnel: a page as shared GPU pictures, and an image from a file")
    page = Halves.open(t, owner)
    trace, chromium = Trace(t, page.pane), page.host()["pid"]
    page.shows("#f020c0", "#20e0e0", "Local")
    t.wait(trace.shared, "The app shares the GPU's pictures")
    t.set_physics(False)
    t.set_tiling(False)
    t.place(owner, 930, 100, 320, 300)
    page.resize(850, 640)

    file = t.home / "source.png"
    png = io.BytesIO()
    Image.new("RGB", (96, 96), ORANGE).save(png, "PNG")
    file.write_bytes(png.getvalue())

    def rest():
        """The next app starts on the terminal."""
        t.click(t.find(f"pane-header-{owner}").at(.3))
        t.settle()

    def same(label):
        t.check(page.host()["pid"] == chromium and t.pid(owner) == pid, f"{label}: Chromium and the shell are the same")

    t.say("Start the app again through a tunnel")
    descriptor = json.loads(t.server.descriptor.read_text())
    tunnel = Tunnel(t.home / "tunnel.sock", descriptor["local"]["url"].removeprefix("ipc://"))
    descriptor["local"]["url"] = f"ipc://{t.home}/tunnel.sock"
    (t.home / "tunnel.json").write_text(json.dumps(descriptor))
    rest()
    t.env["GRAFFITTY_SERVER_DESCRIPTOR"] = str(t.home / "tunnel.json")
    t.relaunch(video=True)
    t.need(tunnel.used, "The app's connection goes through the tunnel")
    page.ready()
    same("Tunnel")

    def video(label, act):
        before, passed = trace.count(), tunnel.formats.total()
        act()
        after = trace.count()
        t.check(after[2] > before[2] and tunnel.formats.total() > passed, f"{label}: the page arrives as new video pictures ({after[2] - before[2]})")
        t.check(not trace.shared(), f"{label}: the GPU is not shared")

    video("Tunnel", lambda: page.paint("#f0d020", "#2050e0", "Tunnel", LOSSY))
    t.check(trace.codecs() and trace.codecs() <= {"Hevc", "H264", "Av1"}, f"It is a real video format {sorted(trace.codecs())}")

    def resize():
        page.resize(700, 480)
        page.paint("#9030e0", "#20d0b0", "Tunnel resized", LOSSY)
        page.rounded("Tunnel resized")
    video("Resized", resize)

    def use():
        t.click(page.at(130, 38))
        t.type("tunnel")
        t.wait(lambda: page.eval("i.value") == "tunnel", "The page gets typed text")
    video("In use", use)

    t.say("Hide the page, change it and show it again")
    rest()
    tab = t.state()["tab"]

    def hide():
        t.action("NewTab")
        t.wait(lambda: t.state()["tab"] != tab, "Another tab opens")
        t.settle()
        page.eval("paint('#20d040','#d04020')")
        t.select_tab(t.order().index(tab))
        page.shows("#20d040", "#d04020", "Tunnel shown again", LOSSY)
    video("Shown again", hide)

    t.say("An image file through the tunnel stays when the file is gone")
    rest()
    empty = orange(t)
    t.type(f"printf '\\033[2J\\033[3;1H\\033_Ga=T,f=100,t=f,i=77,q=2;{base64.b64encode(str(file).encode()).decode()}\\033\\\\'", enter=True)
    t.wait(lambda: orange(t) > empty + 1000, "The terminal shows the image")
    file.unlink()
    t.relaunch(video=True)
    page.ready()
    t.wait(lambda: orange(t) > empty + 1000, "A new app through the tunnel shows it, without the file")
    page.shows("#20d040", "#d04020", "Tunnel again", LOSSY)
    same("Tunnel again")
    t.check(tunnel.formats and set(tunnel.formats) <= {"hevc", "h264", "av1"}, f"No picture of the page came as PNG or JPEG {dict(tunnel.formats)}")

    t.say("A client over TCP gets video too")
    rest()
    with t.guest("network", t.remote()["url"], t.remote()["token"]) as guest:
        there = Halves(guest, page.pane)
        there.owner, there.graph = page.owner, page.graph
        there.ready()
        before = trace.count()
        page.eval("paint('#f020c0','#20e0e0')")
        there.shows("#f020c0", "#20e0e0", "Network", LOSSY)
        t.check(trace.count()[2] > before[2], "New video pictures were sent")
        guest.soon(lambda: orange(guest) > empty + 1000, "It shows the image too")

    t.say("Without the tunnel again")
    t.env["GRAFFITTY_SERVER_DESCRIPTOR"] = direct
    t.relaunch(video=True)
    page.ready()
    t.wait(trace.shared, "The app shares the GPU's pictures again")
    before = trace.count()
    page.paint("#f0d020", "#2050e0", "Local again")
    t.check(trace.count()[0] > before[0] and trace.count()[1:] == before[1:], "New pictures come without video")
    same("Local again")
    t.wait(lambda: orange(t) > empty + 1000, "The image is there", quiet=True)
