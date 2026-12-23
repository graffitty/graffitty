import time

from harness import free_port
from _touch import (KEYBOARD, TOUCH, Finger, apart, bring, calm, cell, clipboard, command, double_tap, drag_a_wire, main_view,
                    grid, middle, no_physics, released, same_view, still, together, under, view_text, zoom)

SETUP = {**TOUCH, "server_config": f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'}


def play(t):
    pane = t.state()["pane"]
    no_physics(t)
    title = lambda: t.find(f"pane-header-{pane}").at(.3)
    t.check(t.state()["world"] == "flat-2d", "The world is Flat 2D")

    t.say("The title bar's buttons follow the zoom")
    main_view(t)
    fit = t.settle(30)["view"]["scale"]
    buttons = lambda: [name for name in ("split_right", "split_down", "close") if t.has(f"pane-header-{pane}-{name}")]
    t.check(len(buttons()) == 3, "A fitted pane shows them")
    size = t.find(f"pane-header-{pane}-split_right").bounds[2:]
    t.check(max(abs(n - 28 * fit) for n in size) < 1, f"Split right is a compact 28-point button ({size[0]:.0f} by {size[1]:.0f})")
    zoom(t, .45 * fit / t.state()["view"]["scale"])
    t.check(not buttons(), "They hide below half of the fitted zoom")
    zoom(t, .7 * fit / t.state()["view"]["scale"])
    t.check(len(buttons()) == 3, "They return above it")
    double_tap(t, title())
    t.check(abs(t.settle(30)["view"]["scale"] - fit) < .01, "A double tap on the title fits the pane")

    t.say("Pinch with one finger still")
    x, y = middle(t)
    points = [under(t, (x - 100, y)), under(t, (x + 100, y))]
    fingers = [Finger(t, (x - 100, y), 1), Finger(t, (x + 100, y), 2)]
    time.sleep(.15)
    fingers[1].by(100, 0)
    still(t)
    # The first 16 points only tell a pinch from a tap.
    t.check(apart(t.on_sheet(*points[0]), (x - 100, y)) < 3, "The point under the still finger stays there")
    t.check(apart(t.on_sheet(*points[1]), (x + 200, y)) < 3, "The point under the moving finger follows it")
    for finger in fingers:
        finger.lift()
    t.settle(30)

    t.say("Lift one finger of a pan, go on with the other, then add a new one")
    rects = t.state()["rects"]
    for survivor in (0, 1):
        x, y = middle(t)
        fingers = [Finger(t, (x - 80, y), 1), Finger(t, (x + 80, y), 2)]
        time.sleep(.15)
        for _ in range(4):
            together(t, *((finger, 0, 10) for finger in fingers))
            time.sleep(.03)
        still(t)  # Let the last movement be painted.
        before = t.state()
        fingers[1 - survivor].lift()
        t.check(same_view(before, t.state()), "Lifting one finger does not make the view jump")
        kept = fingers[survivor]
        anchor = under(t, kept.at)
        kept.by(24, 32)
        still(t)
        off = apart(t.on_sheet(*anchor), kept.at)
        t.check(off < 3, f"The remaining finger goes on panning (its point is {off:.1f} away)")
        t.check(abs(t.state()["view"]["scale"] - before["view"]["scale"]) < 1e-4, "One finger never zooms")
        still(t)
        time.sleep(.55)  # Longer than a long press.
        t.check(not t.has("touch-selection-copy") and "drag" not in t.state()["moving"], "Holding it still starts no selection, drag or long press")
        before = t.state()
        way = 1 if kept.at[0] + 160 < before["size"][0] else -1
        new = Finger(t, (kept.at[0] + 120 * way, kept.at[1]), 7)
        t.check(same_view(before, t.state()), "A new finger does not make the view jump")
        time.sleep(.15)
        new.by(30 * way, 0)
        t.soon(lambda: abs(t.state()["view"]["scale"] / before["view"]["scale"] - 1.25) < .02, "The pinch goes on from the new distance")
        new.lift()
        kept.lift()
        t.settle(30)
    t.check(t.state()["rects"] == rects, "No pane moved")

    t.say("Drag a pane by its title; a second finger puts it back")
    main_view(t)
    t.settle(30)
    box = t.box(pane)
    finger = Finger(t, title()).by(60, 40)
    t.soon(lambda: apart(t.box(pane)[:2], (box[0] + 60, box[1] + 40)) < 25, "The pane follows the finger")
    finger.lift()
    t.settle(30)
    rects = t.state()["rects"]
    finger = Finger(t, title()).by(45, 30)
    t.wait(lambda: "drag" in t.state()["moving"], "The title drag starts", 2)
    second = Finger(t, (finger.at[0] + 65, finger.at[1]), 2)
    t.soon(lambda: "drag" not in t.state()["moving"], "The second finger ends the drag")
    second.lift()
    finger.lift()
    t.settle(30)
    t.check(t.state()["rects"] == rects, "The pane is back where it was")

    t.type("printf '\\033[2J\\033[5;5HPINCH_GUARD_1234567890_1234567890\\033[6;5HPINCH_SECOND_%s\\n' LINE", enter=True)
    t.wait(lambda: "PINCH_SECOND_LINE" in t.text(pane), "The text to select arrives", quiet=True)
    calm(t)
    for name, count in (("OneFinger", 1), ("ThreeFingers", 3)):
        t.say(f"Terminal Touch Scrolling: {name}")
        command(t, f"TerminalTouchScrolling{name}")
        calm(t)
        for delay in (None, 0, .2):
            main_view(t)
            t.settle(30)
            time.sleep(.35)  # A person's pause: not a double tap.
            at = cell(t, pane, 4, 4)
            clipboard(t, "UNCHANGED")
            before = t.state()["view"]["scale"]
            first = Finger(t, at)
            if delay is not None:
                time.sleep(delay)
                first.by(80, 0, .1)
            if delay:
                time.sleep(delay)
                t.action("Copy")
                if count == 3:
                    t.check(clipboard(t) != "UNCHANGED", "One finger selects text when three fingers scroll")
                else:
                    t.check(clipboard(t) == "UNCHANGED", "One finger never selects when it scrolls")
                clipboard(t, "UNCHANGED")
            second = Finger(t, (at[0] + 180, at[1] + 70), 2)
            time.sleep(.15)
            second.by(70, 30)
            label = f"second finger {'at once' if delay is None else f'after {delay} s'}"
            still(t)
            now = t.state()["view"]["scale"]
            t.check(abs(now - before) > .02, f"Two fingers zoom ({label}: {before:.3f} to {now:.3f})")
            second.lift()
            first.to((at[0] + 100, at[1] + 22), .1).lift()
            t.action("Copy")
            t.check(clipboard(t) == "UNCHANGED", f"The pinch leaves no selection ({label})")
            time.sleep(.6)
            t.action("Copy")
            t.check(clipboard(t) == "UNCHANGED", f"Nor does one come back later ({label})")
    command(t, "TerminalTouchScrollingOneFinger")
    main_view(t)
    t.settle(30)

    t.say("The cursor takes the shape a program asks for")
    def cursor(shape, name):
        t.run(f"printf '\\033[{shape} q{name}_%s\\n' READY", pane, f"{name}_READY")
        calm(t)
        row = len(t.text(pane).rstrip().split("\n")) - 1
        x, y = cell(t, pane, 2, row)
        picture = t.capture(draw=True)
        lit = lambda left, width: sum(min(p) > 180 for p in t.pixels(picture, [x + left, y - 8, width, 16]).get_flattened_data())
        return lit(-7, 4), lit(-1, 6)  # The cell's left edge, and its middle.
    (edge, inside), (_, block) = cursor(6, "BAR"), cursor(2, "BLOCK")
    t.check(edge > 20 and inside == 0, f"A program's bar cursor is a thin line ({edge} pixels at the edge, {inside} inside)")
    t.check(block > 200, f"Its block cursor fills the cell ({block} pixels)")

    t.say("Typing zooms in on the caret and gives the view back")
    t.tap(KEYBOARD)
    t.wait(lambda: t.has("touch-keys"), "The key strip opens", quiet=True)
    calm(t)
    saved = t.state()
    largest = 0
    for letter in "echo typing camera":
        t.type(letter)
        time.sleep(.05)
        largest = max(largest, t.state()["view"]["scale"])
    column, row = len("$ echo typing camera"), len(t.text(pane).rstrip().split("\n")) - 1
    state = t.state()
    metrics = state["metadata"][str(pane)]["font_metrics"]
    x, y, w, _ = t.find(f"terminal-surface-{pane}").bounds
    scale = w / (grid(t)[0] * metrics["width"])
    caret = x + column * metrics["width"] * scale, y + (row + .5) * metrics["height"] * scale
    left, top, width, height = state["area"]
    t.check(left < caret[0] < left + width and top < caret[1] < t.find("touch-keys").bounds[1], "The caret stays in view, above the key strip")
    t.shot("typing")
    now = calm(t)
    t.check(same_view(saved, now), f"Afterwards the view is exactly as before ({view_text(now)}; was {view_text(saved)}, up to {largest:.2f} while typing)")
    t.keys("ctrl+c")
    t.tap(KEYBOARD)
    t.wait(lambda: not t.has("touch-keys"), "The key strip closes", quiet=True)
    t.settle(30)

    t.say("Zoom and move at once")
    for dx, dy, factor in ((0, 0, 1.2), (30, 20, 1.), (-20, 15, 1.1)):
        x, y = middle(t)
        fingers = [Finger(t, (x - 100, y), 1), Finger(t, (x + 100, y), 2)]
        time.sleep(.15)
        together(t, (fingers[0], -10, 0), (fingers[1], 10, 0))  # Past the pinch's slack.
        still(t)
        spread = 110
        anchor, before = under(t, (x, y)), t.state()["view"]["scale"]
        for _ in range(10):
            grow = spread * (factor - 1) / 10
            together(t, (fingers[0], dx / 10 - grow, dy / 10), (fingers[1], dx / 10 + grow, dy / 10))
            time.sleep(.02)
        t.wait(lambda: abs(t.state()["view"]["scale"] / before / factor - 1) < .02, f"The view zooms by {factor}", 2)
        t.soon(lambda: apart(t.on_sheet(*anchor), (x + dx, y + dy)) < 3, f"The point between the fingers moves with them ({dx}, {dy})")
        for finger in fingers:
            finger.lift()
        t.settle(30)

    t.say("Connect two panes by finger")
    main_view(t)
    t.settle(30)
    drag_a_wire(t)

    t.say("Another computer's view is its own")
    main_view(t)
    t.settle(30)
    bring(t, (400, 300), .8)
    mine = t.settle(30)
    remote = t.remote()
    with t.guest("desktop", remote["url"], remote["token"]) as other:
        other.settle(30)
        other.pan(200, 120)
        other.action("Overview")
        theirs = other.settle(30)
        t.check(not same_view(theirs, mine), "The other client has moved its view")
        t.check(same_view(t.settle(30), mine), "This one has not")
    released(t, pane)
