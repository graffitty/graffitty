from _touch import TOUCH, calm, clipboard, released, word

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    look = lambda: t.state()["panes"][str(pane)]
    t.run("i=0; while [ $i -lt 180 ]; do printf 'SCROLL_%03d 한글\\n' $i; i=$((i+1)); done", pane, "SCROLL_179")
    calm(t)
    t.say("Search for a row that has scrolled away")
    t.action("Find")
    t.type("SCROLL_015")
    t.wait(lambda: look()["scroll"] > 100, "The view jumps to the off-screen match")
    t.settle()
    t.shot("match")
    found = look()["scroll"]
    t.keys("enter")
    t.type("n")
    t.settle()
    t.check(look()["scroll"] == found, "The next match is the same one: the row is found exactly once")
    clipboard(t, "")
    t.keys("enter")
    t.wait(lambda: clipboard(t) == "SCROLL_015", "Copying the match gives exactly SCROLL_015", 3)
    t.say("Scroll to the top of the history")
    t.action("ScrollTop")
    t.wait(lambda: look()["scroll"] == look()["history"] > 100, "The view reaches the oldest row")
    t.settle()
    t.shot("top")
    row = t.text(pane, scrollback=True).split("\n").index("SCROLL_000 한글")  # A narrow phone wraps the command above it.
    t.check(word(t, pane, 3, row) == "SCROLL_000", "The top shows the first line")
    t.say("Return to the bottom")
    t.action("ScrollBottom")
    t.wait(lambda: look()["scroll"] == 0, "The view returns to the live bottom")
    t.settle()
    row = t.text(pane).split("\n").index("SCROLL_179 한글")
    t.check(word(t, pane, 3, row) == "SCROLL_179", "The bottom shows the latest line")
    released(t, pane)
