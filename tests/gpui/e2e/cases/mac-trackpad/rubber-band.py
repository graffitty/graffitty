from _rows import PIXELS_PER_ROW, Rows, colour, finger, left_edge, paint, pull, rest, resting_edge, same, scroll_to, shows

PULL = 200 / 20 / PIXELS_PER_ROW  # 200 points of finger travel, in rows.


def play(t):
    t.move("terminal-surface-1")

    def lift(home, label):
        """Rest so the lift has no speed, lift, and follow the spring back."""
        rest(t)
        finger(t, 1 if home == 0 else -1)
        finger(t, 0, "ended")
        away, seen = [], None
        def settled():
            nonlocal seen
            seen = Rows(t).position
            away.append(abs(seen - home))
            return away[-1] < .001 and len(away) > 1
        t.wait(settled, f"{label}: the release settles exactly where it was", 3)
        t.check(all(b <= a + .05 for a, b in zip(away, away[1:])), f"{label}: a rested release only returns")
        t.check(rest(t) == home, f"{label}: no pull is left")

    t.say("Pull a screen with nothing to scroll, both ways")
    paint(t, 10)
    t.check(not t.has("terminal-scroll-bar"), "The short screen has no scrollback")
    pull(t, 200)
    shows(t, -PULL, "An unscrollable screen pulls down by a twentieth of the travel")
    lift(0, "Unscrollable, down")
    pull(t, -200)
    shows(t, PULL, "An unscrollable screen pulls up")
    rest(t)
    finger(t, -1)
    finger(t, 0, "ended")
    shows(t, 0, "Unscrollable, up: the release settles exactly where it was", .001)

    t.say("A wheel, or a device without phases, stops at the top")
    paint(t)
    bottom = rest(t)
    finger(t, 5000, "wheel")
    shows(t, 0, "An unphased scroll stops at the first row", .001)
    for _ in range(6):
        t.scroll(3, lines=True)
        t.check(Rows(t).position == 0, "A wheel turn never stretches the rows")

    t.say("Pull past the top")
    before = Rows(t)
    pull(t, 200)
    shows(t, -PULL, "The pull follows the fingers at a twentieth")
    now, offset = Rows(t), PULL * before.cell
    t.shot("pulled")
    band = now.at(now.x, now.top + offset / 2)
    t.check(max(band[:2]) < 200 and colour(band) is None, f"The band above the first row shows the terminal background ({band[:3]})")
    t.check(colour(now.at(now.x, now.top + 2)) != "red", "The red first row has left its resting place")
    t.check(colour(now.at(now.x, now.top + offset + 2)) == "red", "It is drawn one pull lower")
    # The shared core unwinds the fingers' own travel first (`ElasticGesture::scroll`).
    finger(t, -100)
    shows(t, -PULL / 2, "Scrolling back halfway gives up half the pull")
    lift(0, "Top")
    pull(t, 200)
    shows(t, -PULL, "Pulled again")
    for _ in range(10):
        finger(t, -20)
    shows(t, 0, "Scrolling back all the way gives up the pull before the content moves")
    finger(t, -PIXELS_PER_ROW)
    shows(t, 1, "Only then does the content scroll")
    finger(t, 0, "ended")

    t.say("Flick into the top: momentum overshoots and returns")
    scroll_to(t, 2)
    finger(t, 20, "started")
    finger(t, 20)
    finger(t, 0, "ended")
    finger(t, 0, "momentum-started")
    peak = 0
    for _ in range(6):
        finger(t, 40, "momentum")
        peak = min(peak, Rows(t).position)
    for _ in range(10):
        peak = min(peak, Rows(t).position)
    finger(t, 0, "momentum-ended")
    t.check(peak * PIXELS_PER_ROW < -.5, f"Momentum overshoots the first row (by {-peak:.2f} rows)")
    shows(t, 0, "The bounce ends on the first row", .001)
    t.check(rest(t) == 0, "It stays there")

    t.say("Pull past the live bottom")
    t.action("ScrollBottom")
    shows(t, bottom, "The live bottom is shown", .001)
    pull(t, -200)
    shows(t, bottom + PULL, "The bottom pulls up by the same amount")
    lift(bottom, "Bottom")

    t.say("Vim is left alone")
    lines = t.home / "lines.txt"
    lines.write_text("".join(f"line {n}\n" for n in range(1, 201)))
    pane = t.state()["pane"]
    t.type(f"vim -Nu NONE -n -i NONE '+set number belloff=all' {lines}", enter=True)
    t.wait(lambda: "line 20" in t.text(pane) and "ROW_" not in t.text(pane), "Vim opens its own screen")
    t.settle()
    still = resting_edge(t, before.cell)
    pull(t, 200)
    t.settle()
    t.check(same(left_edge(t, before.cell), still), "A full-screen program does not stretch")
    finger(t, 0, "ended")
    t.keys("escape")
    t.type(":q!", enter=True)
    t.wait(lambda: "ROW_159" in t.text(pane), "Leaving Vim returns to the shell's screen")
