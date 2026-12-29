"""Each monitor paints its own panes and previews incoming terminals."""

from PIL import ImageChops

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    main = t.windows()[0]["id"]
    one = t.state()["pane"]
    two = t.split(one)
    t.run(r"printf '\033[48;2;255;0;0m CARRIED-%d          \033[0m\n' 42", two, "CARRIED-42")

    def capture(name):
        picture = t.capture()
        picture.save(t.folder / f"{name}.png")
        t.shots.append(f"{name}.png")
        return picture

    def marked(picture):
        red, green, blue = picture.convert("RGB").split()
        return sum(ImageChops.subtract(red, ImageChops.lighter(green, blue)).histogram()[80:]) > 300

    def surfaces():
        return {int(e.name.split("-")[-1]) for e in t.elements()
                if e.shown and e.name.startswith("terminal-surface-")}

    def shows(window, panes, message):
        t.window = window
        t.wait(lambda: surfaces() == set(panes), message)
        state = t.settle()
        scale = state["view"]["scale"]
        for pane in panes:
            x, y, width, height = t.rect(pane)
            projected = (*t.on_sheet(x, y), width * scale, height * scale)
            t.check(max(abs(a - b) for a, b in zip(projected, t.box(pane))) < 1,
                    f"Terminal {pane} is painted at its layout position")

    t.say("Enable Multi-Monitor")
    t.menu("Multi-Monitor")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if w["id"] != main), None), "The form opens")
    t.wait(lambda: t.has("monitor-enabled"), "It shows the monitors", quiet=True)
    form = capture("dialog")
    t.check(form.getchannel("A").getextrema() == (255, 255), "The dialog is opaque to its corners")
    t.shot("form")
    t.click("monitor-enabled")
    t.click("monitor-count")
    t.keys("cmd+a")
    t.keys("3")
    t.keys("home")
    t.keys("delete")
    t.keys("2")
    t.keys("enter")
    t.click("monitor-apply")
    t.wait(lambda: sum(w["desktop"] for w in t.windows()) == 2 and len(t.windows()) == 2, "The second window opens", 15)
    second = next(w["id"] for w in t.windows() if w["id"] != main)
    t.window = second
    t.wait(lambda: t.state()["empty_slot"], "The second subtab starts empty")
    t.settle()

    empty = next(e for e in t.elements() if e.shown and e.path[-1].startswith("empty-slot-"))
    t.click(empty.at())
    t.check(t.state()["prefix"], "Retapping an empty tab arms the prefix")
    t.click(empty.at())
    t.check(not t.state()["prefix"], "Retapping again cancels the prefix")
    t.window = main
    t.ask("activate")
    before = t.settle()["layout"]
    t.move(t.find(f"pane-header-{two}").at(.3))
    t.press()
    t.move((max(w["bounds"][0] + w["bounds"][2] for w in t.windows()) + 200, 300))
    t.soon(lambda: not marked(capture("desktop-source")), "The desktop hides the carried terminal", 1)
    t.release()
    t.check(t.settle()["layout"] == before, "Release on the desktop cancels the move")
    shows(main, [one, two], "Both terminals return to the original layout")

    def carry(source, target, name, x, left_behind, arrived):
        # Convert between the overlapping windows using their desktop origins.
        t.window = target
        t.ask("activate")
        t.wait(lambda: t.windows()[0]["id"] == target, "The destination is in front", quiet=True)
        t.window = source
        bounds = {w["id"]: w["bounds"] for w in t.windows()}
        left, top, width, height = bounds[target]
        t.move(t.find(f"pane-header-{two}").at(.3))
        t.press()
        t.move((t.at[0] + 60, t.at[1] + 60))
        if name == "empty":
            t.move((max(b[0] + b[2] for b in bounds.values()) - bounds[source][0] + 80, height / 2))
            t.check(sum(w["shown"] for w in t.windows()) == 2, "No floating preview opens outside both windows")
        t.move((left - bounds[source][0] + width * x, top - bounds[source][1] + height * .45), seconds=.6)
        t.window = target
        t.soon(lambda: marked(t.capture()), f"The {name} slot previews the red terminal output")
        preview = capture(f"{name}-preview")
        t.window = source
        t.check(not marked(capture(f"{name}-source")), "The source hides the carried terminal")
        t.release()
        shows(source, left_behind, "Only the remaining terminal is painted at the source")
        t.check(not marked(capture(f"{name}-left")), "The moved output disappears from the source")
        shows(target, arrived, "The destination paints the new layout")
        t.check(marked(capture(f"{name}-landed")), "The moved terminal still shows its output")
        t.check(t.outlined(preview, t.rect(two), (128, 189, 255)) > .85, "The pane lands inside its blue preview outline")
        t.check(t.state()["pane"] == two, "The moved terminal has keyboard focus")

    t.say("Carry the marked terminal into the empty window")
    carry(main, second, "empty", .5, [one], [two])
    three = t.split(two)
    shows(second, [two, three], "The second window paints both sides of its split")
    shows(main, [one], "The first window keeps its terminal")
    t.say("Carry the terminal back into an occupied window")
    t.ask("activate")
    t.move(t.find(f"terminal-surface-{one}").at())
    t.pinch(.75)
    zoom = t.settle()["view"]["scale"]
    t.check(zoom < .9, "The receiving window is zoomed out")
    carry(second, main, "occupied", .72, [three], [one, two])
    t.check(abs(t.state()["view"]["scale"] - zoom) < .001, "The destination keeps its zoom")
    t.action("FitToMainView")
    t.settle()

    for window, other, kept, peer in [(main, second, [one, two], three), (second, main, [three], one)]:
        t.window = window
        extra = t.split(kept[-1])
        shows(window, [*kept, extra], "The new split appears")
        t.header(extra, "close")
        t.wait(lambda: t.state()["closing"] or extra not in t.tab_panes(), "Close acts on the split", quiet=True)
        if t.state()["closing"]:
            t.keys("enter")
        shows(window, kept, "Closing the split reflows its neighbours")
        t.window = other
        t.check(peer in surfaces() and extra not in surfaces(), "The other window keeps its panes")

    t.say("Return to a zoomed subtab after closing a family")
    t.window = second
    t.ask("activate")
    t.move(t.find(f"terminal-surface-{three}").at())
    t.pinch(.72)
    saved = t.settle()
    t.check(saved["view"]["scale"] < .9, "The secondary has its own zoom")
    t.window = main
    t.ask("activate")
    previous = t.state()["tab"]
    t.action("NewTab")
    fresh = t.wait(lambda: (tab := t.state()["tab"]) and tab != previous and tab, "A primary-only tab opens")
    t.window = second
    t.wait(lambda: t.state()["empty_slot"] == [fresh, 1], "The zoomed window switches to an empty slot")
    t.window = main
    t.action("CloseTab")
    t.wait(lambda: t.state()["closing"] or fresh not in t.order(), "The new tab closes", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.window = second
    t.wait(lambda: t.state()["tab"] == saved["tab"], "The secondary returns to its earlier terminal")
    restored = t.settle()["view"]
    t.check(all(abs(restored[k] - saved["view"][k]) < .01 for k in ("x", "y", "scale")),
            f'The previous camera returns ({saved["view"]} to {restored})')

    for window, other, slot in [(main, second, 1), (second, main, 0)]:
        t.window = window
        t.ask("activate")
        old = set(t.order())
        t.action("NewTab")
        new = t.wait(lambda: (tab := t.state()["tab"]) and tab not in old and tab, "New Tab selects the new subtab")
        t.wait(lambda: len(surfaces()) == 1 and t.state()["pane"] in surfaces(), "Its terminal takes focus")
        t.window = other
        t.wait(lambda: t.state()["empty_slot"] == [new, slot] and not surfaces(), "The peer follows to the matching empty slot")

    t.say("Move the last family to the front")
    t.window = second
    t.ask("activate")
    t.settle()
    peer = t.state()["layout"]["subtabs"]["families"][0][1]
    t.drag(t.find(f"tab-{new}").at(.3), t.find(f"tab-{peer}").at(.05), 1.2)
    t.wait(lambda: t.order()[0] == new, "The whole family moves to the front")
    t.check(t.settle()["tab"] == new, "The moved subtab stays selected")
    t.window = main
    t.wait(lambda: t.order()[0] == new and t.state()["empty_slot"] == [new, 0],
           "The other window keeps the matching empty subtab")

    t.say("Hold the marked pane over a label on the other monitor")
    t.ask("activate")
    t.click(t.find(f"tab-{previous}").at(.3))
    shows(main, [one, two], "The source family returns")
    t.window = second
    t.ask("activate")
    t.wait(lambda: t.windows()[0]["id"] == second, "The destination is in front", quiet=True)
    t.settle()
    bounds = {w["id"]: w["bounds"] for w in t.windows()}
    def peer_drag(fraction):
        t.window = second
        x, y = t.find(f"tab-{new}").at(fraction)
        x += bounds[second][0] - bounds[main][0]
        y += bounds[second][1] - bounds[main][1]
        t.window = main
        t.move(t.find(f"pane-header-{two}").at(.3))
        t.press()
        t.move((x, y + 90))
        t.move((x, y))
    peer_drag(.5)
    t.window = second
    t.wait(lambda: t.state()["tab"] == new, "The receiver opens its label before release")
    t.window = main
    t.wait(lambda: t.state()["empty_slot"] == [new, 0], "The source previews the matching empty slot")
    t.keys("escape")
    t.release()
    shows(main, [one, two], "Escape restores the carried pane and its family")
    shows(second, [three], "The other window returns to the same family")

    t.say("Insert the pane at the front of the other strip")
    peer_drag(.05)
    t.release()
    shows(second, [two], "The marked terminal moves to a new family in the receiving slot")
    inserted = t.state()["tab"]
    t.wait(lambda: t.order()[0] == inserted, "The new family occupies the indicated gap")
    t.window = main
    t.wait(lambda: t.state()["empty_slot"] == [inserted, 0], "The source follows the new family")

    t.say("Use the secondary window's own strip")
    t.window = second
    t.ask("activate")
    extra = t.split(two)
    shows(second, [two, extra], "The inserted family has two panes")
    t.drag(t.find(f"pane-header-{two}").at(.3), t.find(f"tab-{peer}").at(.05))
    shows(second, [two], "A local gap keeps the new family on the secondary")
    local = t.state()["tab"]
    t.window = main
    t.wait(lambda: t.state()["empty_slot"] == [local, 0], "The primary follows the new secondary tab")

    t.say("Insert a whole tab's last pane in a peer gap")
    t.ask("activate")
    t.wait(lambda: t.windows()[0]["id"] == main, "The primary is in front", quiet=True)
    t.settle()
    x, y = t.find(f"tab-{previous}").at(.05)
    x += bounds[main][0] - bounds[second][0]
    y += bounds[main][1] - bounds[second][1]
    t.window = second
    t.move(t.find(f"pane-header-{two}").at(.3))
    t.press()
    t.move((x, y + 90))
    t.move((x, y))
    t.release()
    shows(main, [two], "A lone pane moves into the other strip")
    moved = t.state()["tab"]
    t.wait(lambda: t.order().index(moved) + 1 == t.order().index(previous), "It lands immediately before the chosen family")
    t.window = second
    t.wait(lambda: t.state()["empty_slot"] == [moved, 1], "The secondary follows the new first slot")

    t.say("Shift-drag the lone pane out of its monitor")
    t.window = main
    t.ask("activate")
    t.move(t.find(f"pane-header-{two}").at(.3))
    t.mods = ["shift"]
    t.press()
    t.mods = []
    t.move((max(b[0] + b[2] for b in bounds.values()) - bounds[main][0] + 100, 300))
    t.release()
    detached = t.wait(lambda: next((w["id"] for w in t.windows()
                                    if w["desktop"] and w["id"] not in (main, second)), None),
                      "Shift at the start detaches a window")
    shows(detached, [two], "The detached pane arrives in its own window")
    t.check(marked(capture("detached-pane")), "The detached terminal keeps its output")
