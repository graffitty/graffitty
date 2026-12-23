"""A program that asks for the background gets the colour in use (OSC 11), also
after another world and another Appearance."""
import re
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _tty import Tty  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal.background]\ncolor = "#204060"\n'}


def play(t):
    tty = Tty(t)

    def asked():
        """The colour a program is told, as 8-bit channels."""
        since = len(tty.received)
        tty.write("\x1b]11;?\x07")
        found = t.wait(lambda: re.search(r"\x1b\]11;rgb:(\w+)/(\w+)/(\w+)", tty.received[since:]), "The terminal answers", quiet=True)
        return "#" + "".join(part[:2] for part in found.groups()).lower()

    def painted():
        color = t.pixels(t.capture(draw=True), tty.box(20, 8, 10, 4)).getpixel((20, 20))
        return "#" + "".join(f"{c:02x}" for c in color)

    first = asked()
    t.check(first == "#204060", f"It is the configured colour ({first})")
    for world in ("flat-3d", "flat-2d"):
        t.say(f"Change the world to {world}")
        t.set_world(world)
        t.settle()
        now = asked()
        t.check(now == "#204060", f"The answer is the same ({now})")
    t.say("A program sets a colour of its own, and takes it back")
    tty.write("\x1b]11;#603010\x07")
    now = asked()
    t.check(now == "#603010", f"It is told its own colour ({now})")
    t.check(painted() != "#204060", f"Which is painted ({painted()})")
    tty.write("\x1b]111\x07")
    now = asked()
    t.check(now == "#204060", f"Then the configured one again ({now})")
    tty.finish()
