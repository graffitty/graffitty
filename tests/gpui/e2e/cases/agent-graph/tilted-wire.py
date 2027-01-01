"""Tilting Main View keeps a native page when a wire runs to a stashed pane."""
import sys
from pathlib import Path

from _graph import Graph

sys.path.insert(0, str(Path(__file__).parents[1] / "tabs-and-panes"))
from _stash import Stash  # noqa: E402

SETUP = {"client": '''[effects.behavior]
idle_after = 8.0
[effects.camera]
zoom = 1.0
zoom_mode = "typing"
'''}


def play(t):
    t.set_world("flat-3d")
    graph, stash = Graph(t), Stash(t)
    source = t.state()["pane"]
    neighbor = t.split(source)
    target = t.split(neighbor)
    graph.node(source, color="#00ff00", line_style="solid")
    graph.node(target)
    stash.overview()
    x, y, w, h = t.state()["area"]
    stash.drop(target, x + w + 50, y + h * .1)
    t.need(stash.stashed(target), "The receiving pane is stashed to the right")
    t.action("FitToMainView")
    t.settle(60)
    t.click(t.find(f"terminal-surface-{source}").at())
    t.type("echo NATIVE_PAGE")

    def tilted():
        t.wait(lambda: .8 < t.state()["view"]["scale"] < .99, "Typing tilts Main View")
        state = t.state()
        scale = state["wall"]["capture_scale"]
        t.check(abs(scale - 1) < 1e-5, f"Capture stays native while tilted ({scale:.6f})")

    tilted()
    t.need("result" in graph.connect(source, target, send=True), "The wire crosses the right edge")
    t.wait(lambda: bool(graph.edges(source)), "The new wire is present")
    tilted()
    picture = t.shot("tilted-wire").convert("RGB")
    pixels = picture.load()
    # The wire should reach the last column, including the overscan margin.
    for column in range(picture.width - 8, picture.width):
        def green(row):
            r, g, b = pixels[column, row]
            return g > max(r, b) + 45
        t.check(any(green(row) for row in range(picture.height // 4, picture.height * 3 // 4)),
                f"The solid wire reaches column {column}")
