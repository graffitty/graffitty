"""The Fonts dialog, by its complete JSON, and pictures of single cells."""
import json
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "terminal-appearance"))
from _form import Form  # noqa: E402

ROWS = ["advanced", "family", "size", "regular", "bold", "italic", "bold_italic", "fallbacks", "line_height",
        "column_width", "cell_width", "cell_height", "ligatures", "json"]
BUNDLED = Path(__file__).parents[5] / "fonts"
SYSTEM = Path("/System/Library/Fonts")


class Fonts(Form):
    def __init__(self, t):
        super().__init__(t, "Fonts…", ROWS, 1)

    def __exit__(self, kind, error, trace):
        if self.t.state()["editor"]:  # It closes itself once the server takes the fonts.
            super().__exit__(kind, error, trace)

    def advanced(self):
        """Switch to the complete document; returns it."""
        self.t.click(self.show("form-check-0"))
        self.t.wait(lambda: self.t.state()["editor"]["text"].startswith("{"), "The complete JSON shows", quiet=True)
        self.active = ROWS.index("json")
        self.t.settle()
        return json.loads(self.t.state()["editor"]["text"])

    def write(self, text):
        self.t.keys("cmd+a")
        self.t.type(text)
        self.t.wait(lambda: self.t.state()["editor"]["text"] == text, "The JSON is typed", quiet=True)

    def apply(self):
        """Returns None when the server took the fonts, else the dialog's message."""
        self.t.click("submit-editor")
        self.t.wait(lambda: not (editor := self.t.state()["editor"]) or editor["message"], "The dialog answers", 20, quiet=True)
        self.t.settle()
        return (self.t.state()["editor"] or {}).get("message")


def config(t):
    with Fonts(t) as form:
        return form.advanced()


def request(t, **changes):
    """Apply `changes` to the font document; returns the refusal, or None."""
    with Fonts(t) as form:
        document = form.advanced() | changes
        form.write(json.dumps(document, ensure_ascii=False))
        message = form.apply()
    t.move(2, t.state()["size"][1] / 2)
    return message


def use(t, **changes):
    message = request(t, **changes)
    t.need(message is None, f"The server takes {', '.join(changes)} ({message})")
    t.settle(30)


def metrics(t, pane):
    cell = t.state()["metadata"][str(pane)]["font_metrics"]
    return cell["width"], cell["height"]


def grid(t, pane):
    size = t.state()["panes"][str(pane)]
    return size["columns"], size["rows"]


def cells(t, tty, picture, column, row, columns=1):
    return t.pixels(picture, tty.box(column, row, columns))


def ink(picture):
    """The share of pixels that are plainly not background."""
    data = list(picture.getdata())
    back = data[0]
    return sum(max(abs(a - b) for a, b in zip(p, back)) > 60 for p in data) / len(data)
