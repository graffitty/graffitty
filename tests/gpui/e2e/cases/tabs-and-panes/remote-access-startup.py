import runpy
from pathlib import Path

shared = runpy.run_path(str(Path(__file__).with_name("remote-access.py")))
SETUP = {"server_config": shared["CONFIG"].format("true", shared["PORT"])}


def play(t):
    shared["sharing"](t, True)
