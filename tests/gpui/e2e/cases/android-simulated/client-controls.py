from _touch import KEYBOARD, KEYS, TOUCH, calm, cell, clipboard, close, double_tap, grid, main_view, released, split, zoom

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    t.say("The command line lists the shared commands")
    for name, title in (("NewTab", "New Tab"), ("NewChromium", "New Chromium"), ("NewPaneRight", "New Pane Right"), ("NewPaneBelow", "New Pane Below"),
                        ("ClosePane", "Close Pane"), ("Copy", "Copy"), ("Paste", "Paste"), ("Find", "Find…"), ("Overview", "Overview"),
                        ("Messages", "Messages Panel"), ("FitToPane", "Fit to Pane")):
        t.keys("ctrl+a")
        t.type(":" + name)
        t.soon(lambda: title in [row["title"] for row in t.state()["command"]["rows"]], f"{title} is listed")
        t.keys("escape")
        t.wait(lambda: not t.state()["command"]["open"], "Escape closes the line", quiet=True)
    t.say("The key strip has Ctrl, Alt and Escape, and no Cmd")
    t.tap(KEYBOARD)
    t.wait(lambda: t.has("touch-keys"), "The key strip opens")
    t.settle()
    keys = [e for e in t.elements() if e.name.startswith("touch-key-")]  # A phone scrolls to the last ones.
    t.check(len(keys) == len(KEYS), f"The strip has its {len(KEYS)} keys ({len(keys)})")
    t.shot("strip")
    first, last = t.find("touch-keys"), f"touch-key-{len(KEYS) - 1}"
    if not t.has(last):
        t.swipe(first.at(.9), first.at(.1))
        t.wait(lambda: t.has(last), "Swiping the strip shows its last key")
    t.tap(KEYBOARD)
    t.wait(lambda: not t.has("touch-keys"), "The key strip closes", quiet=True)
    t.settle()

    t.say("Ctrl+Shift+C copies; Ctrl+C still interrupts")
    t.run("printf 'COPY%s\\n' ME", pane, "COPYME")
    calm(t)
    clipboard(t, "")
    double_tap(t, cell(t, pane, 2, t.text(pane).split("\n").index("COPYME")))
    t.wait(lambda: t.has("touch-selection-copy"), "A double tap selects the word")
    t.keys("ctrl+shift+c")
    t.soon(lambda: clipboard(t) == "COPYME", "Ctrl+Shift+C copies it")
    clipboard(t, "KEPT")
    t.type("cat", enter=True)
    t.wait(lambda: t.text(pane).rstrip().endswith("cat"), "A program runs", quiet=True)
    t.keys("ctrl+c")
    t.run("printf 'BACK_%s\\n' AGAIN", pane, "BACK_AGAIN")
    t.check(clipboard(t) == "KEPT", "Ctrl+C interrupts it and copies nothing")

    t.say("The bottom row stays drawn at every zoom")
    columns, rows = size = grid(t)
    t.type(f"printf '\\033[2J\\033[{rows};1H\\033[38;2;0;255;0mBOTTOM_%s\\033[0m\\033[1;1H' STATUS_VISIBLE", enter=True)
    t.wait(lambda: "BOTTOM_STATUS_VISIBLE" in t.text(pane), "The status row arrives")
    calm(t)
    t.action("FitToPane")
    fit = t.settle(30)["view"]["scale"]
    for part in (1, .7, .4, .7, 1):
        zoom(t, fit * part / t.state()["view"]["scale"])
        state = t.settle(30)
        scale, box = state["view"]["scale"], t.find(f"terminal-surface-{pane}").bounds
        metrics, insets = (state["metadata"][str(pane)][key] for key in ("font_metrics", "content_insets"))
        body = t.box(pane)
        t.check(abs(box[1] - body[1] - insets[1] * scale) < 1.5 and abs(box[0] - body[0] - insets[0] * scale) < 1.5,
                f"At {part:.0%} the terminal keeps its place in the pane")
        t.check(grid(t) == size, "Zooming keeps the terminal's size")
        row = [box[0], box[1] + (rows - 1) * metrics["height"] * scale, 22 * metrics["width"] * scale, metrics["height"] * scale]
        ink = sum(g > 80 and g > r * 2 and g > b * 2 for r, g, b in t.pixels(t.capture(draw=True), row).get_flattened_data())
        t.check(ink > 20, f"The bottom row is drawn ({ink} green pixels)")
    main_view(t)
    t.settle(30)
    # Not checked: clearing the font cache. Only phone builds have that page
    # (`home-font-cache` in frontends/gpui/src/servers/home.rs).
    extra = split(t, pane)
    t.type("printf 'FONT_%s_%s\\n' STILL DRAWN", enter=True)
    t.wait(lambda: "FONT_STILL_DRAWN" in t.text(extra).replace("\n", ""), "A new pane draws text")
    calm(t)
    close(t, extra)
    released(t, pane)
