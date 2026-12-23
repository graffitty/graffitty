from _touch import PER_ROW, TOUCH, calm, released, scroll_to_row, top_row

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    t.type("i=0; while [ $i -lt 120 ]; do printf '\\033[38;2;0;255;0m%03d MMMMMMMMMMMMMMMMMMMM\\033[0m\\n' $i; i=$((i+1)); done", enter=True)
    t.wait(lambda: "119 MMMM" in t.text(pane), "The green rows arrive")
    calm(t)
    scroll_to_row(t, pane, 30)
    state = t.state()
    metrics = state["metadata"][str(pane)]["font_metrics"]
    width, height = metrics["width"], metrics["height"]
    x, y, _, _ = t.find(f"terminal-surface-{pane}").bounds
    t.say("Scroll a tenth of a row at a time, forward and back")
    missing, places = [], []
    for step in range(24):
        want = top_row(t, pane) + (-.1 if step < 12 else .1)
        t.scroll(PER_ROW / 10 * (1 if step < 12 else -1), steps=1)
        t.wait(lambda: abs(top_row(t, pane) - want) < .01, "The scroll arrives", quiet=True)
        picture = t.capture(draw=True)
        fraction = top_row(t, pane) % 1
        places.append(round(fraction, 1) % 1)
        for row in range(2, state["panes"][str(pane)]["rows"] - 2):
            part = t.pixels(picture, [x + 4 * width, y + (row - fraction) * height, 18 * width, height])
            ink = sum(g > r * 1.3 and g > b * 1.3 for r, g, b in zip(*[iter(part.tobytes())] * 3))
            if ink < 50:
                missing.append(f"row {row}, step {step}, fraction {fraction:.2f}: {ink} pixels")
    t.shot("last-step")
    t.check(len(set(places)) == 10, "The steps cover ten fractions of a row and cross whole rows")
    t.check(not missing, f"Every row of glyphs stays drawn {missing[:3]}")
    released(t, pane)
