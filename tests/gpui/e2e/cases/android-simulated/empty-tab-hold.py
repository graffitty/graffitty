"""A real touch contact on an empty slot in the desktop simulator."""
from _touch import TOUCH, Finger

SETUP = TOUCH


def play(t):
    main = t.windows()[0]["id"]
    t.action("MultiMonitor")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if w["id"] != main), None), "The form opens")
    t.wait(lambda: t.has("monitor-enabled"), "The controls appear")
    t.click("monitor-enabled")
    t.click("monitor-apply")
    t.wait(lambda: len(t.windows()) >= 2 and all(w["desktop"] for w in t.windows()), "A peer opens")
    t.window = next(w["id"] for w in t.windows() if w["id"] != main)
    t.ask("activate")
    t.wait(lambda: t.state()["empty_slot"], "The second view starts empty")
    t.settle()
    def label():
        return next(e for e in t.elements() if e.shown and e.path[-1].startswith("empty-slot-"))
    t.tap(label().at())
    t.check(t.state()["prefix"], "Tap arms the prefix")
    t.tap(label().at())
    t.check(not t.state()["prefix"], "Tap again cancels the prefix")
    contact = Finger(t, label().at())
    t.wait(lambda: t.has("empty-slot-menu-0"), "Holding opens the subtab choices")
    contact.lift()
    t.settle()
    t.capture().save(t.folder / "empty-slot-menu.png")
    t.shots.append("empty-slot-menu.png")
    t.check(t.has("empty-slot-menu-0") and not t.state()["prefix"], "Release keeps the menu open without retapping")
