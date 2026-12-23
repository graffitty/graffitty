import json
import re


def play(t):
    settle = lambda: t.settle(30)  # The camera eases back slowly after a layout change.
    t.labelled_tabs("CLI")
    first = t.state()["pane"]
    tab, shell, count = t.state()["tab"], t.pid(first), 0
    layout = lambda: t.state()["layout"]["layout"]["tabs"][str(tab)]
    rects = lambda: settle()["rects"]

    def cli(command, fails=False):
        """Run `gft tiling` in the focused terminal and return its JSON reply."""
        nonlocal count
        count += 1
        out, done = t.home / f"tiling-{count}.json", t.home / f"tiling-{count}.done"
        t.type(f'"$GRAFFITTY_BIN" tiling {command} > {out} 2>&1; echo $? > {done}', enter=True)
        t.wait(lambda: done.is_file() and done.read_text().strip(), f"{command}: the command ends", quiet=True)
        code, text = done.read_text().strip(), out.read_text()
        t.check((code != "0") == fails, f"gft tiling {command} {'is refused' if fails else 'succeeds'}" + ("" if (code != "0") == fails else f": {text}"))
        try:
            return json.loads(text)
        except ValueError:
            return {"text": text}

    def new_window():
        before = t.tab_panes(tab)
        cli("new-window")
        t.wait(lambda: len(t.tab_panes(tab)) == len(before) + 1 and t.state()["ready"], "A pane opens", quiet=True)
        settle()
        opened = next(p for p in t.tab_panes(tab) if p not in before)
        t.soon(lambda: t.state()["pane"] == opened, "The new pane, focused in the shared layout, has the keyboard")
        t.click(t.find(f"pane-header-{opened}").at(.2))
        t.wait(lambda: t.state()["pane"] == opened, "It is focused", quiet=True)

    def tiles_fit():
        state = settle()
        x, y, w, h = state["area"]
        boxes = [state["rects"][key] for key in keys(layout()["tiles"])]
        t.check(all(a >= x - .1 and b >= y - .1 and a + c <= x + w + .1 and b + d <= y + h + .1 for a, b, c, d in boxes),
                "Every tile fits the main area")
        t.check(not any(a[0] < b[0] + b[2] - .1 and b[0] < a[0] + a[2] - .1 and a[1] < b[1] + b[3] - .1 and b[1] < a[1] + a[3] - .1
                        for i, a in enumerate(boxes) for b in boxes[i + 1:]), "Tiles do not overlap")

    t.menu("Floating Pane Physics")  # Off: exact places, with no pushing.
    t.say("Horizontal tiles, then two new panes")
    cli("layout h_tiles")
    t.check(layout()["enabled"], "The command line enables tiling")
    new_window()
    new_window()
    boxes = list(rects().values())
    t.check(len(boxes) == 3 and len(t.order()) == 1, "It creates three live panes in one tab")
    t.check(len({round(b[1]) for b in boxes}) == 1 and max(b[2] for b in boxes) - min(b[2] for b in boxes) < 2, "They are equal and side by side")
    t.say("Split vertically, then open the fourth pane")
    cli("split vertical")
    new_window()
    bottom = t.state()["pane"]
    cli("focus up")
    t.wait(lambda: t.state()["pane"] != bottom, "Focus reaches the upper neighbour")
    top, now = t.state()["pane"], rects()
    t.check(now[f"t{top}"][0] == now[f"t{bottom}"][0] and now[f"t{top}"][1] < now[f"t{bottom}"][1], "It is directly above")
    left = max((p for p in t.tab_panes() if now[f"t{p}"][0] < now[f"t{top}"][0]), key=lambda p: now[f"t{p}"][0])
    t.say("Join with the left neighbour, then move above it")
    cli("join-with left")
    joined = rects()
    t.check(joined[f"t{top}"][0] == joined[f"t{left}"][0] and joined[f"t{top}"][1] > joined[f"t{left}"][1], "The pane joins below its left neighbour")
    cli("move up")
    moved = rects()
    t.check(t.state()["pane"] == top, "Moving keeps the keyboard on the same pane")
    t.check(moved[f"t{top}"][1] < joined[f"t{top}"][1] and moved[f"t{top}"][1] < moved[f"t{left}"][1], "Moving up places it before its joined neighbour")
    tiles_fit()
    t.shot("joined")
    t.say("Toggle floating and tiling without losing panes")
    cli("layout floating tiling")
    after = rects()
    t.check(not layout()["enabled"] and all(abs(a - b) < .6 for k in moved for a, b in zip(moved[k], after[k])), "Floating keeps every pane where it was")
    cli("layout floating tiling")
    settle()
    t.check(layout()["enabled"], "The same command goes back to tiling")
    cli("layout horizontal vertical")
    settle()
    t.check(layout()["tiles"]["axis"] == "v", "Layout cycles the root direction")
    before = layout()
    cli("layout accordion", fails=True)
    t.check(layout() == before, "An unsupported layout changes nothing")
    cli("balance-sizes")
    settle()
    t.check(not re.search(r'"weights?"', json.dumps(layout()["tiles"])) or balanced(layout()["tiles"]), "Balance leaves equal siblings")
    tiles_fit()
    t.say("Overview, then Main")
    cli("view overview")
    settle()
    t.check(t.state()["framing"] == "Overview" and t.state()["zoom"] < .5, "The command line shows Overview")
    cli("view main")
    settle()
    t.check(t.state()["framing"] == "Main" and abs(t.state()["zoom"] - 1) < .001, "And returns to Main View")
    status = cli("status")
    t.check(len((status.get("result") or status).get("panes", [])) == 4, "Status reports all four panes")
    t.say("A terminal in another tab cannot change this window's view")
    env = t.home / "caller"
    t.type(f'(while [ ! -f {env}.go ]; do sleep .05; done; "$GRAFFITTY_BIN" tiling view overview > {env} 2>&1; echo $? > {env}.done) &', enter=True)
    t.open_tabs(2)
    active = t.state()["tab"]
    t.check(active != tab, "A second tab is shown")
    (t.home / "caller.go").touch()
    t.wait((t.home / "caller.done").is_file, "The other tab's command ends", quiet=True)
    settle()
    t.check("inactive_tab" in env.read_text() and (t.home / "caller.done").read_text().strip() != "0", f"It is refused as inactive_tab ({env.read_text().strip()})")
    t.check(t.state()["tab"] == active and t.state()["framing"] == "Main", "The shown tab and its view stay")
    t.check(t.pid(first) == shell, "The original shell survives every command")


def keys(tree):
    return [tree["pane"]] if "pane" in tree else [k for child in tree["children"] for k in keys(child)]


def balanced(tree):
    if "pane" in tree:
        return True
    weights = tree.get("weights") or [1]
    return max(weights) - min(weights) < 1e-6 and all(map(balanced, tree["children"]))
