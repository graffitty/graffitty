"""Check every byte received by a program that requests keyboard events."""
from _tty import Tty


def play(t):
    tty = Tty(t)
    tty.write("\x1b[>11uKeyboard event reporting", "Keyboard event reporting")
    t.keys("ctrl+a")
    t.need(t.state()["prefix"], "The configured prefix arms")
    t.shot("armed")
    t.keys("a")
    pair = "\x1b[97;5u\x1b[97;5:3u"
    tty.got(pair, "Bare A replays one Ctrl+A press and release")
    t.keys("ctrl+a")
    t.keys("ctrl+a")
    tty.got(pair * 2, "The repeated trigger sends one more pair")
    tty.write("\x1b[<u")
    t.keys("ctrl+a")
    t.keys("a")
    tty.got(pair * 2 + "\x01", "Ordinary terminals receive one control byte")
    tty.finish()
