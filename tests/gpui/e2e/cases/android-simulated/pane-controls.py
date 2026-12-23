import time

from _touch import TOUCH, Finger, calm, close, double_tap, no_physics, released, split, tiling

SETUP = TOUCH


def play(t):
    a = t.state()["pane"]
    no_physics(t)
    tiling(t, False)
    t.say("Tap Split right")
    b = split(t, a)
    t.say("Tap Split down on the unfocused pane, beside the new pane's edge")
    button = t.find(f"pane-header-{a}-split_down")
    edge = t.find(f"pane-{b}").bounds[0]
    t.check(0 < edge - button.at()[0] < 36, "The button is visible, within a finger's reach of the new pane's edge")
    t.tap(button)
    deadline = time.monotonic() + 3
    while len(t.tab_panes()) == 2 and time.monotonic() < deadline:
        time.sleep(.03)
    if t.check(len(t.tab_panes()) == 3, "The title button wins over the new pane's invisible resize zone"):
        t.settle()
        c = next(p for p in t.tab_panes() if p not in (a, b))
    else:
        Finger(t, t.find(f"pane-header-{b}").at(.3)).by(100, 100).lift()
        t.settle()
        c = split(t, a, "split_down")
    t.check(sorted(t.tab_panes()) == sorted([a, b, c]) and len(t.order()) == 1, "Right and below splits stay in one tab")
    t.check(not any(int(p) >= 2**52 for p in t.state()["panes"]), "Terminal splits never open a chromium")
    t.check(t.state()["pane"] == c, "Splitting an unfocused pane focuses the new pane")
    t.run("printf 'PANE_%s\\n' INPUT_ONLY", c, "PANE_INPUT_ONLY")
    t.check("PANE_INPUT_ONLY" not in t.text(a) + t.text(b), "Input does not leak into other panes")
    pids = {p: t.pid(p) for p in (a, b, c)}
    t.check(all(pids.values()) and len(set(pids.values())) == 3, "Every pane has a shell of its own")
    calm(t)
    # New floating panes overlap on a phone, and the front one hides the others' titles.
    x, y, w, h = t.rect(a)
    t.place(b, x + w + 60, y, w, h)
    t.place(c, x, y + h + 60, w, h)
    t.say("Fit each pane by double-tapping its title")
    for pane in (a, b, c):
        t.action("FitToAllPanes")
        t.settle()
        double_tap(t, t.find(f"pane-header-{pane}").at(.2))
        t.soon(lambda: all(t.has(f"pane-header-{pane}-{name}") for name in ("split_right", "split_down")),
               f"The title bar of t{pane} shows both split buttons")
        t.settle()
    t.say("Tap Close on the new pane")
    close(t, c)
    t.check(sorted(t.tab_panes()) == sorted([a, b]), "The other two panes remain")
    t.settle()
    t.check(all(t.pid(p) == pids[p] for p in (a, b)), "The other two panes keep their shells")
    released(t, a)
