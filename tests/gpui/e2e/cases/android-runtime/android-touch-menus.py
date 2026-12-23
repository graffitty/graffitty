"""The `⋯` menus stay small, scroll by finger without running anything, and close with one Back.

A menu closes when one of its options is tapped, so the changed box is read after opening it again.
Not covered: disabled rows, 1.5x scaling, extra fingers, long translated labels, rotation and
folding phones; and how smooth it feels to a hand."""
import time

from _touch import KEYBOARD, Finger, inside, released
from phone import shell

VIEW, PANE_STATUS, WORLDS = "menu-group-3", "main-menu-5", "main-menu-23"


def rows(t, menu="main-menu-"):
    return {e.name: e for e in t.elements() if e.name.startswith(menu) and e.name[len(menu):].isdigit()}


def top(t):
    return rows(t)["main-menu-0"].bounds[1]


def rest(t):
    """Wait until the rows stand still, also after springing back from an end."""
    last, same = None, 0
    while same < 4:
        now = top(t)
        last, same = now, same + 1 if now == last else 0
        time.sleep(.08)


def open_view(t):
    if not t.has(VIEW):
        t.tap("expand-menu")
        t.wait(lambda: t.has(VIEW), "The ⋯ button opens the icon bar", quiet=True)
    t.tap(VIEW)
    t.wait(lambda: t.has("main-menu"), "The eye opens the View menu", quiet=True)
    time.sleep(.4)


def in_front(t):
    return any(w["active"] and w["desktop"] for w in t.windows())


def contents(t):
    """What a menu command could have changed."""
    s = t.state()
    return t.order(), t.tab_panes(), s["tab"], s["pane"], s["editor"], [t.has(p) is not None for p in ("agents", "sessions", "pane-status")]


def differs(a, b, by=24):
    return max(abs(p - q) for p, q in zip(a[:3], b[:3])) > by


