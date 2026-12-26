"""A program chooses the mouse pointer over its terminal with OSC 22.

Not covered: how the system draws each pointer, which a windowless run cannot show."""
from _osc import Tty

SETUP = {"client": '[effects]\nprofile = "off"\n'}
SHAPES = {"wait": "Wait", "progress": "Progress", "move": "Move", "help": "Help", "all-scroll": "Move",
          "pointer": "PointingHand", "default": "Arrow", "text": "IBeam"}


def play(t):
    tty = Tty(t)
    t.move(*t.find(f"pane-{t.state()['pane']}").at(.5, .5))
    shows = lambda name: t.soon(lambda: t.state()["pointer"] == SHAPES[name], f"{name} shows {SHAPES[name]}")
    for name in SHAPES:
        tty.write(f"\x1b]22;{name}\x1b\\")
        shows(name)

    t.say("A program puts the pointer back")
    tty.write("\x1b]22;=text\x1b\\\x1b]22;>wait\x1b\\")
    shows("wait")
    tty.write("\x1b]22;<\x1b\\")
    shows("text")
    tty.finish()
