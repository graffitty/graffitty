import threading

SETUP = {"client": '[effects]\nprofile = "off"\n'}  # A still camera.
PLACES = 9  # Bistro's authored views, as in its camera.json.


def scenery(t):
    x, y, w, h = t.state()["area"]
    return x + w * .3, y + h * .3, w * .65, h * .6


def play(t):
    t.open_bistro()
    count = max(26, PLACES + 3)
    t.open_tabs(count)
    t.ask("resize", width=960, height=600)
    t.wait(lambda: t.state()["size"][0] == 960, "The window is narrow", quiet=True)
    t.settle(30)
    t.need(t.has("tab-scroll-›") or t.has("tab-scroll-‹"), f"{count} tabs do not fit, so the bar scrolls")
    order = t.order()
    strip = t.find("tab-strip").bounds
    home = None

    def slots():
        return {e.name: e.bounds for e in t.elements() if e.name.startswith("tab-slot-")}

    def reveal(tab):
        """Scroll the bar with its arrows until a whole tab shows, selecting nothing."""
        for _ in range(40):
            found = t.elements(f"tab-slot-{tab}")
            left, right = t.elements("tab-scroll-‹"), t.elements("tab-scroll-›")
            low, high = strip[0], t.find("new").bounds[0]
            if found and found[0].bounds[0] >= low - 1 and found[0].bounds[0] + found[0].bounds[2] <= high + 1:
                return found[0]
            box = slots().get(f"tab-slot-{tab}")
            before = slots()
            t.click((right if box and box[0] > low else left)[0])
            t.wait(lambda: slots() != before, "The bar scrolls", 3, quiet=True)
            t.settle()
        t.need(False, f"Tab {order.index(tab) + 1} can be scrolled into view")

    for index in (0, 23, 24, 25, 22, 1):
        tab = order[index]
        t.say(f"Click tab {index + 1}")
        slot = reveal(tab)
        before, start = slots(), t.state()["tab"]
        t.move(slot)
        shown, moves, stop = [start], [], threading.Event()

        def watch():
            link = type(t.link)(t.socket)  # A second connection sees every step.
            while not stop.is_set():
                now = link.ask("state")["tab"]
                if now != shown[-1]:
                    shown.append(now)
                boxes = {e[0][-1]: e[1] for e in link.ask("elements")["elements"] if e[0][-1].startswith("tab-slot-")}
                first = next(iter(boxes.keys() & before.keys()))
                slide = boxes[first][0] - before[first][0]
                moves.append(max(max(abs(boxes[n][0] - before[n][0] - slide), abs(boxes[n][2] - before[n][2])) for n in boxes.keys() & before.keys()))
        watcher = threading.Thread(target=watch)
        watcher.start()
        try:
            t.press()
            t.release()
            t.wait(lambda: t.state()["tab"] == tab, f"Tab {index + 1} is selected")
            t.settle(30)
        finally:
            stop.set()
            watcher.join()
        t.check(shown in ([start, tab], [tab]), f"No other tab is selected on the way ({shown})")
        t.check(t.state()["pane"] in t.tab_panes(tab), "Its terminal has the keyboard")
        t.check(max(moves) < .6, f"Tabs keep their widths and distances ({len(moves)} looks)")
        box = t.find(f"tab-slot-{tab}")
        t.check(box.visible[2] > 10 and t.has(f"close-tab-{tab}"), "The selected tab is visible, with its close button")
        # GPUI, like the tab-move-world-place spec: a session has one place, which all its tabs share.
        if home is None:
            home = t.capture()
        t.check(t.changed(home, scenery(t)) < .02, "The same Bistro view is behind it")
        t.run(f"echo tab-{index}-$((1+1))", expect=f"tab-{index}-2")
        t.settle(30)
    t.shot("overflow")
    t.check(t.order() == order, "The tabs keep their order")
    t.say("Go back to earlier tabs")
    for index in (24, 0):
        reveal(order[index])
        t.select_tab(index)
        t.check(f"tab-{index}-2" in t.text(), f"Tab {index + 1} still has its session")
