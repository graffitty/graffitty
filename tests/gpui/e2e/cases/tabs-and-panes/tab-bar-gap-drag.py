"""The strip between the tab bar and the panels moves the window, like the bar."""

SETUP = {"client": '[effects]\nprofile = "off"\n'}
BAR, GAP = 42, 8


def play(t):
    width = t.windows()[0]["bounds"][2]

    def moves(x, y):
        t.ask("guard")  # Forget earlier ones.
        t.move((x, y))
        t.press()
        t.release()
        return "move window" in t.ask("guard")["blocked"]

    t.say("Press each row of the strip under the tab bar")
    t.check(t.state()["framing"] == "Main", "The tab opens in Main View")
    rows = [BAR + row + .5 for row in range(GAP)]
    for part in (.1, .5, .9):
        still = [y for y in rows if not moves(width * part, y)]
        t.check(not still, f"Every row moves the window at {part:.0%} of its width ({len(rows) - len(still)} of {len(rows)})")
    t.check(not moves(width * .5, BAR + GAP + 40), "A press on the pane does not")

    t.say("Outside Main View a pane can be under the strip")
    t.keys("cmd+enter")
    t.settle()
    t.check(not moves(width * .5, BAR + GAP / 2), "The strip belongs to the workspace there")
    pane = t.state()["pane"]
    t.run("echo typed-$((40+2))", expect="typed-42")
    t.check(t.state()["pane"] == pane, "The terminal keeps the keyboard")