def mark(t, row):
    """The box or circle at the start of a row: its shape, and whether it is filled."""
    x, y, _, h = t.find(row).visible
    part = t.pixels(t.capture(), (x + 3, y + h / 2 - 11, 21, 22)).convert("RGB")
    data, empty = part.load(), part.getpixel((1, 1))
    lit = [(i, j) for i in range(part.width) for j in range(part.height) if differs(data[i, j], empty)]
    if not lit:
        return None, False
    left, right = min(p[0] for p in lit), max(p[0] for p in lit)
    up, down = min(p[1] for p in lit), max(p[1] for p in lit)
    # A square's top and left edges are lit along most of their length; a circle's, or a letter's, are not.
    points, side = set(lit), max(2, (right - left) // 8)
    along = sum(any((i, up + k) in points for k in range(side)) for i in range(left, right + 1)) / (right - left + 1)
    down_side = sum(any((left + k, j) in points for k in range(side)) for j in range(up, down + 1)) / (down - up + 1)
    square = min(along, down_side) > .7 and abs((right - left) - (down - up)) <= 2
    centre = data[(left + right) // 2, (up + down) // 2]
    return "square" if square else "round", differs(centre, empty)


def lit_rows(t):
    """Rows drawn with a highlight: their edge differs from the menu beside them."""
    picture, menu = t.capture().convert("RGB"), t.find("main-menu").visible
    scale = picture.width / t.state()["size"][0]
    at = lambda x, y: picture.getpixel((int(x * scale), int(y * scale)))
    whole = [e for e in rows(t).values() if e.visible[3] >= 39]
    return [e.name for e in whole if differs(at(e.visible[0] + 3, e.visible[1] + 20), at(menu[0] + 4, e.visible[1] + 20), 5)]


def play(t):
    first = t.state()["pane"]
    screen = [0, 0, *t.state()["size"]]

    t.say("A long press on a tab: its menu shows whole")
    t.tap("tab-1", hold=.8)
    t.wait(lambda: t.has("title-context-menu"), "The tab's menu opens", quiet=True)
    time.sleep(.4)
    menu, items = t.find("title-context-menu").visible, rows(t, "title-context-menu-").values()
    t.check(items and all(inside(menu, e.bounds) for e in items) and inside(screen, menu), "Every row shows without scrolling")
    t.shot("tab-menu")
    t.tap("terminal-surface-1")
    t.wait(lambda: not t.has("title-context-menu"), "A tap outside closes it", quiet=True)

    t.say("The View menu")
    open_view(t)
    menu = t.find("main-menu").visible
    t.check(menu[2] <= 320 and inside(screen, menu), f"It is {menu[2]:.0f} points wide, and on screen")
    t.shot("view")
    t.check(mark(t, "main-menu-3") == ("square", True), "An option that is on has a filled square")
    t.check(mark(t, PANE_STATUS) == ("square", False), "One that is off has an empty square you can see")
    t.check(all(mark(t, f"main-menu-{n}")[0] != "square" for n in (0, 1)), "Plain commands have no square")
    place = t.find(PANE_STATUS).bounds
    label = lambda: t.pixels(t.capture(), (place[0] + 26, place[1] + 6, 120, 28)).convert("L").point(lambda v: 255 * (v > 128)).tobytes()
    words = label()
    t.tap(PANE_STATUS)
    t.wait(lambda: t.has("pane-status"), "Tapping an option turns it on")
    open_view(t)
    t.check(mark(t, PANE_STATUS) == ("square", True), "Its square is filled")
    t.check(t.find(PANE_STATUS).bounds == place and label() == words, "Its label did not move")
    t.tap(PANE_STATUS)
    t.wait(lambda: not t.has("pane-status"), "Tapping again turns it off", quiet=True)

    t.say("With the keyboard open there is less room")
    t.tap(KEYBOARD)
    t.wait(t.keyboard, "The keyboard opens", quiet=True)
    t.settle(30)
    open_view(t)
    menu, keys = t.find("main-menu").visible, t.find("touch-keys").visible
    t.check(menu[1] + menu[3] <= keys[1] + 1, "The menu ends above the keys")
    t.check(rows(t)["main-menu-29"].visible[3] == 0, "It does not all fit")
    before, start = contents(t), t.find("main-menu").at(.5, .8)
    was = top(t)
    finger = Finger(t, start).by(0, -150)
    time.sleep(.2)
    t.check(was - top(t) > 100, "Dragging across the rows scrolls them")
    t.check(not lit_rows(t), "No row lights up under the finger")
    t.shot("scrolling")
    finger.lift()
    time.sleep(.3)
    t.check(t.has("main-menu") and contents(t) == before, "Lifting runs nothing and leaves the menu open")
    for _ in range(5):
        t.swipe(start, (start[0], start[1] - 150), end_hold=.2)
    rest(t)
    last = rows(t)["main-menu-29"]
    t.check(inside(t.find("main-menu").visible, last.bounds) and last.visible[3] >= 39, "The last row can be reached")
    t.check(contents(t) == before and not lit_rows(t), "Scrolling again and again runs nothing, and lights nothing")
    t.shot("last-row")

    t.say("A flick glides on; a touch stops it")
    for _ in range(6):
        t.swipe((start[0], start[1] - 170), start, end_hold=.2)
    for _ in range(4):  # A busy Mac can make a flick too slow to glide.
        rest(t)
        t.swipe(start, (start[0], start[1] - 200), seconds=.1)
        time.sleep(.1)  # The last moves of the finger can arrive late.
        rows_at = [top(t) for _ in range(3)]
        if rows_at[0] - rows_at[1] > 3 and rows_at[1] - rows_at[2] > 3:
            break
    finger = Finger(t, start)
    time.sleep(.1)
    stopped = top(t)
    finger.lift()
    time.sleep(.6)
    t.check(rows_at[0] - rows_at[1] > 3 and rows_at[1] - rows_at[2] > 3, f"The rows go on after the finger lifts ({rows_at})")
    t.need(t.has("main-menu"), "The touch on the gliding menu does not close it")
    t.check(abs(top(t) - stopped) < 2, "A touch stops them")
    t.check(t.has("main-menu") and contents(t) == before, "That touch runs nothing")

    t.say("A submenu, and back")
    for _ in range(5):
        t.swipe(start, (start[0], start[1] - 150), end_hold=.2)
    rest(t)
    t.tap(WORLDS)
    t.wait(lambda: t.has("main-menu-1-0"), "Worlds opens in the same place")
    time.sleep(.4)
    t.shot("submenu")
    marks = [m for row in rows(t, "main-menu-1-") if row != "main-menu-1-0" and (m := mark(t, row))[1]]
    t.check([shape for shape, _ in marks] == ["round"], f"The world in use has a filled circle, as only one can be on ({', '.join(str(m[0]) for m in marks)})")
    t.tap("main-menu-1-0")
    t.wait(lambda: t.has("main-menu-0") and not t.has("main-menu-1-0"), "← Back returns to View")

    t.say("The same icon closes it")
    t.tap(VIEW)
    t.wait(lambda: not t.has("main-menu"), "Tapping the eye again closes the menu")
    time.sleep(.5)
    t.check(not t.has("main-menu") and t.has(VIEW), "It does not open again; the bar stays")
    t.key("BACK")
    t.wait(lambda: not t.keyboard(), "Back hides the keyboard first", quiet=True)
    t.settle(30)

    # The key comes last: before its fix it left the workspace.
    for name, back in (("A Back swipe from the edge", lambda: shell("input", "swipe", 2, 1500, 600, 1500, 250)), ("The Back key", lambda: t.key("BACK"))):
        t.say(name)
        open_view(t)
        back()
        t.wait(lambda: not t.has("main-menu"), "It closes the menu")
        time.sleep(1.5)
        t.shot("after-" + name.split()[-1])
        t.need(in_front(t), "One Back only closes the menu: the workspace stays")
        t.check(not t.has(VIEW) and t.has("expand-menu"), "The icon bar folds")
        t.check(contents(t) == before, "Nothing else changed")
    open_view(t)
    t.check(t.has("main-menu"), "The menu opens again after Back")
    t.key("BACK")
    t.wait(lambda: t.has("expand-menu"), "The menu closes", quiet=True)
    released(t, first)
