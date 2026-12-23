"""Pane titles for a normal user: folder, console title, OSC 2, pins and clearing.
The case drops the administrator rights that an SSH login has.
Not covered: a token from a real desktop login."""
from _titles import play as check, setup

SETUP = setup()
NORMAL_USER = True
TIMEOUT = 500


def play(t):
    check(t, administrator=False)
