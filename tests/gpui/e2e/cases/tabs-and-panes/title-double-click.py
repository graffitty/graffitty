import math
import time


def play(t):
    settle = lambda: t.settle(30)  # The camera eases back slowly after a layout change.
    first = t.state()["pane"]
    shell = t.pid(first)
    t.say("First launch: a title double-click toggles to a 30% view and back")

    def view():
        now = settle()["view"]
        return now["scale"], now["x"], now["y"]

    def same(a, b, by=1.5):
        return abs(a[0] - b[0]) < .002 and math.dist(a[1:], b[1:]) < by

    def title(pane):
        return t.find(f"pane-header-{pane}").at(.2)

    def double(pane):
        """Double-click a title and return the zooms seen on the way."""
        t.double_click(title(pane))
        seen = []
        while not seen or t.state()["moving"]:
            seen.append(t.state()["view"]["scale"])
        return seen, view()

    def main():  # Every tab has the same Main View here.
        return same(view(), home)

    def layout():
        state = t.state()
        return state["rects"], state["layout"]["layout"]["tabs"][str(state["tab"])]["tiles"]

    home = view()
    _, small = double(first)
    x, y, w, h = t.state()["area"]
    box = t.find(f"pane-{first}").bounds
    share = max(box[2] / w, box[3] / h)
    t.check(abs(share - .3) < .015, f"With no earlier view, the first one shows the pane at 30% ({share:.1%})")
    t.check(math.dist(t.find(f"pane-{first}").at(), (x + w / 2, y + h / 2)) < 30, "It is centred")
    _, back = double(first)
    t.check(same(back, home), "The second one restores the first view")
    t.keys("cmd+enter")
    t.check(same(view(), small), "Cmd+Enter reaches the same 30% view")
    _, back = double(first)
    t.check(same(back, home), "A title double-click returns from it")
    t.say("Single pane: a double-click returns to Main View")
    t.action("Overview")
    settle()
    double(first)
    t.check(main(), "A single full-size pane returns to Main View")

    t.say("Two tiled panes: single clicks keep the tiles at every zoom")
    t.header(first, "split_right")
    t.wait(lambda: len(t.tab_panes()) == 2 and t.state()["ready"], "Two tiled panes exist")
    second = settle()["pane"]
    for zoom in (.3, 1, 1.5):
        t.action("FitToMainView")
        if not main():
            t.action("FitToMainView")
        settle()
        t.move(title(first))
        if zoom != 1:
            t.pinch(zoom)
        t.pan(60, 45, start=t.find(f"pane-{first}").at(.4, .3))
        start, before = view(), layout()
        t.check(abs(start[0] - zoom) < .1, f"The view is at {start[0]:.2f}x")
        t.move(title(first))
        place = t.find(f"pane-{first}").bounds
        t.press()
        time.sleep(.3)  # The person holds the button.
        t.check(t.find(f"pane-{first}").bounds == place and layout() == before, "Pressing a title moves nothing")
        t.move((t.at[0] + 1, t.at[1] + 1))
        t.release()
        settle()
        t.check(layout() == before and same(view(), start), "A single click with a tiny slip changes neither tiles nor view")
        seen, _ = double(first)
        t.check(any(min(start[0], 1) - .001 <= z <= max(start[0], 1) + .001 and abs(z - start[0]) > .003 and abs(z - 1) > .003 for z in seen)
                or (abs(start[0] - 1) < .01 and len(seen) > 2), f"The camera passes through views in between ({len(seen)} frames)")
        t.check(main(), "The full-height pane returns to Main View")
        t.check(layout() == before and not t.state()["moving"], "Its place stays, with no drag left over")
        _, back = double(first)
        t.check(same(back, start), f"The second double-click restores the view before ({start} -> {back})")
    t.say("A pinch takes over from a running fit")
    t.double_click(title(first))
    t.wait(lambda: t.state()["moving"], "The fit runs", quiet=True)
    x, y, w, h = t.state()["area"]
    t.move((x + w * .4, y + h * .5), seconds=.03)
    t.pinch(1.2, steps=4)
    pinched = view()
    t.check(not same(pinched, home), f"Zooming by hand cancels the fit ({pinched[0]:.2f}x)")
    t.action("FitToMainView")
    settle()

    t.say("Three panes: the full-height left goes home, a smaller right one fits alone")
    t.header(second, "split_down")
    t.wait(lambda: len(t.tab_panes()) == 3 and t.state()["ready"], "Three panes exist")
    settle()
    t.action("Overview")
    settle()
    double(first)
    t.check(main(), "The full-height left pane returns to Main View")
    _, fitted = double(second)
    x, y, w, h = t.state()["area"]
    box = t.find(f"pane-{second}").bounds
    t.check(not main() and math.dist((box[0] + box[2] / 2, box[1] + box[3] / 2), (x + w / 2, y + h / 2)) < 30,
            "The half-height right pane fits by itself, centred")
    t.check(max(box[2] / w, box[3] / h) > .8 and box[1] >= y, "It fills most of the view, with its title below the tab bar")
    t.shot("fitted-pane")
    t.action("FitToMainView")
    settle()
    t.click(title(second))
    t.wait(lambda: t.state()["pane"] == second, "The smaller pane has the keyboard", quiet=True)
    before = layout()
    t.keys("cmd+enter")
    t.check(same(view(), fitted), "Cmd+Enter fits it exactly as the title double-click does")
    t.check(t.state()["pane"] == second and layout() == before, "It keeps the keyboard and every tile")
    double(second)
    t.check(main(), "A double-click returns to the view the shortcut saved")
    t.action("Overview")
    settle()
    t.double_click(title(second))
    t.wait(lambda: t.state()["moving"], "The fit runs", quiet=True)
    t.action("FitToMainView")
    settle()
    t.check(main(), "Fit to Main View replaces a running fit")
    t.check(t.pid(first) == shell, "Navigation keeps the original shell")
    t.say("Vertical split: full-width panes return to Main View")
    t.open_tabs(2)
    top = t.state()["pane"]
    t.header(top, "split_down")
    t.wait(lambda: len(t.tab_panes()) == 2 and t.state()["ready"], "Two stacked panes exist")
    bottom = settle()["pane"]
    for pane in (top, bottom):
        t.action("Overview")
        settle()
        double(pane)
        t.check(main(), "A full-width pane returns to Main View")
