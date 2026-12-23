"""Keys that another program sends through the server show typing effects as
local typing does, unless it asks for none.
One burst for each key is counted in effects/remote_input.rs."""
import sys
import time
from pathlib import Path

sys.path[:0] = [str(Path(__file__).parents[1] / name) for name in ("integration", "agent-graph")]
from _graph import Graph  # noqa: E402
from _tty import Tty  # noqa: E402

# Only the particles move.
SETUP = {"client": '''[effects]
disabled = ["camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof", "sheet.curvature", "sheet.ripple", "sheet.splash", "sheet.gloss", "sheet.shadow", "lighting", "pane_zoom"]
[effects.terminal.typing_particles]
preset = "sparks"
amount = 24
scale = 2.0
'''}


def play(t):
    graph, pane = Graph(t), t.state()["pane"]
    graph.ask(pane, "terminal.get_text")  # Learns the shell's access before a program takes the keyboard.
    tty = Tty(t)
    tty.write("\x1b[2J\x1b[11;31H")
    region = tty.box(0, 0, 80, 22)

    def sends(method, expected, shows, label, **params):
        """The server types into the program; the program itself draws nothing."""
        t.settle(30)
        rest, since, pictures = t.capture(), len(tty.received), []
        done = graph.ask(pane, method, {"interval_ms": 0, **params})
        until = time.monotonic() + 1
        while time.monotonic() < until:
            pictures.append(t.capture())
        share, best = max(((t.changed(rest, region, p), i) for i, p in enumerate(pictures)))
        name = label.lower().replace(" ", "-")
        pictures[best].convert("RGB").save(t.folder / f"{name}.png")
        t.shots.append(f"{name}.png")
        t.check(tty.received[since:] == expected and done["keys_sent"] >= 1, f"{label}: the program gets it once ({tty.received[since:]!r})")
        if shows:
            t.check(share > .0005, f"{label}: sparks fly ({share:.2%} of the terminal changes)")
            far = t.changed(rest, tty.box(0, 0, 8, 22), pictures[best])
            t.check(far == 0, "They fly at the cursor, not far from it")
            t.soon(lambda: t.changed(rest, region) == 0, "They leave nothing behind", 6)
        else:
            t.check(share == 0, f"{label}: nothing is drawn ({len(pictures)} pictures, {share:.2%} changes)")

    t.say("Type two characters and press a shortcut")
    sends("internal.terminal.demo_type", "한🙂", True, "Two characters", text="한🙂")
    sends("terminal.press", "\x1bb", True, "Alt b", key="Alt+b")
    t.say("Press a key quietly, then one with effects again")
    sends("terminal.press", "\x08", False, "Quiet key", key="Ctrl+h", effects=False)
    sends("terminal.press", "c", True, "Ordinary key", key="c", effects=True)
    tty.finish()
