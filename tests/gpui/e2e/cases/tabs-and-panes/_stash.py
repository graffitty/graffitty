"""Shared steps of the stash cases."""


class Stash:
    def __init__(self, t):
        self.t = t

    def settle(self):
        return self.t.settle(60)

    def info(self, pane):
        return next(w for w in self.t.tab_layout()["windows"] if w["key"] == f"t{pane}")

    def stashed(self, pane):
        return self.info(pane)["stashed"]

    def overview(self):
        """Pinch out over the main area until the space around it shows."""
        t = self.t
        x, y, w, h = t.state()["area"]
        t.move((x + w / 2, y + h / 2))
        t.pinch(.25 / t.state()["zoom"])
        self.settle()

    def drop(self, pane, x, y):
        """Drag a pane by its title until its corner is at a layout point."""
        t = self.t
        grab = t.find(f"pane-header-{pane}").at(.2)
        corner = t.find(f"pane-{pane}").bounds
        there = t.on_sheet(x, y)
        t.drag(grab, (there[0] + grab[0] - corner[0], there[1] + grab[1] - corner[1]), seconds=1.2)
        self.settle()

    def nothing_selected(self, pane):
        """Dragging a title must not select the pane's text."""
        t = self.t
        t.ask("clipboard", text="NOTHING COPIED")
        t.keys("cmd+c")
        copied = t.ask("clipboard")["text"]
        if not t.check(copied == "NOTHING COPIED", f"Dragging the title selects no text ({copied.strip()[:20]!r})"):
            t.click(t.find(f"terminal-surface-{pane}").at(.5, .8))  # A click clears it.

    def paint(self, pane):
        """Setup: the pane's shell shows a magenta block."""
        t = self.t
        t.type_into(pane, "clear; for i in 1 2 3 4 5 6; do printf '\\033[48;2;255;0;204m%40s\\033[0m\\n' ''; done; echo MARKER-$((40+2))")
        t.wait(lambda: "MARKER-42" in t.text(pane), "The pane shows its marker", quiet=True)

    def rendered(self, pane):
        """The magenta block is in the picture, where the pane should be."""
        t = self.t
        box = t.find(f"terminal-surface-{pane}").bounds
        grid = t.state()["panes"][str(pane)]
        block = (box[0] + 2, box[1] + 2, min(40, grid["columns"]) * box[2] / grid["columns"] - 4, 5 * box[3] / grid["rows"] - 4)
        width, height = t.state()["size"]
        inside = block[0] >= 0 and block[1] >= 0 and block[0] + block[2] <= width and block[1] + block[3] <= height
        share = 0
        if inside:
            colors = list(t.pixels(t.capture(), block).convert("RGB").getdata())
            share = sum(r > 120 and b > 75 and g < 80 for r, g, b in colors) / len(colors)
        t.check(inside and share > .9, f"Its picture is where the pane is ({share:.0%} of the block)")

    def same_place(self, pane, rect, message):
        now = self.t.rect(pane)
        self.t.check(self.stashed(pane) and all(abs(a - b) < .6 for a, b in zip(now, rect)), message)
