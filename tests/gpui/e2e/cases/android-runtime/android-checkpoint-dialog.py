"""Save a named checkpoint of chosen sessions from the phone, then look at it and restore it.

Not covered: several servers, checkpoints made by itself (Auto), and how smooth the map feels to a hand."""
import time


def named(t, prefix):
    return [e for e in t.elements() if e.name.startswith(prefix) and e.name[len(prefix):].isdigit()]


def widest(t):
    return max((e.bounds[2] for e in named(t, "checkpoint-pane-")), default=0)


def opens(t):
    t.action("SaveCheckpoint")
    t.wait(lambda: t.has("checkpoint-dialog") and named(t, "checkpoint-pane-"), "The dialog draws the panes", 20)
    time.sleep(.4)


def fits(t, *names):
    """The dialog's parts are on the screen, and the map is large enough to use."""
    width, height = t.state()["size"]
    for name in names:
        x, y, w, h = t.find(name).visible
        t.check(w > 20 and h > 20 and x >= 0 and y >= 0 and x + w <= width and y + h <= height, f"{name} is on the screen")
    seen = t.find("checkpoint-preview-map").visible
    t.check(seen[2] > 200 and seen[3] > 150, f"The map can be used ({seen[2]:.0f} x {seen[3]:.0f})")


def play(t):
    t.say("Save, with a name")
    t.action("NewPaneBelow")
    t.wait(lambda: len(t.tab_panes()) == 2, "The tab has two panes", quiet=True)
    opens(t)
    fits(t, "save-checkpoint", "dismiss-checkpoints")
    t.check(len(named(t, "checkpoint-pane-")) == 2, "The map shows both panes")
    t.shot("save")
    t.fill("checkpoint-name", "From the phone")
    t.tap("save-checkpoint")
    t.wait(lambda: not t.has("checkpoint-dialog"), "The dialog closes when it is saved", 30)
    notice = lambda: next((e for e in t.elements() if e.name.startswith("dismiss-notice")), None)
    t.tap(t.wait(notice, "A notice says where it is", 20))
    t.wait(lambda: not notice(), "It closes", quiet=True)
    if t.keyboard():
        t.key("BACK")
        t.wait(lambda: not t.keyboard(), "Back closes the keyboard", quiet=True)

    t.say("Look at it with fingers")
    opens(t)
    t.tap("checkpoint-mode-restore")
    t.wait(lambda: t.has("restore-checkpoint") and named(t, "checkpoint-pane-"), "Restore shows the new checkpoint", 20)
    time.sleep(.4)
    fits(t, "restore-checkpoint", "dismiss-checkpoints")
    t.shot("restore")
    size, area = widest(t), t.find("checkpoint-preview-map")
    t.spread(area.at(), 50, 130)
    t.wait(lambda: widest(t) > 1.4 * size, "Two fingers zoom in")
    time.sleep(.6)
    t.tap("checkpoint-preview-fit")
    t.wait(lambda: abs(widest(t) - size) < 2, "Fit shows every pane again")

    t.say("Turned sideways")
    t.rotate(1)
    time.sleep(1)
    fits(t, "restore-checkpoint", "dismiss-checkpoints")
    t.shot("sideways")
    t.rotate(0)
    time.sleep(1)

    t.say("Restore it")
    before = len(t.state()["sessions"])
    t.tap("restore-checkpoint")
    t.wait(lambda: len(t.state()["sessions"]) > before, "The restored session is listed", 40)
