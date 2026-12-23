"""A page full of text, whose first picture is large, keeps moving through a
10 Mbit/s link: the server must slow down until that picture arrives whole.

GPUI only: it has no shared scenario. The app limits the packets it receives;
a real network is not covered."""
from _link import SETUP, keeps_moving, opened  # noqa: F401

TEXT = """(()=>{const e=document.createElement('p');e.style='position:fixed;top:160px;left:0;font:11px serif;color:black';
e.textContent=Array.from({length:9000},()=>Math.random().toString(36)).join(' ');document.body.append(e);return true})()"""


def play(t):
    page = opened(t, TEXT)
    t.say("Without a limit")
    keeps_moving(t, page, "wide", {})
    t.say("Over 10 Mbit/s")
    keeps_moving(t, page, "narrow", {"GRAFFITTY_TEST_DATAGRAM_RATE": "1250000"})
