"""The simulated case's steps, with real touches in the Android app."""
import runpy
from pathlib import Path

TIMEOUT = 600
play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/pane-resize.py"))["play"]
