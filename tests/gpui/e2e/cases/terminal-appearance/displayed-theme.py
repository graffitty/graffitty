"""Applications see the displayed background's perceptual scheme."""
from _form import Tty, change

SETUP = {"client": """[effects]
profile = "off"
[terminal]
palette_overrides = { "200" = "#010203", "240" = "#112233" }
"""}


def play(t):
    tty = Tty(t)
    change(t, background="#636363")
    tty.write("\x1b[?996n\x1b[?2031h")
    tty.got("\x1b[?997;1n", "Gray 99 is dark")
    since = len(tty.received)
    change(t, background="#686868")
    tty.write("\x1b[?996n\x1b]4;200;?;240;?\x07")
    tty.got("\x1b[?997;2n" * 2 + "\x1b]4;200;rgb:0101/0202/0303\x07\x1b]4;240;rgb:1111/2222/3333\x07",
            "Gray 104 announces light, answers light and reports the displayed palette", since)
    tty.finish()
