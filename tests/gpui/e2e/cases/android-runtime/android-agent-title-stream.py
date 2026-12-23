"""Six terminals change their titles and print coloured Unicode at once, as busy
agents do. No agent runs.

On a connected phone, the idle delay of its adb link is measured first and
subtracted, so the times are the app's own."""
import os
import re
import time

from _touch import calm, released, straight

TIMEOUT = 400
FRAMES, EVERY = 40, .25
SOURCE = f"""import time
time.sleep(3)
for frame in range({FRAMES}):
    print('\\x1b]2;Agent spinner %04d\\x07' % frame + '\\x1b[36m' + ('render %04d 한글 abcdefghijklmnopqrstuvwxyz\\n' % frame) * 10 + '\\x1b[0m', end='', flush=True)
    time.sleep({EVERY})
print('THROUGHPUT_' + 'DONE', flush=True)
"""


def link_delay(t):
    """Milliseconds a connected phone's link adds to every answer."""
    if not os.environ.get("GRAFFITTY_E2E_ADB"):
        return 0.
    waits = []
    for _ in range(30):
        began = time.monotonic()
        t.windows()
        waits.append((time.monotonic() - began) * 1000)
    delay = sorted(waits)[len(waits) // 2]
    t.say(f"At rest, an answer takes {delay:.0f} ms over the phone's link")
    return delay


def play(t):
    first = t.state()["pane"]
    t.say("Setup: six terminals in one tab")
    while len(t.tab_panes()) < 6:
        count = len(t.tab_panes())
        # The tallest one is halved, so all keep a phone's full width.
        t.tap(t.find(f"pane-header-{max(t.tab_panes(), key=lambda p: t.box(p)[3])}").at(.3))
        t.action("NewPaneBelow")
        t.wait(lambda: len(t.tab_panes()) == count + 1, "A pane opens", quiet=True)
        t.settle(30)
    panes = t.tab_panes()
    script = t.home / "stream.py"
    script.write_text(SOURCE)
    # The server's command line starts them together, without six slow taps.
    start = t.home / "start"
    for pane in panes:
        calm(t)  # A pane just typed in is enlarged, over its neighbour's title.
        t.tap(t.find(f"pane-header-{pane}").at(.3))
        t.wait(lambda: t.state()["pane"] == pane, "Its terminal has the keyboard", quiet=True)
        straight(t, f"until [ -f {start} ]; do sleep .1; done; python3 {script}")
    t.action("SettleEffects")
    t.action("Overview")
    t.settle(30)
    link = link_delay(t)
    t.say("All six work at once")
    start.touch()
    titles, moves, last = {p: set() for p in panes}, dict.fromkeys(panes, 0), {}
    waits, began, drawn = [], time.monotonic(), t.state()["frames"]
    while (now := time.monotonic()) - began < 3 + FRAMES * EVERY + 2:
        t.windows()  # Answered between two frames, so its wait is the app's.
        waits.append(max(0., (time.monotonic() - now) * 1000 - link))
        state = t.state()
        for pane in panes:
            if found := re.search(r"spinner (\d+)", state["metadata"][str(pane)]["title"]):
                titles[pane].add(found[1])
            history = state["panes"][str(pane)]["history"]
            moves[pane] += last.get(pane, history) != history
            last[pane] = history
        time.sleep(.01)
    frames = t.state()["frames"] - drawn
    waits.sort()
    middle, most, worst = waits[len(waits) // 2], waits[int(len(waits) * .95)], waits[-1]
    t.shot("streaming")
    for pane in panes:
        t.wait(lambda: "THROUGHPUT_DONE" in t.text(pane).replace("\n", ""), f"t{pane} shows all its output", 20)
        t.check(len(titles[pane]) > 1, f"Its title changed {len(titles[pane])} times on the phone")
        t.check(moves[pane] >= 20, f"Its text was seen to move at least 20 times ({moves[pane]})")
    t.say(f"The app answers in {middle:.0f} ms, 95% in {most:.0f} ms, at worst in {worst:.0f} ms; {frames} frames")
    t.check(most < 50, f"95% of the app's answers come within 50 ms ({most:.0f} ms)")
    t.check(worst < 500, f"It never stalls for half a second ({worst:.0f} ms)")
    t.check(not t.messages(), "The connection held")
    released(t, first)
