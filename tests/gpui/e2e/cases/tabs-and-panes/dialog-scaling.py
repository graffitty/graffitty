# GPUI draws its dialogs inside the window, so there is no native dialog with
# a display scale of its own.
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    pane = t.state()["pane"]
    t.type('"$GRAFFITTY_BIN" pane rename HHHH; clear', enter=True)
    t.wait(lambda: t.titles() == ["HHHH"], "Setup: the pane is named HHHH", quiet=True)
    t.settle()
    x, y, w, h = t.find(f"pane-header-{pane}").bounds
    title = ink(t, [x + 4, y + 2, 100, h - 4])

    t.say("Open Rename Pane")
    t.action("RenamePane")
    t.wait(lambda: t.state()["editor"], "The dialog opens")
    t.type("HHHH")
    t.wait(lambda: t.state()["editor"]["text"] == "HHHH", "Typing replaces the selected title")
    t.shot("dialog")
    sizes = measure(t)
    t.check(abs(sizes["title"] - title) <= .5, f"The dialog's title is as large as the pane's title ({sizes['title']:g} and {title:g} pt capitals)")
    for part in ("field", "hint", "button"):
        t.check(abs(sizes[part] - title) <= .5, f"The {part} uses the same text size ({sizes[part]:g} and {title:g} pt capitals)")
    arranged(t)

    before = t.state()["size"]
    for width, height in ((700, 600), (500, 700), (330, 700)):
        t.say(f"Make the window {width} by {height}")
        t.ask("resize", width=width, height=height)
        t.wait(lambda: t.state()["size"] == [width, height], "The window has the new size", quiet=True)
        t.settle()
        now = measure(t)
        t.check(now == sizes, f"The text keeps its size ({now})")
        arranged(t)
        t.shot(f"width-{width}")
    t.ask("resize", width=before[0], height=before[1])
    t.wait(lambda: t.state()["size"] == before, "The window is wide again", quiet=True)
    t.settle()
    t.say("Cancel")
    t.click("cancel-rename")
    t.wait(lambda: not t.state()["editor"], "Cancel closes the dialog")
    t.check(t.titles() == ["HHHH"], "The title is unchanged")


def measure(t):
    """The height of the capitals in each part of the dialog, in points."""
    x, y, w, h = t.find("editor-panel").bounds
    bx, by, bw, bh = t.find("submit-editor").bounds
    field = 42  # The field with its focus ring; the hint is below it.
    return {"title": ink(t, [x + w * .3, y - 36, w * .4, 32]),
            "field": ink(t, [x + 5, y + 5, 30, field - 10]),  # Its first letters, not the caret.
            "hint": ink(t, [x, y + field + 6, 12, 32]),  # Its first letter, L.
            "button": ink(t, [bx + 14, by + 5, 16, bh - 10])}  # Its first letter, R.


def ink(t, box):
    """The height of the bright text in a box, in points."""
    picture = t.pixels(t.capture(), box).convert("L").point(lambda v: 255 if v > 130 else 0)
    bounds = picture.getbbox()
    return (bounds[3] - bounds[1]) * box[3] / picture.height if bounds else 0


def arranged(t):
    width, height = t.state()["size"]
    cancel, submit, panel = (t.find(n).bounds for n in ("cancel-rename", "submit-editor", "editor-panel"))
    inside = all(0 <= b[0] and b[0] + b[2] <= width and 0 <= b[1] and b[1] + b[3] <= height for b in (cancel, submit, panel))
    t.check(inside and cancel[3] >= 42 and submit[3] >= 42, "The whole dialog and its full-size buttons are in the window")
    row = cancel[1] == submit[1]
    # The list reaches the frame, for its scroll bar; rows and buttons keep the
    # frame's 12 pt padding, less in a small window.
    edge = panel[0] + panel[2] - submit[0] - submit[2]
    t.check((cancel[0] + cancel[2] < submit[0] if row else cancel[1] + cancel[3] < submit[1])
            and 3 < edge < 12.5, f"Cancel comes before Rename, at the right ({edge:.1f} pt from the frame)")
