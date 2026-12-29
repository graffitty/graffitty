"""Window launch options survive a world change."""
SETUP = {"args": ["--no-tabfx", "--render-scale=0.5", "--motion-render-scale=1", "--no-focus-skip"]}


def play(t):
    t.labelled_tabs("ALPHA", "BETA")
    for world in ("flat-3d", "flat-2d"):
        t.set_world(world)
        t.settle()
        target = next(tab for tab in t.order() if tab != t.state()["tab"])
        t.click(t.find(f"tab-{target}").at(.3, .5))
        t.wait(lambda: t.state()["tab"] == target, "The new tab is selected")
        state = t.state()
        t.check("tab" not in state["moving"], f"{world} omits the tab effect")
        t.check(state.get("tab_effect") == "none", "World settings preserve the launch veto")
        t.check(state.get("scenery_scales") == [.5, .5], "The still override caps the motion override")
        t.settle()
        t.shot(world)
