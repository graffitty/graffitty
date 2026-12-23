"""The simulated case's steps, with real touches in the Android app.

Not covered: a program that reads the wheel itself, which scrolls in whole steps."""
import runpy
from pathlib import Path

play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/fractional-scroll.py"))["play"]
