from _stash import Stash

SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.


def play(t):
    s = Stash(t)
    t.labelled_tabs("ALPHA")
    t.open_bistro()
    alpha = t.state()["pane"]
    beta = t.split(alpha)
    pid = t.pid(beta)
    s.paint(beta)
    s.settle()
    ax, ay, aw, ah = t.state()["area"]
    windows = len(t.windows())
    alone = lambda: t.rect(alpha)[2] > aw * .95 and t.rect(alpha)[3] > ah * .95

    t.say("Overview: a border shows the main area")
    plain = t.capture()
    s.overview()
    picture = t.capture()
    (left, top), (right, bottom) = t.on_sheet(ax, ay), t.on_sheet(ax + aw, ay + ah)
    t.check(abs((right - left) / (bottom - top) - aw / ah) < .01, "It has the shape of the window's main area")
    line = lambda y: max(max(abs(a - b) for a, b in zip(picture.getpixel((int((left + (right - left) * .5) * 2), int(y * 2) + d)),
                                                         picture.getpixel((int((left + (right - left) * .5) * 2), int(y * 2) + d + 2)))) for d in range(-10, 10))
    t.check(line(top) > 20 and line(bottom) > 20, "Its border is drawn")
    t.shot("overview")

    t.say("Drag BETA past the right edge")
    s.drop(beta, ax + aw + 90, ay + 80)
    t.need(s.stashed(beta), "BETA is stashed")
    t.check(alone(), "ALPHA fills the main area")
    t.check(beta in t.tab_panes(), "BETA stays in this tab")
    s.rendered(beta)
    t.shot("stash-right")
    stash = t.rect(beta)

    t.say("Back in Main View, nothing moves it")
    t.action("FitToMainView")
    s.settle()
    for on in (False, True):
        t.set_tiling(on)
        s.settle()
    s.same_place(beta, stash, "Turning tiling off and on leaves it there")
    size = t.state()["size"]
    t.ask("resize", width=1100, height=900)
    t.wait(lambda: t.state()["size"] == [1100, 900], "The window is resized", quiet=True)
    s.settle()
    s.same_place(beta, stash, "Resizing the window leaves its place and size")
    t.ask("resize", width=size[0], height=size[1])
    t.wait(lambda: t.state()["size"] == size, "The window is as before", quiet=True)
    s.settle()

    t.say("Drag it back inside")
    s.overview()
    s.drop(beta, ax + aw * .48, ay + 100)
    t.check(not s.stashed(beta), "BETA is a tile again")
    x = [t.rect(p) for p in (alpha, beta)]
    t.check(x[0][0] + x[0][2] <= x[1][0] + .1 or x[1][0] + x[1][2] <= x[0][0] + .1 or x[0][1] + x[0][3] <= x[1][1] + .1 or x[1][1] + x[1][3] <= x[0][1] + .1,
            "The two tiles do not overlap")
    t.check(t.pid(beta) == pid and "MARKER-42" in t.text(beta), "It keeps its shell and its output")

    t.say("Stash it to the left")
    s.drop(beta, ax - t.rect(beta)[2] - 100, ay + 100)
    t.check(s.stashed(beta) and t.rect(beta)[0] < 0, "It can be at negative positions")
    s.rendered(beta)
    stash = t.rect(beta)
    t.say("Escape cancels a drag")
    t.move(t.find(f"pane-header-{beta}").at(.2))
    t.press()
    t.move(t.on_sheet(ax + aw / 2, ay + ah / 2), seconds=.8)
    t.check(t.find(f"pane-{beta}").bounds[0] > t.on_sheet(ax, ay)[0], "The pane follows the pointer", )
    t.keys("escape")
    t.release()
    s.settle()
    s.same_place(beta, stash, "It is back in its place, still stashed")
    t.say("Type in the stash, then move it above the main area")
    t.click(t.find(f"terminal-surface-{beta}").at(.5, .7))
    t.wait(lambda: t.state()["pane"] == beta, "A click gives it the keyboard")
    t.run("echo stashed-$((1+1))", beta, "stashed-2")
    s.paint(beta)
    s.overview()
    s.drop(beta, ax + aw * .25, ay - t.rect(beta)[3] - 90)
    s.nothing_selected(beta)
    now = t.rect(beta)
    t.check(s.stashed(beta) and now[1] + now[3] < ay, "It can be entirely above the main area")
    s.rendered(beta)
    stash = now

    t.say("Other worlds keep the stash and its shell")
    for world in ("Flat 3D", "Bistro"):
        if world == "Bistro":
            t.open_bistro()
        else:
            t.set_world("flat-3d")
        s.settle()
        s.same_place(beta, stash, f"{world} keeps its place")
        t.check(t.find(f"pane-{beta}").shown and t.find(f"pane-{alpha}").shown, "Both panes are in view")
        if world == "Bistro":
            s.rendered(beta)
        t.shot(world.lower().replace(" ", "-"))
        t.action("FitToMainView")
        s.settle()
        t.check(t.state()["framing"] == "Main", "Main View still works")
        s.overview()
    t.check(t.pid(beta) == pid and "MARKER-42" in t.text(beta), "Its shell and output survive")
    t.check(len(t.order()) == 1 and len(t.windows()) == windows, "No tab or window was created")
