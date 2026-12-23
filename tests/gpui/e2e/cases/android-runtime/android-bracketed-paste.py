"""The simulated case's steps, with real touches in the Android app.

Not covered: pasting an image or dropped files, with their checksums. The test connection's
clipboard holds text only."""
import runpy
from pathlib import Path

play = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/bracketed-paste.py"))["play"]
