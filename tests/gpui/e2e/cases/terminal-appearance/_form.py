"""The settings dialogs that are long lists of rows: Appearance and Fonts."""
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _tty import Tty, copied, held  # noqa: E402,F401

APPEARANCE = ["background", "opacity", "foreground", "selection_background", "selection_foreground", "cursor_color",
              "cursor_shape", "cursor_blink", "blink_interval", "beam_width", "underline_width", "outline", "outline_width",
              "outline_color", *(f"palette_{i}" for i in range(16))]
CHOICES = {"cursor_shape": ["auto", "block", "beam", "underline", "hollow"], "cursor_blink": ["auto", "on", "off"]}


class Form:
    """`with Form(t, "Appearance…") as form:` opens it; leaving cancels what is not applied."""

    def __init__(self, t, title="Appearance…", rows=APPEARANCE, active=0):
        self.t, self.title, self.rows, self.active = t, title, rows, active

    def __enter__(self):
        self.t.menu(self.title)
        self.t.wait(lambda: self.t.state()["editor"], f"{self.title} opens", quiet=True)
        self.t.settle()
        return self

    def __exit__(self, kind, error, trace):
        if kind is None:
            self.t.click("cancel-rename")
            self.t.wait(lambda: not self.t.state()["editor"], "The dialog closes", quiet=True)
            self.t.settle()

    def show(self, name):
        """Scroll to a control, as a person would."""
        t = self.t
        area = t.find("editor-panel")
        inside = lambda: next((e for e in t.elements(name) if e.visible[3] >= e.bounds[3] - 1 and e.shown), None)
        for direction in (-1, 1):
            for _ in range(20):
                if found := inside():
                    return found
                t.move(area.at(.5, .5))
                t.scroll(direction * 160, steps=4)
                t.settle()
        found = inside()
        t.need(found, f"{name} can be reached by scrolling")
        return found

    def text(self, row):
        """Open a row's field; returns its text."""
        index = self.rows.index(row)
        if index != self.active:
            self.t.click(self.show(f"form-field-{index}"))
            self.active = index
            self.t.settle()
        return self.t.state()["editor"]["text"]

    def set(self, **values):
        for row, value in values.items():
            index = self.rows.index(row)
            if row in CHOICES:
                self.t.click(self.show(f"form-choice-{index * 16 + CHOICES[row].index(value)}"))
            elif value == "toggle":
                self.t.click(self.show(f"form-check-{index}"))
            else:
                self.text(row)
                self.t.keys("cmd+a")
                self.t.type(value)
                self.t.wait(lambda: self.t.state()["editor"]["text"] == value, f"{row} reads {value}", quiet=True)
        return self

    def apply(self):
        """Returns the dialog's message."""
        self.t.click("submit-editor")
        self.t.settle()
        return str((self.t.state()["editor"] or {}).get("message"))


def change(t, **values):
    with Form(t) as form:
        message = form.set(**values).apply()
        t.need(message == "Appearance applied to this window.", f"Appearance takes {', '.join(f'{k} {v}' for k, v in values.items())} ({message})")
    t.move(2, t.state()["size"][1] / 2)  # Off the terminal.


def mask(picture, color, low=60, high=180):
    """How many pixels are plainly `color`, a channel: 0 red, 1 green, 2 blue; and where."""
    width, found = picture.width, set()
    for i, pixel in enumerate(picture.convert("RGB").getdata()):
        if pixel[color] > high and all(v < low for c, v in enumerate(pixel) if c != color):
            found.add((i % width, i // width))
    return found
