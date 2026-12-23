"""A program inside the tested terminal: it writes what a case asks for and
records every byte that the terminal sends it."""
import sys

PROGRAM = r"""import os, select, sys, termios, tty
folder = sys.argv[1]
old = termios.tcgetattr(0)
tty.setraw(0)
done = 0
try:
    os.write(1, b'\x1b[2J\x1b[H')
    with open(folder + '/received', 'wb', buffering=0) as log:
        while not os.path.exists(folder + '/finish'):
            if select.select([0], [], [], .02)[0]:
                log.write(os.read(0, 65536))
            try:
                data = open(f'{folder}/write-{done + 1}', 'rb').read()
            except FileNotFoundError:
                continue
            while data:
                data = data[os.write(1, data):]
            done += 1
            size = os.get_terminal_size(1)
            os.write(1, f'\x1b]2;write {done}, {size.columns} x {size.lines}\x1b\\'.encode())
finally:
    termios.tcsetattr(0, termios.TCSANOW, old)
"""


class Tty:
    """Runs in the focused pane, or in `pane`."""

    def __init__(self, t, pane=None, name="tty"):
        self.t, self.pane, self.writes = t, pane or t.state()["pane"], 0
        self.pid = t.pid(self.pane)
        self.folder = t.home / name
        self.folder.mkdir()
        (self.folder / "program.py").write_text(PROGRAM)
        t.type(f"'{sys.executable}' {self.folder}/program.py {self.folder}", enter=True)
        t.wait((self.folder / "received").exists, "A program reads the terminal's raw input", quiet=True)
        t.wait(lambda: not t.text(self.pane).strip(), "Its screen is empty", quiet=True)

    def title(self):
        return self.t.state()["metadata"][str(self.pane)]["title"]

    def send(self, output):
        """The program prints `output`; returns at once, to watch what happens."""
        self.writes += 1
        file = self.folder / f"write-{self.writes}"
        file.with_suffix(".new").write_bytes(output.encode() if isinstance(output, str) else output)
        file.with_suffix(".new").rename(file)

    def sync(self):
        self.t.wait(lambda: self.title().startswith(f"write {self.writes},"), "The program writes", quiet=True)

    def write(self, output, shows=None):
        """The program prints `output`; returns once the terminal has it."""
        self.send(output)
        self.sync()
        if shows:
            self.t.wait(lambda: shows in self.t.text(self.pane), f"The terminal shows {shows!r}", quiet=True)
        if output:  # The title can come just before the rest is drawn.
            self.t.settle(30)

    def size(self):
        """The program's own columns and rows."""
        self.write("")
        columns, rows = self.title().split(", ")[1].split(" x ")
        return int(columns), int(rows)

    @property
    def received(self):
        return (self.folder / "received").read_bytes().decode()

    def got(self, expected, message, since=0, seconds=3.):
        """Check the exact bytes since the first `since`, and that no more follow."""
        self.t.soon(lambda: self.received[since:] == expected, f"{message}: exactly {expected!r}", seconds)
        self.write("")  # The program read all input before it did this.
        if self.received[since:] != expected:
            self.t.check(False, f"{message} (received {self.received[since:]!r})")

    def finish(self):
        (self.folder / "finish").touch()
        self.t.check(self.t.pid(self.pane) == self.pid, "The shell is the same throughout")

    def cell(self, column, row):
        """Where a cell's position is in the window; fractions are inside it."""
        # The surface is a part of a cell larger than its grid.
        left, top, _, _ = self.t.find(f"terminal-surface-{self.pane}").bounds
        state = self.t.state()
        cell, scale = state["metadata"][str(self.pane)]["font_metrics"], state["view"]["scale"]
        return left + column * cell["width"] * scale, top + row * cell["height"] * scale

    def box(self, column, row, columns=1, rows=1):
        x, y = self.cell(column, row)
        right, bottom = self.cell(column + columns, row + rows)
        return x, y, right - x, bottom - y


def held(t, *mods):
    """Hold modifier keys during pointer input: `with held(t, "ctrl"):`."""
    from contextlib import contextmanager

    @contextmanager
    def hold():
        t.mods = list(mods)
        t.send({"type": "mods", "mods": t.mods})
        try:
            yield
        finally:
            t.mods = []
            t.send({"type": "mods", "mods": []})
    return hold()


def clipboard(t):
    return t.ask("clipboard")["text"]


def copied(t):
    """What Copy puts on the clipboard, or None when nothing is selected."""
    t.ask("clipboard", text="(nothing copied)")
    t.action("Copy")
    text = clipboard(t)
    return None if text == "(nothing copied)" else text


def field(t, index, text, name="form-field"):
    """Replace the text of a dialog's field: click it, unless it is the open one."""
    if t.has(f"{name}-{index}"):
        t.click(f"{name}-{index}")
    t.keys("cmd+a")
    t.type(text)
    t.wait(lambda: t.state()["editor"]["text"] == text, f"The field reads {text}", quiet=True)
