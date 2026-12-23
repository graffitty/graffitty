from _touch import TOUCH, beside, calm, command, released, split, straight

SETUP = TOUCH


def play(t):
    original = t.state()["pane"]
    other = split(t, original, beside(t))
    t.tap(t.find(f"pane-header-{original}").at(.3))
    t.wait(lambda: t.state()["pane"] == original, "Tapping a title focuses its pane")
    font = lambda pane: t.state()["metadata"][str(pane)]["font_size"]
    before, peer = font(original), font(other)
    t.say("Enlarge the focused pane's font, then restore it")
    # The touch profile uses Ctrl on every system.
    t.keys("ctrl+=")
    t.wait(lambda: font(original) > before, "Ctrl+= enlarges the focused pane's font")
    t.check(font(other) == peer, "The other pane's font stays the same")
    t.keys("ctrl+-")
    t.wait(lambda: font(original) == before, "Ctrl+- restores it")
    styles = ["Smear", "Blaze", "Lightning", "Off"]
    looks = []
    for style in styles:
        t.say(f"Cursor trail: {style}")
        command(t, f"CursorTrail{style}")
        calm(t)
        t.keys("ctrl+a")
        t.type(":cursortrail")
        rows = lambda: [row["title"] for row in t.state()["command"]["rows"]]
        t.wait(lambda: sorted(rows()) == sorted(styles), "The menu lists every trail", quiet=True)
        t.settle()
        t.shot(f"trail-{style.lower()}")
        picture = t.capture(draw=True)
        # A checked entry has a tick before its title, so more of its row is drawn.
        marks = {}
        for i, title in enumerate(rows()):
            x, y, w, h = t.find(f"candidate-{i}").bounds
            colours = t.pixels(picture, [x + 188, y + 8, w - 188, h - 16]).convert("L").histogram()
            marks[title] = sum(colours[150:])
        looks.append(marks)
        t.keys("escape")
        straight(t, f"printf 'STYLE_%s\\n' {style}")  # A busy emulator may lose keys while a trail is drawn.
        t.wait(lambda: f"STYLE_{style}" in t.text(original), f"The terminal shows 'STYLE_{style}'")
        calm(t)
    for title in styles:
        widths = {style: marks[title] for style, marks in zip(styles, looks)}
        t.check(all(widths[title] > ink + 60 for style, ink in widths.items() if style != title),
                f"{title} is ticked only while it is chosen")
        others = [ink for style, ink in widths.items() if style != title]
        t.check(max(others) - min(others) < max(others) * .05, f"{title} looks the same for every other choice")
    released(t, original)
