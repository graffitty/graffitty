"""The font size keys resize what is under the pointer: the status line, a whole
panel, a bar, a floating panel and a mod's overlay. Sizes and a closed status
line survive a restart.

GPUI only: it has no shared scenario."""
CARD = """import { View, div } from "graffitty-ui";
import { props, openOverlay } from "graffitty";
export default class Card extends View {
  init() { this.clicks = 0; }
  render() {
    const p = props() ?? {};
    return div().size_full().bg("#224466").text_color("#ffffff").child(`Card ${this.clicks}`)
      .id(`clicks-${this.clicks}`).on_click((_event, cx) => { this.clicks += 1; cx.notify(); })
      .child(div().id(`side-${p.docked ? p.side : "none"}`).w(60).h(10).on_click(() => {}))
      .child(div().id("open-card").w(60).h(10).on_click(() => openOverlay({ mod: "card", kind: "dialog", width: 300, height: 200 })))
      .child(div().id("open-window").w(60).h(10).on_click(() => openOverlay({ mod: "card", kind: "window", width: 320, height: 220 })));
  }
}
"""

MODS = """
[effects]
profile = "off"
[mods.notes]
entry = "./mods/card/main.js"
host = "panel"
title = "Notes"
place = "right"
size = 220
open = true
[mods.ticker]
entry = "./mods/card/main.js"
host = "bar"
place = "top"
size = 24
open = true
[mods.below]
entry = "./mods/card/main.js"
host = "panel"
title = "Below"
place = "bottom"
after = "status-line"
size = 90
open = true
[mods.loose]
entry = "./mods/card/main.js"
host = "panel"
title = "Loose"
place = "none"
size = 240
open = false
[mods.card]
entry = "./mods/card/main.js"
host = "panel"
place = "right"
open = false
[[menu.items]]
label = "View::Line by name"
action = "OpenPanel"
name = "status-line"
[[menu.items]]
label = "View::Loose by name"
action = "OpenPanel"
name = "loose"
"""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def main_window(t):
    """The app's window, not that of a floating panel."""
    return max(t.windows(), key=lambda w: w["bounds"][2] * w["bounds"][3])["id"]


def line_by_name(t):
    """The menu entry for the status line. The first `OpenPanel` entry is named after its action."""
    t.keys("ctrl+a")
    t.type(":OpenPanel")
    chosen = lambda: [row["title"] for row in t.state()["command"]["rows"]][:1]
    t.wait(lambda: chosen() == ["Line by name"], "The command line lists it", quiet=True)
    t.keys("enter")


def in_own_window(t, main, own, size, what):
    """The font size keys over another window, sent to the workspace and to that window."""
    normal = size()
    for receiver, name in ((main, "the workspace"), (own, "that window")):
        t.window = own
        t.move((60, 100))
        t.window = receiver
        t.keys("cmd+=")
        t.wait(lambda: size() > normal, f"{what} zooms while {name} has the keys")
        t.keys("cmd+0")
        t.wait(lambda: abs(size() - normal) < .01, "And returns")
    t.window = main


