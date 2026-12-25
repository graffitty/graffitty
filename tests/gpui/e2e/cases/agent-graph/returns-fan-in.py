"""Wires that come back to one input arrive level, each at its own height, and lean
in only at the end: one level with the port, the others half above and half below."""
from _graph import Graph, wire

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}


def play(t):
    t.say("Five panes on the right send back to one on the left")
    target = t.state()["pane"]
    sources = [t.split(target, "split_down")]
    while len(sources) < 5:
        sources.append(t.split(sources[-1]))
    graph = Graph(t)
    for pane, name in ((target, "Review"), *((pane, f"Source {i + 1}") for i, pane in enumerate(sources))):
        graph.node(pane, ("receive",), ("send",), name, line_style="solid")
    t.set_physics(False)
    t.set_tiling(False)
    t.place(target, 0, 0, 480, 320)
    for i, pane in enumerate(sources):
        t.place(pane, 700 + (i % 3) * 560, (i // 3) * 460, 480, 320)
    t.action("FitToAllPanes")
    left, top, width, height = t.state()["area"]
    t.move((left + width / 2, top + 4))
    scale = t.settle()["view"]["scale"]
    x, y = graph.socket(target, "receive").at()
    for count, pane in enumerate(sources, 1):
        t.need("result" in graph.connect(pane, target, "send", "receive", send=True), "The wire connects")
        t.wait(lambda: f"t{pane}/send>t{target}/receive" in graph.edges(target), "It is listed", quiet=True)

        def heights():
            """Where wires run level just before they lean in, relative to the port."""
            picture = t.capture().convert("RGB")
            dense = picture.width / t.state()["size"][0]
            column = int((x - 27 * scale) * dense)
            found, last = [], None
            for row in range(int((y - 60 * scale) * dense), int((y + 60 * scale) * dense)):
                if wire(picture.getpixel((column, row))):
                    if last is None or row - last > 1:
                        found.append(row)
                    last = row
            return [round((row / dense - y) / scale) for row in found]

        t.soon(lambda: len(heights()) == count, f"{count} wires arrive apart")
        got = heights()
        t.check(any(abs(h) <= 3 for h in got), "One is level with the port")
        t.check(abs(sum(h < -3 for h in got) - sum(h > 3 for h in got)) <= 1, f"Half arrive above and half below ({got})")
        t.shot(f"returns-{count}")
