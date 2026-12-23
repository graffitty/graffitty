"""Pane titles for an administrator: the same checks as pane-titles, and the
localized "Administrator:" prefix never replaces the folder.
Not covered: rights gained through the Windows consent prompt."""
from _titles import play as check, setup

SETUP = setup()
TIMEOUT = 500


def play(t):
    check(t, administrator=True)
