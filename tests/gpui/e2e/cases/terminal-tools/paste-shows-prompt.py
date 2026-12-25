"""Pasting works like typing: the selection goes away and the prompt comes back.

GPUI only: it has no shared scenario.

Not covered: pasted files and pictures, copy mode."""

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    pane = t.state()["pane"]
    look = lambda: t.state()["panes"][str(pane)]
    t.run("seq 1 400", pane, "400")
    t.settle()

    t.say("Select a word further up, then paste")
    surface = t.find(f"terminal-surface-{pane}")
    t.move(surface.at())
    t.scroll(1200, steps=20)
    t.settle()
    t.need(look()["scroll"] > 20, "The view is up in the history")
    t.double_click(surface.at(.02, .5))
    t.ask("clipboard", text="NOTHING")
    t.action("Copy")
    t.need(t.ask("clipboard")["text"].strip().isdigit(), "A number is selected")
    t.ask("clipboard", text="echo PASTED-$((40+2))")
    t.action("Paste")
    t.wait(lambda: "echo PASTED-" in t.text(pane), "The text arrives at the prompt")
    t.check(look()["scroll"] == 0, "The prompt is in view again")
    t.ask("clipboard", text="NOTHING")
    t.action("Copy")
    t.check(t.ask("clipboard")["text"] == "NOTHING", "Nothing is selected any more")
    t.keys("enter")
    t.wait(lambda: "PASTED-42" in t.text(pane), "The command runs")
