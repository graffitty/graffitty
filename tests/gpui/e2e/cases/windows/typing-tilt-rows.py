"""Terminal rows keep their place while typing only tilts Main View on Windows."""
from pathlib import Path
import sys

sys.path.append(str(Path(__file__).parents[1] / "flat-world"))
from _rows import tilt
from _windows import server

SETUP = {"client": '''[effects.behavior]
idle_after = 0.6
[effects.camera]
zoom = 1.0
zoom_mode = "typing"
dof_blur_amount = 0.0
[effects.lighting]
strength = 0.0
[effects.terminal.typing_particles]
preset = "none"
[effects.terminal.typing_pane_zoom]
scale = 1.0
''', "server_config": server("pwsh.exe"), "shell": None}
TIMEOUT = 300


def play(t):
    tilt(t, lambda text: t.type(f"clear; 1..18 | % {{ '{text}' }}; \"$([char]27)[?25l\"", enter=True))
