"""The user's own pane mods: a `host = "pane"` strip that takes clicks, and a
pane-header that draws the title and reads live data.

GPUI only: it has no shared scenario."""
from harness import address, number

STRIP = """import { View, div, h_flex } from "graffitty-ui";
import { pane } from "graffitty";
export default class Badge extends View {
  init() { this.clicks = 0; }
  render() {
    // The right half is not clickable.
    return h_flex().w(200).h(40).bg("#224466").text_color("#ffffff").text_size(12)
      .child(div().id("badge").w(100).h(40).on_click((_event, cx) => { this.clicks += 1; cx.notify(); })
        .child(`${pane()?.pane} clicks ${this.clicks}`));
  }
}
"""
HEADER = """import { View, div, h_flex } from "graffitty-ui";
import { panes, props } from "graffitty";
export default class Header extends View {
  render() {
    const p = props();
    if (p.part === "title") return div().size_full().bg("#ff00ff");
    return h_flex().size_full()
      .child(div().id("title").flex_1().h_full())
      .child(div().id(`panes-${panes().length}`).w(20).h_full());
  }
}
"""
MODS = """
[effects]
profile = "off"
[mods.pane-strip]
enabled = false
[mods.badge]
entry = "./mods/badge/main.js"
host = "pane"
[mods.pane-header]
entry = "./mods/header/main.js"
"""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    for name, source in (("badge", STRIP), ("header", HEADER)):
        folder = t.home / "config/graffitty/mods" / name
        folder.mkdir(parents=True)
        (folder / "main.js").write_text(source)
    t.relaunch(MODS, video=True)
    first = t.state()["pane"]

    t.say("A pane header of your own")
    def pink():
        x, y, w, h = t.find(f"pane-header-{first}").bounds
        part = t.pixels(t.capture(), [x + w * .2, y + h * .3, w * .3, h * .3])
        near = [r > 200 and g < 60 and b > 200 for r, g, b in part.getdata()]
        return sum(near) / max(1, len(near)) > .9
    t.wait(pink, "It draws the title")
    t.shot("title")
    counted = lambda n: any(key == f"panes-{n}" for key, _ in t.state()["hits"]["headers"].get(f"pane-header-{first}", []))
    t.move(t.find(f"pane-header-{first}").at(.4, .5))
    t.wait(lambda: counted(1), "Its buttons read live data: one pane")
    t.action("NewPaneRight")
    t.wait(lambda: len(t.tab_panes()) == 2, "A second pane opens")
    t.settle()
    t.move(t.find(f"pane-header-{first}").at(.4, .5))
    t.wait(lambda: counted(2), "And then two")

    t.say("A strip of your own")
    x, y, w, h = t.state()["area"]
    t.move((x + w / 2, y + h / 2))
    t.pinch(.45)
    t.settle()

    def strips():
        state = t.state()
        return {number(s["pane"]): {**s, "box": [s["box"][0], s["box"][1] + state["area"][1], *s["box"][2:]]}
                for s in state["strips"] if s["alpha"] > .5}
    panes = t.tab_panes()
    t.wait(lambda: set(strips()) == set(panes), "Each pane has the strip")
    text = lambda pane: strips()[pane]["text"]
    t.check(all(text(pane) == f"t{pane} clicks 0" for pane in panes), f"pane().pane names each pane ({[text(p) for p in panes]})")
    for count, pane in ((1, first), (2, first)):
        box = strips()[pane]["box"]
        t.click((box[0] + box[2] / 4, box[1] + box[3] / 2))
        t.wait(lambda: text(pane) == f"t{pane} clicks {count}", f"Click {count} reaches the mod")
        t.settle()
    other = next(pane for pane in panes if pane != first)
    t.check(text(other) == f"t{other} clicks 0", "The other pane's copy keeps its own count")
    t.check(t.state()["pane"] == first, "A click also selects the pane")
    t.shot("strip")

    t.say("Drag the strip by its other half")
    t.click(t.find(f"terminal-surface-{other}").at(.5, .7))
    t.wait(lambda: t.state()["pane"] == other, "The other pane is selected", quiet=True)
    t.set_tiling(False)
    x, y, w, h = t.rect(first)
    t.place(first, x, y, w, h * .6)
    t.settle()
    before, box = t.state()["rects"], strips()[first]["box"]
    grip = box[0] + box[2] * .8, box[1] + box[3] / 2
    aim = -330, 330  # Out of the Main View, which would fit the pane to itself.
    t.drag(grip, (grip[0] + aim[0], grip[1] + aim[1]))
    t.settle()
    state = t.state()
    moved = [(b - a) * state["view"]["scale"] for a, b in zip(before[address(first)][:2], state["rects"][address(first)][:2])]
    t.check(max(abs(a - b) for a, b in zip(moved, aim)) < 3, f"The pane moves with the pointer ({[round(n) for n in moved]})")
    t.check(state["rects"][address(other)] == before[address(other)], "The other pane stays")
    t.check(text(first) == f"t{first} clicks 2", "The drag is no click")

    t.say("The server knows the selected pane")
    t.click(t.find(f"terminal-surface-{other}").at(.5, .7))
    t.wait(lambda: t.state()["pane"] == other, "The other pane is selected")
    t.settle()
    box = strips()[first]["box"]
    t.click((box[0] + box[2] / 4, box[1] + box[3] / 2))
    t.wait(lambda: t.state()["pane"] == first and text(first) == f"t{first} clicks 3", "A click on the strip selects its pane again")
    t.settle()
    t.relaunch(video=True)
    t.check(t.state()["pane"] == first, "After a restart that pane is still the selected one")
