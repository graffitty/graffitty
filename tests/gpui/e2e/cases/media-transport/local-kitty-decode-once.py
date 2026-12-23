import base64
import io
import random
import tempfile
from pathlib import Path

from PIL import Image

MAGENTA, CYAN = (255, 0, 255), (0, 255, 255)
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def fixture(color, number):
    """A new 96 x 96 PNG each time: one colour, a transparent corner, and a mark in its first pixel."""
    image = Image.new("RGBA", (96, 96), (*color, 255))
    image.paste((0, 0, 0, 0), (64, 64, 96, 96))
    image.putpixel((0, 0), (number & 255, number >> 8 & 255, number >> 16 & 255, 0))
    file = io.BytesIO()
    image.save(file, "PNG")
    return file.getvalue()


def play(t):
    pane = t.state()["pane"]
    pid, number = t.pid(pane), random.randint(1, 0x7fffffff)

    def count(color, picture=None):
        data = (picture or t.capture(draw=True)).convert("RGB").getdata()
        return sum(all(abs(a - b) < 40 for a, b in zip(p, color)) for p in data)

    def send(escape):
        t.type(f"printf '\\033[2J\\033[5;1H{escape}'", enter=True)

    def transparent(color):
        """The image is whole, and its transparent corner shows the terminal."""
        picture = t.capture(draw=True).convert("RGB")
        near = lambda p: all(abs(a - b) < 40 for a, b in zip(p, color))
        spots = [(i % picture.width, i // picture.width) for i, p in enumerate(picture.getdata()) if near(p)]
        left, top = min(x for x, _ in spots), min(y for _, y in spots)
        right, bottom = max(x for x, _ in spots) + 1, max(y for _, y in spots) + 1
        share = len(spots) / ((right - left) * (bottom - top))
        corner = picture.getpixel((right - 4, bottom - 4))
        t.check(abs(share - 8 / 9) < .02 and not near(corner), f"All of it is drawn but its transparent corner ({share:.1%} of its box)")
        scale = picture.width / t.state()["size"][0]
        box = t.find(f"terminal-surface-{pane}").bounds
        row = box[3] / t.state()["panes"][str(pane)]["rows"]
        t.check(abs(left / scale - box[0]) < 3 and abs(top / scale - (box[1] + 4 * row)) < 3, "It starts at the fifth row, where it was put")

    base = {c: count(c) for c in (MAGENTA, CYAN)}
    for color, name in ((MAGENTA, "magenta"), (CYAN, "cyan")):
        t.say(f"Send a {name} PNG" + (" with the same image ID" if color == CYAN else " through the terminal"))
        send(f"\\033_Ga=T,f=100,i={number},q=2;{base64.b64encode(fixture(color, number)).decode()}\\033\\\\")
        t.wait(lambda: count(color) > base[color] + 1000, "The terminal shows it")
        t.settle()
        transparent(color)
        t.shot(name)
        if color == CYAN:
            t.check(count(MAGENTA) <= base[MAGENTA] + 20, "The old picture is gone")

    t.say("Restart the app: the image is still there")
    t.relaunch(SETUP["client"])
    t.wait(lambda: count(CYAN) > base[CYAN] + 1000, "The new app shows the same image")
    transparent(CYAN)
    t.shot("reattached")
    t.say("Delete it")
    t.type(f"printf '\\033_Ga=d,d=I,i={number},q=2\\033\\\\'", enter=True)
    t.wait(lambda: count(CYAN) <= base[CYAN] + 20, "It disappears")

    t.say("Send one as a temporary file")
    # Kitty deletes only files in the temporary directory with this name in them.
    file = Path(tempfile.gettempdir()) / f"tty-graphics-protocol-{number}.png"
    file.write_bytes(fixture(MAGENTA, number + 1))
    try:
        send(f"\\033_Ga=T,f=100,t=t,i={number},q=2;{base64.b64encode(str(file).encode()).decode()}\\033\\\\")
        t.wait(lambda: count(MAGENTA) > base[MAGENTA] + 1000, "The terminal shows it")
        t.settle()
        transparent(MAGENTA)
        t.check(not file.exists(), "The server deletes the file")
    finally:
        file.unlink(missing_ok=True)
    t.check(t.pid(pane) == pid, "The shell is the same throughout")
