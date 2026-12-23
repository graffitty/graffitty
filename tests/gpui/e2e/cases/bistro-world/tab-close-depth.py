"""The Bistro part of flat-world/tab-close-depth.md."""
import runpy
import sys
from pathlib import Path

FLAT = Path(__file__).parents[1] / "flat-world"
sys.path.insert(0, str(FLAT))


def play(t):
    runpy.run_path(str(FLAT / "tab-close-depth.py"))["play"](t, bistro=True)
