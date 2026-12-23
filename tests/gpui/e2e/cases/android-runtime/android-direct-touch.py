"""The simulated case's steps, with real touches in the Android app.

Not covered: cursor shapes after a lost connection. Android's own keyboard is in android-gestures."""
import runpy
from pathlib import Path

TIMEOUT = 480
play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/direct-touch.py"))["play"]
