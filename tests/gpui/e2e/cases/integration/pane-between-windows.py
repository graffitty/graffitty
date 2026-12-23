"""Carry a pane from a window to another that shows a different session, and
back. Its text stays drawn while it is carried, after the drop, and after that
window leaves the session and returns.

GPUI only: it has no shared scenario."""
from _windows import Desk
from _apps import new_session

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}
INK = 240, 32, 192


def ink(t, window):
    """How much of the carried pane's colour a window draws, in square points."""
    t.window = window
    picture = t.capture(draw=True).convert("RGB")
    scale = picture.width / t.state()["size"][0]
    small = picture.resize((picture.width // 3, picture.height // 3), 0)
    return sum(all(abs(a - b) < 40 for a, b in zip(p, INK)) for p in small.getdata()) * 9 / scale ** 2


def play(t):
    desk = Desk(t)
    first, kept = t.windows()[0]["id"], t.state()["pane"]
    new_session(t, "away")
    pane = t.split(kept)
    pid = t.pid(pane)
    t.run(r"printf '\033[2J\033[H\033[38;2;240;32;192m'; for i in 1 2 3 4 5 6 7 8; do echo ████████████████; done; printf '\033[0mTEXT-%s\n' $((40+2))", pane, "TEXT-42")
    t.settle()
    second = desk.new()
    sessions = {w: desk.state(w)["workspace"] for w in (first, second)}
    t.need(sessions[first] != sessions[second], "The windows show different sessions")
    t.check(ink(t, first) > 500 and ink(t, second) == 0, "Only the first window shows the text")

    def carry(source, target, label):
        t.say(f"Carry it {label}")
        # The window in use lies over the other one: leave some of that in sight.
        for window, width, height in ((target, 1250, 800), (source, 760, 520)):
            desk.use(window)
            t.ask("resize", width=width, height=height)
            t.wait(lambda: t.state()["size"] == [width, height], "The window has its size", quiet=True)
            t.settle()
        rest = ink(t, source)
        t.window = source
        t.move(t.find(f"pane-header-{pane}").at(.3))
        t.press()
        desk.point = x, y = desk.on_screen(source, t.at)
        ax, ay, aw, ah = desk.state(target)["area"]
        spots = [desk.on_screen(target, (ax + aw * i / 20, ay + ah * j / 20)) for i in range(4, 18) for j in range(6, 17)]
        left, top, wide, high = desk.windows()[source]
        there = next((s for s in spots if not (left - 20 < s[0] < left + wide + 20 and top - 20 < s[1] < top + high + 20)), None)
        t.need(there, "Some of the other window is in sight")
        desk.to(x + 40, y + 30, .3, follows=False)
        t.check(ink(t, source) > rest * .3, "Its text is drawn as it is lifted")
        t.window = source
        least = rest
        for share in (.4, .7, 1.):
            desk.to(x + (there[0] - x) * share, y + (there[1] - y) * share, .4, follows=False)
            # The windows lie over each other: either may be the one that draws it.
            least = min(least, max(ink(t, source), ink(t, target)))
            t.window = source
        t.check(least > rest * .1, f"And all the way ({least:.0f} of {rest:.0f} at least)")
        t.wait(lambda: ink(t, target) > rest * .1, "The other window shows it before the drop", 4)
        desk.shot(f"over-{label.split()[-1]}")
        t.window = source
        t.release()
        t.wait(lambda: str(pane) in desk.state(target)["metadata"] and str(pane) not in desk.state(source)["metadata"], "It moves there", 15)
        desk.use(target)
        t.soon(lambda: ink(t, target) > rest * .3, "Its text is drawn after the drop")
        t.check(t.pid(pane) == pid and "TEXT-42" in t.text(pane), "It is the same shell, with its text")
        desk.shot(f"in-{label.split()[-1]}")

        def switch(session):
            panel = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
            t.click(t.button(panel, f"session-shared://local-{session}"))
            t.wait(lambda: t.state()["workspace"] == session and t.state()["ready"], f"The window shows {session}", 15, quiet=True)
            t.settle()
        away = next(s["id"] for s in t.state()["sessions"] if s["name"] == "away")
        switch(away)
        t.check(ink(t, target) == 0, "Another session in that window does not show it")
        switch(sessions[target])
        t.soon(lambda: ink(t, target) > rest * .3, "Back in its session, its text is drawn")
        t.run(f"echo ON-{label.split()[-1]}-$((40+2))", pane, f"ON-{label.split()[-1]}-42")

    carry(first, second, "to the second")
    carry(second, first, "back to the first")
    t.check(set(desk.windows()) == {first, second}, "Both windows are still open")
