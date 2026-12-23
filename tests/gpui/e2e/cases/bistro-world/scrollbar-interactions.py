import runpy
from pathlib import Path


SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    t.open_bistro()
    runpy.run_path(str(Path(__file__).parents[1] / "flat-world/scrollbar-interactions.py"))["scrollbar"](t)
