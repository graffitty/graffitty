"""Terminal rows keep their place while typing only tilts Main View: the page
stays at its own pixel size, so no row wriggles or pulses by itself."""
from _rows import tilt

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
'''}


def play(t):
    tilt(t, lambda text: t.run(f"clear; for i in $(seq 1 18); do echo '{text}'; done; printf '\\033[?25l'"))
