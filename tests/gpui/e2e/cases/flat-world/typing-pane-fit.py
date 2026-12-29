"""The camera and the typing pane share a single workspace transform."""

SETUP = {"client": '''[effects.behavior]
idle_after = 8.0
enter_duration = 0.15
[effects.camera]
zoom_mode = "adaptive"
adaptive_zoom_in_seconds = 0.3
adaptive_group = { main_view = false }
[effects.terminal.typing_pane_zoom]
scale = 2.0
'''}


def play(t):
    t.set_world("flat-2d")
    t.set_physics(False)
    t.set_tiling(False)
    pane = t.state()["pane"]
    t.place(pane, 400, 180, 600, 400)
    t.settle()
    rest = t.rect(pane)
    t.type("x")
    t.wait(lambda: t.state()["raised"] == pane, "Typing raises the floating pane")
    t.wait(lambda: t.state()["view"]["scale"] > 1.1, "Adaptive zoom starts")
    view = t.settle()["view"]
    t.check(1.1 < view["scale"] <= 1.501, "The combined character scale stays within 3×")
    t.check(t.rect(pane) == rest, "The stored rectangle has not changed")
    t.shot("typing-fit")

    t.relaunch('''[effects.behavior]
idle_after = 1.5
leave_duration = 0.4
[effects.camera]
zoom_mode = "typing"
zoom = 1.0
tilt_limit_deg = 0.0
drift_px = 0.0
shake_px = 0.0
[effects.terminal.typing_pane_zoom]
scale = 1.0
''')
    t.set_world("flat-2d")
    t.settle()
    # A pane fully inside Main intentionally cancels a pan-only excursion on typing.
    t.place(pane, -20, 160, 600, 400)
    t.settle()
    t.pan(-230, 0, start=(850, 450))
    manual = t.settle()["view"]
    t.need(manual["x"] < -180, "The pane crosses the left edge")
    t.type("y" * 30)  # The cursor itself is visible, the left edge is not.
    t.wait(lambda: t.state()["view"]["x"] > manual["x"] + 80, "Typing reveals the pane at 1×")
    t.check(abs(t.state()["view"]["scale"] - 1) < .001, "The fixed camera keeps the manual scale")
    t.wait(lambda: t.state()["view"] == manual, "Idle restores the exact manual pan and scale")
