def play(t):
    t.labelled_tabs("ALPHA", "BRAVO", "CHARLIE")
    first, _, last = t.order()
    t.say("Select ALPHA and drag it along the bar, past CHARLIE")
    t.drag(t.find(f"tab-{first}").at(.3), t.find(f"tab-{last}").at(.9), 1.2)
    t.settle()
    t.check(t.titles() == ["BRAVO", "CHARLIE", "ALPHA"] and t.state()["tab"] == first,
            f"Dropped at the end: BRAVO, CHARLIE, ALPHA, with ALPHA still selected ({t.titles()})")
    t.say("Drag CHARLIE to the left of every tab")
    bravo = t.order()[0]
    t.drag(t.find(f"tab-{last}").at(.3), t.find(f"tab-{bravo}").at(.05), 1.2)
    t.settle()
    t.check(t.titles() == ["CHARLIE", "BRAVO", "ALPHA"], f"Dropped first: CHARLIE, BRAVO, ALPHA ({t.titles()})")
    t.same_shells()
    t.check(len(t.windows()) == 1, "Still one window, nothing merged or lost")
