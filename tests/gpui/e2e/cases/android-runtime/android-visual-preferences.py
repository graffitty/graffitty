"""The simulated case's steps, with real touches in the Android app.

Not covered: how each trail looks; the case checks the choice and that text still arrives."""
import runpy
from pathlib import Path

play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/visual-preferences.py"))["play"]
