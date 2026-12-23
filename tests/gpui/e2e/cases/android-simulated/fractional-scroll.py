from _touch import TOUCH, calm, grid, released, scroll_to_row, top_row

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    size = grid(t)
    t.type("i=0; while [ $i -lt 160 ]; do printf '\\033[48;2;0;255;0m%-40s\\033[0m\\n' ROW_$i; i=$((i+1)); done; printf 'FRACTIONAL_%s\\n' READY", enter=True)
    t.wait(lambda: "FRACTIONAL_READY" in t.text(pane), "The rows arrive from the server")
    calm(t)
    scroll_to_row(t, pane, 40)
    t.say("Scroll by a tenth of a row, then half of that back")
    t.scroll(1.5, steps=1)
    t.soon(lambda: abs(top_row(t, pane) - 39.9) < .001, "A tiny scroll moves between rows at once")
    t.scroll(-.75, steps=1)
    t.soon(lambda: abs(top_row(t, pane) - 39.95) < .001, "The other direction answers without a dead zone")
    t.settle()
    picture = t.shot("between-rows")
    state = t.state()
    x, y, w, h = t.find(f"terminal-surface-{pane}").bounds
    metrics = state["metadata"][str(pane)]["font_metrics"]
    scale = picture.width / state["size"][0]
    # The last row on screen, cut by the pane's edge.
    red, green, blue = picture.convert("RGB").getpixel((int((x + metrics["width"] * 20) * scale), int((y + h - 2) * scale)))
    t.check(green > 200 and red < 40, f"The partly shown bottom row is drawn ({red}, {green}, {blue})")
    t.check(grid(t) == size, "Smooth scrolling leaves the terminal's size alone")
    t.run("printf 'FRACTIONAL_%s\\n' RESET", pane, "FRACTIONAL_RESET")
    t.soon(lambda: t.state()["panes"][str(pane)]["scroll"] == 0, "Typing returns to the bottom with no fraction left")
    released(t, pane)
