"""The simulated case's steps, with real touches in the Android app.

Not covered: the same cells during a pinch; only a pan is sampled."""
import runpy
from pathlib import Path

play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/pan-clipping.py"))["play"]
