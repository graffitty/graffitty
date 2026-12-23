"""`terminal_window.blur_radius` blurs the café behind a see-through terminal, and 0 leaves it sharp.

GPUI only: it has no shared scenario."""
CLIENT = """
[terminal]
cursor_blink = "off"
[terminal.background]
alpha = 0.3
[effects]
profile = "off"
[worlds.bistro.terminal_window]
blur_radius = {}
"""
SETUP = {"client": CLIENT.format(0)}
TIMEOUT = 480


def detail(t, name):
    """How much fine detail shows through the empty part of the terminal, and beside it."""
    t.open_bistro()
    t.run("clear")
    t.settle(60)
    x, y, w, h = t.find(f"terminal-surface-{t.state()['pane']}").visible
    picture = t.capture(draw=True)
    t.shot(name)
    part = t.pixels(picture, (x + w * .1, y + h * .3, w * .8, h * .6)).convert("L")
    data = part.load()
    steps = [abs(data[i, j] - data[i + 1, j]) for j in range(0, part.height, 2) for i in range(part.width - 1)]
    return sum(steps) / len(steps)


def play(t):
    t.say("A terminal without blur")
    sharp = detail(t, "radius-0")
    t.say("With a radius of 8")
    t.relaunch(CLIENT.format(8))
    soft = detail(t, "radius-8")
    t.need(sharp > .3, f"The café shows through the terminal ({sharp:.2f})")
    t.check(soft < sharp * .6, f"It is blurred there ({soft:.2f}, {sharp:.2f} without blur)")
    t.say("Without blur again")
    t.relaunch(CLIENT.format(0))
    again = detail(t, "radius-0-again")
    t.check(again > soft * 1.5, f"It is sharp again ({again:.2f})")
