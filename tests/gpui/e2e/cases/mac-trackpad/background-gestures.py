"""Gestures reach the window they are sent to without moving the keyboard focus.

Going to the background is simulated ("deactivate"): this does not prove how
macOS moves the focus between programs. The native pinch monitor is not covered
either (`_pinch.py`)."""
import time

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    t.say("Setup: a second window takes the keyboard")
    target = t.windows()[0]["id"]
    t.action("NewWindow")
    t.wait(lambda: len(t.windows()) == 2, "A second window opens")
    front = next(w["id"] for w in t.windows() if w["id"] != target)
    t.wait(lambda: next(w for w in t.windows() if w["id"] == front)["active"], "It has the keyboard")
    t.wait(lambda: t.link.ask("state", window=front)["ready"], "Its terminal is ready")
    look = lambda window: t.link.ask("state", window=window)
    focused = lambda: [w["id"] for w in t.windows() if w["active"]] == [front]
    t.window = target
    t.settle()
    t.move(900, 560)
    t.pinch(.8)  # Away from Main View, which holds a zoom that passes it.
    t.settle()
    before, other = look(target)["view"], look(front)["view"]

    t.say("Pinch and pan over the window behind")
    t.move(500, 380)
    anchor = [t.at[0], t.at[1]]
    content = [(anchor[0] - before["x"]) / before["scale"], (anchor[1] - 42 - before["y"]) / before["scale"]]
    scale, error = before["scale"], 0
    for step in range(8):
        x, y = anchor
        anchor = [x + 4, y + 2]
        scale *= 1.025
        t.send(dict(type="pinch", x=x, y=y, delta=0, dx=4, dy=2, ax=500, ay=380),
               dict(type="pinch", x=anchor[0], y=anchor[1], delta=.025, ax=500, ay=380))
        t.wait(lambda: abs(look(target)["view"]["scale"] - scale) < .001, f"Frame {step + 1} follows the fingers", 3, quiet=True)
        view = look(target)["view"]
        error = max(error, abs(view["x"] + content[0] * view["scale"] - anchor[0]), abs(view["y"] + content[1] * view["scale"] + 42 - anchor[1]))
    after = look(target)["view"]
    t.check(after["scale"] > before["scale"] and abs(after["x"] - before["x"]) > 1, "The pinch and pan reach the window behind")
    t.check(error < 2, f"Its moving zoom point keeps the content under it (off by {error:.2f} points at most)")
    t.check(look(front)["view"] == other, "The window in front does not move")
    t.check(focused(), "The window in front keeps the keyboard")
    t.window = None
    t.link.ask("input", window=front, events=[{"type": "key", "key": c, "char": c} for c in "echo"])
    pane = look(front)["pane"]
    t.wait(lambda: "echo" in t.link.ask("text", window=front, pane=pane)["text"], "Typing still goes to the window in front")

    t.say("Frame limits: animate both windows and count their frames")
    t.window = target
    behind = look(target)["pane"]
    busy = "while :; do printf '\\r%s' $RANDOM$RANDOM; sleep 0.004; done"

    def rate(window):
        """Frames drawn per second."""
        first, start = look(window)["frames"], time.monotonic()
        time.sleep(2)
        return (look(window)["frames"] - first) / (time.monotonic() - start)
    for window in (target, front):
        t.window = window
        t.ask("resize", width=700, height=450)  # Quick to draw, even on a busy Mac.
        t.keys("ctrl+c")
        t.type(busy, enter=True)
    t.window = None
    t.need(focused(), "The window in front still has the keyboard")
    t.check(behind == look(target)["pane"], "The window behind keeps its terminal")

    def limit(windows, low, high, what):
        seen = []
        for window in windows:
            # A busy Mac draws fewer frames than allowed, never more: look again.
            samples = [rate(window)]
            while samples[-1] < low and len(samples) < 6:
                samples.append(rate(window))
            seen.append(max(samples))
        t.check(all(low <= fps <= high * 1.1 for fps in seen), f"{what} (frames a second: {', '.join(f'{fps:.0f}' for fps in seen)})")

    def background():
        t.ask("deactivate")
        t.wait(lambda: not any(w["active"] for w in t.windows()), "No window of the app is active")
    # Every window keeps the full rate while the app has the focus (gpui's
    # `app_active`).
    limit([front, target], 33, 120, "By default both windows run faster than the inactive limit of 30, within 120")

    t.say("The app goes to the background: the inactive limit applies")
    background()
    limit([front, target], 18, 30, "In the background both windows run at the default limit of 30")

    # The settings load at launch.
    for active, inactive, slowest in ((60, 15, 15), (20, 120, 20)):
        t.relaunch(SETUP["client"] + f"[window]\nmax_fps = {active}\ninactive_max_fps = {inactive}\n")
        window = t.windows()[0]["id"]
        t.wait(lambda: t.windows()[0]["active"], "The app is back in front with new limits")
        limit([window], active * .5, active, f"A limit of {active} applies")
        background()
        limit([window], slowest * .6, slowest, f"In the background, with an inactive limit of {inactive}, {slowest} applies")
