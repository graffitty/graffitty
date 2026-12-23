"""The scroll bar of a long settings dialog runs beside its fields, not over them."""
from _form import Form

BAR = 8  # Points, at the right edge of the list.


def play(t):
    t.ask("resize", width=760, height=620)
    t.settle()
    for title, field in (("Appearance…", "form-field-1"), ("Effects…", "effect-field-1")):
        t.say(f"{title} is longer than the window")
        with Form(t, title):
            panel = t.find("editor-panel").bounds
            fields = [e.bounds for e in t.elements(field)]
            t.need(fields, "It has fields")
            free = panel[0] + panel[2] - max(x + w for x, _, w, _ in fields)
            t.check(free >= BAR, f"The bar has its own space beside the fields ({free:.1f} points)")
            t.shot(title.strip("…").lower())
            t.move(t.find("editor-panel").at(.5, .5))
            t.scroll(-200)
            t.settle()
            t.shot(title.strip("…").lower() + "-scrolled")