def play(t):
    panels = lambda: t.state()["hits"]["panels"]
    surface = lambda name: next((key for key, p in panels().items() if p["name"] == name), "no-panel")
    zoom = lambda name: panels()[surface(name)]["zoom"]
    box = lambda name: t.find(surface(name)).bounds
    title = lambda name: f"dock-title-{int(surface(name).rsplit('-', 1)[1]) + 1}"  # Of an added panel.
    # What the panels and the status line take below the terminals.
    below = lambda: t.state()["size"][1] - t.state()["area"][1] - t.state()["area"][3]

    def step(name, key, passes, message):
        t.keys(key)
        t.wait(lambda: passes(zoom(name)), message)
        t.settle()

    def bigger_and_back(name, what, held="cmd"):
        step(name, f"{held}+=", lambda z: z > 1, f"{what}: a bigger font size zooms it")
        t.shot(f"zoomed-{name}")
        step(name, f"{held}+0", lambda z: z == 1, f"{what}: the reset key returns it to its size")

    folder = t.home / "config/graffitty/mods/card"
    folder.mkdir(parents=True)
    (folder / "main.js").write_text(CARD)
    t.relaunch(MODS)
    t.window = main_window(t)
    t.wait(lambda: {"notes", "ticker", "below"} <= {p["name"] for p in panels().values()}, "The added mods load", quiet=True)

    t.say("The status line")
    height, room = box("status-line")[3], below()
    others = {name: zoom(name) for name in ("sessions", "notes", "below")}
    t.move(t.find(surface("status-line")).at())
    step("status-line", "cmd+=", lambda z: z > 1, "The font size keys zoom it under the pointer")
    t.check(box("status-line")[3] > height, "Its bar is taller")
    t.check(below() > room, "The terminals give it that room")
    t.check({name: zoom(name) for name in others} == others, "No other panel changes")
    for _ in range(30):
        t.keys("cmd+=")
    t.wait(lambda: abs(zoom("status-line") - 3) < .01, "It stops at 3 times its size")
    t.shot("status-line-largest")
    for _ in range(40):
        t.keys("cmd+-")
    t.wait(lambda: abs(zoom("status-line") - .5) < .01, "It stops at half its size")
    step("status-line", "cmd+0", lambda z: z == 1, "The reset key returns it to its size")
    t.check(abs(box("status-line")[3] - height) < 1 and abs(below() - room) < 1, "Its bar and its room too")

    t.say("A panel after the status line")
    line, after = box("status-line"), box("below")
    t.check(after[1] >= line[1] + line[3], "It takes the row below the line")

    t.say("A side panel's rail")
    rail = box("notes")
    t.check(rail[2] < 80, "It starts folded to its rail")
    t.move(t.find(surface("notes")).at())
    bigger_and_back("notes", "Over the rail")
    t.double_click(t.find("dock-sidebar-edge-1").at())
    t.wait(lambda: t.has(title("notes")) and abs(t.find(title("notes")).bounds[2] - 220) < 1.5, "A double-click on its edge opens it to its configured size")
    t.settle()

    t.say("A whole panel: its title, then folded")
    t.move(t.find(title("notes")).at(.4))
    bigger_and_back("notes", "Over its title")
    t.click(t.find(title("notes")).at(.4))
    t.settle()
    t.move(t.find(title("notes")).at(.4))
    before = t.find(title("notes")).bounds[3]
    t.keys("cmd+=")
    t.wait(lambda: t.find(title("notes")).bounds[3] > before, "Folded, its title grows")
    t.keys("cmd+0")
    t.wait(lambda: abs(t.find(title("notes")).bounds[3] - before) < 1, "And returns")
    t.click(t.find(title("notes")).at(.4))
    t.settle()

    t.say("An added bar")
    t.move(t.find(surface("ticker")).at())
    bigger_and_back("ticker", "A bar")

    t.say("A dialog a mod opens")
    t.click(t.button(surface("notes"), "open-card"))
    card = lambda: next((e for e in t.elements() if e.name.startswith("mod-overlay-card-")), None)
    t.wait(card, "The dialog opens")
    t.settle()
    width = card().bounds[2]
    t.move(card().at())
    t.keys("cmd+=")
    t.wait(lambda: card().bounds[2] > width, "The font size keys zoom it")
    t.shot("zoomed-dialog")
    t.keys("cmd+0")
    t.wait(lambda: abs(card().bounds[2] - width) < 1, "The reset key returns it to its size")
    t.keys("escape")
    t.wait(lambda: not card(), "Escape closes it", quiet=True)

    t.say("A mod's overlay in a window of its own")
    main, known = t.window, {w["id"] for w in t.windows()}
    added = lambda: next((w for w in t.windows() if w["id"] not in known), None)
    t.click(t.button(surface("notes"), "open-window"))
    own = t.wait(added, "The window opens")["id"]
    in_own_window(t, main, own, lambda: added()["bounds"][2], "The overlay's window")
    t.window = own
    t.keys("escape")
    t.window = main
    t.wait(lambda: not added(), "Escape closes it")

    t.say("A panel floating in a window of its own")
    known = {w["id"] for w in t.windows()}
    t.menu("Loose by name")
    own = t.wait(added, "The panel opens in a window")["id"]
    t.settle()
    name = surface("loose")
    size = lambda: t.ask("state", window=main)["hits"]["panels"][name]["zoom"]
    in_own_window(t, main, own, size, "The panel")
    t.menu("Loose by name")
    t.wait(lambda: not added(), "It closes", quiet=True)

    t.say("Close the status line, then restart")
    t.move(t.find(surface("status-line")).at())
    step("status-line", "cmd+=", lambda z: z > 1, "It is zoomed")
    kept = zoom("status-line")
    line_by_name(t)
    t.wait(lambda: not t.has(surface("status-line")), "OpenPanel closes it by name")
    t.settle()
    t.args = ["--touch-controls"]  # Floating panels stay in the window.
    t.relaunch()
    t.window = main_window(t)
    t.check(not t.has(surface("status-line")), "It is still closed")
    line_by_name(t)
    t.wait(lambda: t.has(surface("status-line")), "OpenPanel opens it by name")
    t.settle()
    t.check(abs(zoom("status-line") - kept) < .01, "It kept its size")

    t.say("A floating panel in the window")
    t.menu("Loose by name")
    t.wait(lambda: t.has(surface("loose")), "It opens", quiet=True)
    t.settle()
    number = int(surface("loose").rsplit("-", 1)[1]) + 1
    t.need(t.has(f"inline-panel-{number}"), "The panel floats inside the window")
    t.move(t.find(f"inline-title-{number}").at(.4))
    bigger_and_back("loose", "Over its title", "ctrl")  # Touch controls take the shortcuts of phones.
    t.move(t.find(surface("loose")).at())
    bigger_and_back("loose", "Over its content", "ctrl")

    t.say("The floating panel over the status line")
    clicks = lambda: next(int(key.split("-")[1]) for key, _ in panels()[surface("loose")]["hits"] if key.startswith("clicks-"))
    switch = t.button(surface("status-line"), "prefix")
    x, y, w, h = t.find(f"inline-panel-{number}").bounds
    at = switch.at()
    t.need(x < at[0] < x + w and y < at[1] < y + h, "It covers the prefix switch")
    t.shot("over-the-status-line")
    for press, name in ((t.click, "A click"), (t.tap, "A tap")):
        before = clicks()
        press(at)
        t.wait(lambda: clicks() == before + 1, f"{name} there reaches the panel")
        t.settle()
        t.check(not t.state()["prefix"], "And not the status line's switch")
