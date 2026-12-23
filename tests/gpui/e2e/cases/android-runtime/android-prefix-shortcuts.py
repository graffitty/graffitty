"""The simulated case's steps, with real touches in the Android app. The letters after
the key strip's Ctrl are tapped on Android's own keyboard."""
import runpy
from pathlib import Path

from _phone import Gboard

shared = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/prefix-shortcuts.py"))["play"]


def play(t):
    t.keyboard_letters = lambda: Gboard(t).open().tap
    shared(t)
