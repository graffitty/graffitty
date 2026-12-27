"""The simulated case's steps, with real touches in the Android app at phone width."""
import runpy
from pathlib import Path

play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/pane-drag-touch.py"))["play"]
