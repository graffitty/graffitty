"""Typing enlarges the pane typed in and moves the camera closer; choosing
another pane ends both, and they do not come back by themselves."""
import time

from _touch import beside, released, split

SETUP = {"client": """[effects.camera]
zoom_mode = "typing"
zoom = 1.15
[effects.behavior]
enter_duration = 0.2
idle_after = 10.0
leave_duration = 0.3
[effects.terminal.typing_pane_zoom]
scale = 1.1
"""}


def play(t):
    first = t.state()["pane"]
    second = split(t, first, beside(t))
    still = t.settle(30)
    sizes = {pane: t.box(pane)[2] for pane in (first, second)}

    def bigger(pane):
        """How much larger the pane is drawn than its place, the camera aside."""
        state = t.state()
        return t.box(pane)[2] / (state["rects"][f"t{pane}"][2] * state["view"]["scale"])
    t.check(abs(bigger(second) - 1) < .01 and still["raised"] is None, "At rest the panes have their own size")
    t.say("Type a letter")
    t.type("a")
    t.wait(lambda: t.state()["raised"] == second and bigger(second) > 1.05, "The pane typed in grows")
    t.soon(lambda: t.state()["view"]["scale"] > still["view"]["scale"] * 1.08, "The camera comes closer")
    t.wait(lambda: "a" in t.text(second).replace("$", ""), "The letter reaches the server's shell")
    t.check(abs(bigger(first) - 1) < .01, "The other pane does not grow")
    t.shot("typing")
    t.say("Tap the other pane")
    began = time.monotonic()
    t.tap(f"terminal-surface-{first}")  # The closer camera leaves its title off screen.
    t.wait(lambda: t.state()["pane"] == first, "It has the keyboard", quiet=True)
    t.wait(lambda: t.state()["raised"] is None, "The enlarged pane shrinks back", 6)
    now = t.settle(30)
    t.check(time.monotonic() - began < 9, "It did not wait for the ten seconds without typing")
    t.check(abs(now["view"]["scale"] - still["view"]["scale"]) < .01 and all(abs(t.box(p)[2] - w) < 2 for p, w in sizes.items()),
            "Camera and panes are as before the letter")
    t.shot("cancelled")
    t.say("Go back to the second pane")
    t.tap(f"terminal-surface-{second}")
    t.wait(lambda: t.state()["pane"] == second, "It has the keyboard again", quiet=True)
    end, quiet = time.monotonic() + 1.5, True
    while time.monotonic() < end:
        state = t.state()
        quiet = quiet and state["raised"] is None and abs(state["view"]["scale"] - still["view"]["scale"]) < .01
    t.check(quiet, "The effects stay off until something is typed")
    t.keys("ctrl+u")
    released(t, first)
