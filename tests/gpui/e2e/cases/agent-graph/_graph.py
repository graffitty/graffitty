"""Graph fixtures: every request goes to the real server with a pane's own token."""
import json
import socket

from harness import address


class Graph:
    def __init__(self, t):
        self.t, self.env = t, {}

    def rpc(self, pane, method, params=None):
        """The server's reply to a request made by `pane`, errors included."""
        if pane not in self.env:
            path = self.t.home / f"env-{pane}"
            if not path.is_file():
                self.t.type_into(pane, f"env > {path}.new; mv {path}.new {path}; clear")
            self.t.wait(path.is_file, "The shell lists its environment", quiet=True)
            self.env[pane] = dict(line.split("=", 1) for line in path.read_text().splitlines() if line.startswith("GRAFFITTY_"))
        env = self.env[pane]
        with socket.socket(socket.AF_UNIX) as link:
            link.settimeout(20)
            link.connect(env["GRAFFITTY_SOCKET"].removeprefix("ipc://"))
            link.sendall(json.dumps({"id": "e2e", "version": 1, "token": env["GRAFFITTY_TOKEN"], "method": method, "params": params or {}}).encode() + b"\n")
            with link.makefile("rb") as lines:
                return json.loads(lines.readline())

    def ask(self, pane, method, params=None):
        reply = self.rpc(pane, method, params)
        self.t.need("error" not in reply, f"{method} succeeds" + (f" ({reply['error']})" if "error" in reply else ""))
        return reply["result"]

    def node(self, pane, inputs=("in",), outputs=("out",), name="Node", **output):
        """Make a pane a graph node with these ports. `output` adds to every output, such as its `line_style`."""
        for method, params in (("agent.event", {"provider": "adapter", "event": "SessionStart"}),
                               ("agent.register", {"name": name, "inputs": [{"id": i} for i in inputs], "outputs": [{"id": o, **output} for o in outputs]})):
            reply = self.rpc(pane, method, params)
            if "error" in reply:
                self.t.need(False, f"{method} succeeds ({reply['error']})")

    def connect(self, source, target, output="out", port="in", asker=None, **extra):
        return self.rpc(asker or source, "graph.connect", {"from": f"t{source}", "to": f"t{target}", "from_port": output, "to_port": port, **extra})

    def edges(self, pane):
        """Every connection by its name, `from/port>to/port`."""
        edges = self.rpc(pane, "graph.list")["result"]["edges"]
        return {f"{e['from']}/{e.get('from_port', '')}>{e['to']}/{e.get('to_port', '')}": e for e in edges}

    def visual(self):
        """The reroute dots, and which wires pass through them."""
        return self.t.tab_layout()["graph_visual"]

    def socket(self, pane, port, output=False):
        return self.t.find(f"socket-t{pane}-{str(output).lower()}-{port}")

    def wire_near(self, x, top, bottom):
        """A painted point of a wire close to `x`, between two heights."""
        picture = self.t.capture().convert("RGB")
        scale = picture.width / self.t.state()["size"][0]
        pixels = picture.load()
        for column in range(int(x * scale), int((x + 40) * scale)):
            hits = [row for row in range(int(top * scale), int(bottom * scale)) if wire(pixels[column, row])]
            if hits:
                return column / scale, sum(hits) / len(hits) / scale
        self.t.need(False, "A wire is painted there")


def wire(color):
    """Whether this is the green of an output's wire."""
    r, g, b = color
    return g > 150 and g - r > 50 and g - b > 15


class Carry:
    """Hold a pane by its title bar and carry its connected group to another tab."""

    def __init__(self, t, pane, group):
        self.t, self.pane, self.group = t, pane, group
        self.before = {p: t.rect(p) for p in group}
        t.move(t.find(f"pane-header-{pane}").at(.3))
        t.press()
        t.move((t.at[0] + 30, t.at[1] + 20), seconds=.3)

    def into(self, tab, x=.55, y=.5):
        """Hold over a tab until it opens, then go into its content."""
        t = self.t
        t.move(t.find(f"tab-{tab}").at(.4), seconds=.6)
        t.wait(lambda: t.state()["tab"] == tab, "Holding over the tab opens it", 4)
        left, top, width, height = t.state()["area"]
        t.move((left + width * x, top + height * y), seconds=.6)
        t.wait(lambda: not set(t.state()["moving"]) - {"drag"}, "The preview is at rest", quiet=True)

    def check(self, label, wires=(), geometry=True):
        """The preview shows the whole group, moved together at its old size."""
        t, rects = self.t, self.t.state()["rects"]
        carried = {p: rects.get(address(p)) for p in self.group}
        t.need(all(carried.values()), f"{label}: the preview has a place for every connected pane")
        dx, dy = (carried[self.pane][i] - self.before[self.pane][i] for i in (0, 1))
        off = max(max(abs(new[0] - old[0] - dx), abs(new[1] - old[1] - dy), abs(new[2] - old[2]), abs(new[3] - old[3]))
                  for new, old in ((carried[p], self.before[p]) for p in self.group))
        if geometry:
            t.check(off < .1, f"{label}: the panes keep their sizes and move together (off by {off:.2f})")
        missing = [address(p) for p in self.group if not t.has(f"pane-{p}")]
        t.check(not missing, f"{label}: every connected pane is painted" + (f" (missing {', '.join(missing)})" if missing else ""))
        picture = t.capture()
        for source, output, muted in wires:
            x, y = Graph(t).socket(source, output, True).at()
            near = sorted(t.pixels(picture, (x + 9, y - 30, 40, 60)).get_flattened_data(), key=lambda c: c[1])
            behind = near[len(near) // 2]
            # Panes and the see-through drop preview dim a wire: compare it with what is around it.
            drawn = sum(c[1] - behind[1] > 10 and (c[1] - c[0] <= behind[1] - behind[0] + 4 if muted else c[1] - c[0] > behind[1] - behind[0] + 8) for c in near)
            t.check(drawn > 5, f"{label}: the {'paused ' if muted else ''}wire from t{source} is painted")
        self.picture, self.camera = picture.convert("RGB"), (t.on_sheet(0, 0), t.on_sheet(1000, 1000))

    def outlined(self, rect):
        """The share of a pane's edge that the last checked preview drew as a drop place."""
        (x, y), (far, _) = self.camera
        zoom, scale = (far - x) / 1000, self.picture.width / self.t.state()["size"][0]
        left, top, width, height = x + rect[0] * zoom, y + rect[1] * zoom, rect[2] * zoom, rect[3] * zoom
        points = [(left + width * i / 40, edge) for i in range(4, 37) for edge in (top, top + height)] + \
                 [(edge, top + height * i / 40) for i in range(4, 37) for edge in (left, left + width)]
        blue = lambda px, py: any(sum(abs(a - b) for a, b in zip(self.picture.getpixel((int(px * scale) + i, int(py * scale) + j)), line)) < 60
                                  for line in ((0x80, 0xbd, 0xff), (73, 108, 145))  # the second is seen through a resource label
                                  for i in range(-4, 5) for j in range(-4, 5))
        # A resource label, here over the canvas and over a drop place, hides what is under it.
        label = lambda px, py: any(sum(abs(a - b) for a, b in zip(self.picture.getpixel((int(px * scale), int(py * scale))), shade)) < 10
                                   for shade in ((20, 23, 29), (31, 41, 53)))
        open_points = [point for point in points if not label(*point)]
        return sum(blue(*point) for point in open_points) / len(open_points) if len(open_points) > len(points) / 2 else 0

