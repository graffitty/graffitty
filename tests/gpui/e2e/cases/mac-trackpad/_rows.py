"""Read a terminal's scroll position from its pixels, to a fraction of a row.

Each printed row is red or green, with its number in binary beside the label:
blue cells for ones and black cells for zeros."""
import time

from PIL import ImageChops

PIXELS_PER_ROW = 15  # Trackpad points per terminal row, whatever the font size.
BITS, START, CELLS = 8, 12, 3  # First bit's column, and columns per bit.


def paint(t, count=160):
    pane = t.state()["pane"]
    width = t.state()["panes"][str(pane)]["columns"] - 1 - START - BITS * CELLS
    script = t.home / "rows.sh"
    script.write_text(f"""clear; i=0
while [ $i -lt {count} ]; do
  if [ $((i % 2)) = 0 ]; then c='255;0;0'; else c='0;255;0'; fi
  printf '\\033[48;2;%sm%-{START}s' $c ROW_$i
  b={BITS}; while [ $b -gt 0 ]; do b=$((b-1))
    if [ $((i >> b & 1)) = 1 ]; then printf '\\033[48;2;0;0;255m{' ' * CELLS}'; else printf '\\033[48;2;0;0;0m{' ' * CELLS}'; fi
  done
  printf '\\033[48;2;%sm%-{width}s\\033[0m\\n' $c ''; i=$((i+1))
done
""")
    t.type(f". {script}", enter=True)
    t.wait(lambda: f"ROW_{count - 1}" in t.text(pane), "The numbered rows are printed")
    t.settle()


def colour(pixel):
    r, g, b = pixel[:3]
    return "red" if r > 150 > 90 > max(g, b) else "green" if g > 150 > 90 > max(r, b) else None


class Rows:
    """What the focused terminal shows now."""
    def __init__(self, t):
        state = t.state()
        pane = state["pane"]
        self.left, self.top, self.width, self.height = t.find(f"terminal-surface-{pane}").bounds
        self.picture = t.capture()
        self.scale = self.picture.width / state["size"][0]
        self.column_width = self.width / state["panes"][str(pane)]["columns"]
        # Two thirds along: clear of the labels and their binary numbers.
        self.x = self.left + self.width * .66
        column = [colour(self.at(self.x, self.top + y / self.scale)) for y in range(int(self.height * self.scale))]
        self.column = column
        self.edges = [y / self.scale for y in range(1, len(column)) if column[y] and column[y - 1] and column[y] != column[y - 1]]
        self.cell = (self.edges[-1] - self.edges[0]) / (len(self.edges) - 1) if len(self.edges) > 1 else 0

    def at(self, x, y):
        return self.picture.getpixel((min(int(x * self.scale), self.picture.width - 1), min(int(y * self.scale), self.picture.height - 1)))

    def number(self, y):
        """The row number painted at `y` points below the terminal's top."""
        value = 0
        for bit in range(BITS):
            x = self.left + self.column_width * (START + (bit + .5) * CELLS)
            value = value * 2 + (self.at(x, self.top + y)[2] > 128)
        return value

    @property
    def position(self):
        """The row at the top edge plus the part of it scrolled away; None without rows."""
        if not self.cell:
            return None
        return self.number(self.edges[0] + self.cell / 2) - self.edges[0] / self.cell


def shows(t, expected, message, tolerance=.05):
    """Wait until row `expected` is at the top edge, to about a device pixel."""
    seen = []
    def ready():
        seen.append(Rows(t).position)
        return seen[-1] is not None and abs(seen[-1] - expected) <= tolerance
    try:
        t.wait(ready, message, 3)
    except Exception:
        t.say(f"The top edge shows row {seen[-1]}, expected {expected:.2f}")
        raise
    return seen[-1]


def rest(t):
    """The position once it stops changing."""
    last, same = None, 0
    def still():
        nonlocal last, same
        now = Rows(t).position
        same = same + 1 if now == last else 0
        last = now
        return now is not None and same >= 4
    t.wait(still, "The rows come to rest", 5, quiet=True)
    return last


def scroll_to(t, row):
    """Setup: put `row` at the top edge with the trackpad."""
    t.scroll((rest(t) - row) * PIXELS_PER_ROW, steps=20)
    shows(t, row, f"Row {row} is at the top edge")


def finger(t, dy, phase="moved"):
    """One trackpad scroll event under the pointer; `scroll` sends whole gestures."""
    t.send(dict(type="scroll", x=t.at[0], y=t.at[1], dx=0, dy=dy, phase=phase))
    time.sleep(1 / 60)


def pull(t, dy, steps=10):
    """Two fingers scroll by `dy` points and stay down."""
    finger(t, dy / steps, "started")
    for _ in range(steps - 1):
        finger(t, dy / steps)


def thumb(t):
    """The top and bottom of the scrollbar's thumb, in points below its track's top."""
    x, y, width, height = t.find("terminal-scroll-bar").bounds
    picture = t.capture()
    scale = picture.width / t.state()["size"][0]
    column = [picture.getpixel((int((x + width / 2) * scale), int((y + row / scale) * scale)))[0] for row in range(int(height * scale))]
    lit = [row for row, red in enumerate(column) if red > min(column) + 40]
    return lit[0] / scale, (lit[-1] + 1) / scale


def left_edge(t, cell, rows=20):
    """Vim's line numbers: the first columns, clear of its cursor."""
    view = Rows(t)
    box = view.left, view.top, view.left + view.column_width * 3.5, view.top + rows * cell
    return view.picture.crop([int(n * view.scale) for n in box]).convert("L")


def same(a, b):
    """The same glyphs in the same places; the typing glow may still be fading."""
    return ImageChops.difference(a, b).getextrema()[1] < 60


def resting_edge(t, cell):
    """`left_edge` once its glow has faded: it outlives the layout's motion."""
    last = left_edge(t, cell)
    def faded():
        nonlocal last
        time.sleep(.3)
        before, last = last, left_edge(t, cell)
        return ImageChops.difference(before, last).getextrema()[1] <= 1
    t.wait(faded, "The text stops glowing", 10, quiet=True)
    return last
