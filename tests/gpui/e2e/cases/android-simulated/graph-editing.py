from _touch import TOUCH, drag_a_wire, released

SETUP = TOUCH


def play(t):
    first = t.state()["pane"]
    drag_a_wire(t)
    released(t, first)
