"""The simulated case's steps, with real touches in the Android app.

Not covered: a Windows or Linux server, clearing the font cache, menus opened by touch
(their commands are checked), zoom with the keyboard open, and the bottom row with the
keyboard open (android-main-area-keyboard covers that)."""
import runpy
from pathlib import Path

play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/client-controls.py"))["play"]
