"""One dialog saves and restores checkpoints: it previews every session, and
takes only the checked ones.

Not covered: the words and numbers it shows (look at the pictures), another
computer's checkpoints, and real fingers."""
import json
import shutil
import time
import uuid

from _apps import outside
from harness import ROOT

SETUP = {"client": '[terminal]\ncursor_blink = "off"\n[effects]\nprofile = "off"\n'}
TIMEOUT = 400
NAME = "Before the move"


def live(t):
    return {row["id"]: row for row in json.loads(outside(t, "session", "list", "--json"))}


def files(t):
    """The manual checkpoints, oldest first."""
    folder = t.home / "state/graffitty/checkpoints" / b"manual".hex()
    return sorted(folder.glob("checkpoint-*.json"))  # Named after the time. A rename changes only the file's own time.


def named(prefix, t):
    return [e for e in t.elements() if e.name.startswith(prefix) and e.name[len(prefix):].isdigit()]


def rows(t):
    return named("checkpoint-session-", t)


def panes(t):
    return {e.name: [round(v, 1) for v in e.bounds] for e in named("checkpoint-pane-", t)}


def still(t):
    """Wait until the map has not moved for a moment."""
    last, since = panes(t), time.monotonic()
    while time.monotonic() - since < .4:
        time.sleep(.05)
        if (now := panes(t)) != last:
            last, since = now, time.monotonic()


def coasts(t, area):
    """Flick the map; whether it still moves. The test app can stall between
    two moves, which reads as a finger at rest: then flick again."""
    t.spread(area.at(), 60, 180)  # Room to coast.
    t.swipe(area.at(.6, .5), area.at(.4, .5), seconds=.2)
    before = panes(t)
    time.sleep(.05)
    return panes(t) != before


def widest(t):
    return max((r[2] for r in panes(t).values()), default=0)


def pinch(t, factor, steps=16):
    """A trackpad pinch in the dialog. `t.pinch` goes to the workspace's own
    macOS monitor, which leaves other windows to GPUI; `dx` goes to GPUI."""
    x, y = t.at
    t.overlay.key("pinch in" if factor > 1 else "pinch out")
    for phase, count, delta in (("started", 1, 0), ("moved", steps, factor ** (1 / steps) - 1), ("ended", 1, 0)):
        for _ in range(count):
            t.send(dict(type="pinch", x=x, y=y, dx=0, delta=delta, phase=phase))
            time.sleep(1 / 60)


def opens(t, restore=False, sessions=2):
    """The dialog from its menu entry, in a window of its own. It starts on Save."""
    t.window = None
    t.menu("Checkpoints…")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The dialog opens", quiet=True)
    t.wait(lambda: t.has("save-checkpoint"), "It starts on Save", quiet=True)
    if restore:
        t.click("checkpoint-mode-restore")
        t.wait(lambda: t.has("restore-checkpoint"), "Restore is one click away", quiet=True)
    t.wait(lambda: len(rows(t)) == sessions and panes(t), f"It lists {sessions} sessions and draws the first", 15)


def closed(t, message, seconds=20):
    t.wait(lambda: all(w["desktop"] for w in t.windows()), message, seconds)
    t.window = None


def row_of(t, tabs):
    """The place in the list of the session with this many tabs. Shows it."""
    for index in range(len(rows(t))):
        t.click(rows(t)[index].at(.7))
        end = time.monotonic() + 1  # The picture follows a frame later.
        while time.monotonic() < end:
            if len(named("checkpoint-preview-tab-", t)) == tabs:
                return index
            time.sleep(.03)
    t.need(False, f"A listed session has {tabs} tabs")


def crop(t, name):
    """The pixels of an element of the dialog."""
    x, y, w, h = t.find(name).visible
    picture = t.capture()
    size = next(win["bounds"] for win in t.windows() if win["id"] == t.window)
    scale = picture.width / size[2]
    return picture.convert("RGB").crop([round(v * scale) for v in (x, y, x + w, y + h)]).tobytes()


def fixture(t):
    """A session of three terminals in two tabs."""
    data = json.loads((ROOT / "tests/fixtures/checkpoint-layout.json").read_text())
    data["windows"] = data["windows"][:1]
    data["windows"][0]["session_name"] = "alpha"
    path = t.home / "fixture.json"
    path.write_text(json.dumps(data))
    return path


def with_agents(t, source):
    """A newer history entry like `source`, with two agents wired to each other.
    The second floats far outside Main View."""
    data = json.loads(source.read_text())
    window = next(w for w in data["windows"] if len(w["tabs"]) == 1)
    for pane, kind in zip(window["panes"], ("claude", "antigravity")):
        pane["agent"] = {"kind": kind, "session_id": str(uuid.uuid4()), "env": {}}
        if kind == "antigravity":
            pane["agent"].update(profile=str(t.home / ".gemini"), shared=False)
    first, second = (f"t{pane['id']}" for pane in window["panes"][:2])
    ports = {"inputs": [{"id": "in"}], "outputs": [{"id": "out", "mode": "read"}]}
    window["graph"].update(
        nodes=[{"node": node, "manifest": ports, "attention": None} for node in (first, second)],
        edges=[{"from": first, "from_port": "out", "to": second, "to_port": "in", "read": True, "send": False}])
    floating = next(leaf for leaf in window["tabs"][0]["tree"]["windows"] if leaf["pane"] == second)
    floating.update(stashed=True, rect={"rect2": [2600, 400, 900, 560]})
    window["tabs"][0]["tree"].pop("tiles", None)
    data["name"] = "Two agents"
    source.write_text(json.dumps(data))


def play(t):
    home = t.state()["workspace"]
    t.say("Two sessions: this one with two terminals, and alpha with two tabs")
    t.action("NewPaneRight")
    t.wait(lambda: len(t.tab_panes()) == 2, "A second terminal opens", quiet=True)
    t.settle()
    outside(t, "checkpoint", "restore", "--checkpoint", str(fixture(t)))
    t.need(len(live(t)) == 2, "Both are there")

    save(t)
    preview(t)
    rename(t)
    sidebar(t)
    restore(t, home)
    imported(t)
    busy(t)
    fingers(t)


def save(t):
    t.say("Save only alpha, with a name")
    opens(t)
    t.type(NAME)
    alpha = row_of(t, 2)
    every = crop(t, "checkpoint-counts")
    t.shot("save")
    t.click("checkpoint-all")
    t.wait(lambda: crop(t, "checkpoint-counts") != every, "All sessions clears them: the totals change")
    t.keys("enter")
    t.shot("save-none")
    t.click("checkpoint-all")
    t.wait(lambda: crop(t, "checkpoint-counts") == every, "Again checks them all: the totals are back")
    t.check(not files(t), "Enter saved nothing while none was checked")
    t.click(f"checkpoint-session-check-{1 - alpha}")
    t.wait(lambda: crop(t, "checkpoint-counts") != every, "Without this session the totals are smaller")
    t.shot("save-one")
    t.click("save-checkpoint")
    closed(t, "Save closes the dialog")
    t.need(len(files(t)) == 1, "It writes one file")
    data = json.loads(files(t)[0].read_text())
    t.check(data.get("name") == NAME, f"The file has the name ({data.get('name')!r})")
    t.check([(w["session_name"], len(w["tabs"]), len(w["panes"])) for w in data["windows"]] == [("alpha", 2, 3)],
            f"And only alpha, whole ({[(w['session_name'], len(w['tabs']), len(w['panes'])) for w in data['windows']]})")

    t.say("The same with the keyboard, and Escape")
    opens(t)
    t.keys("escape")
    closed(t, "Escape closes it")
    t.check(len(files(t)) == 1, "And writes nothing")
    opens(t)
    alpha = row_of(t, 2)
    t.keys("up" if alpha else "down")
    t.wait(lambda: len(named("checkpoint-preview-tab-", t)) == 1, "An arrow shows the other session")
    t.keys("down" if alpha else "up")
    t.wait(lambda: len(named("checkpoint-preview-tab-", t)) == 2, "And the opposite one shows alpha")
    before = crop(t, "checkpoint-counts")
    t.keys("space")
    t.wait(lambda: crop(t, "checkpoint-counts") != before, "Space clears it")
    t.keys("enter")
    closed(t, "Enter saves")
    t.need(len(files(t)) == 2, "It writes a second file")
    data = json.loads(files(t)[1].read_text())
    t.check(not data.get("name"), "Without a name, none is made up")
    t.check([len(w["tabs"]) for w in data["windows"]] == [1], "It holds only the other session")

    t.gft("checkpoint", "save", "--tag", "manual", "--name", "Everything")
    t.gft("checkpoint", "save", "--tag", "manual", "--name", "Two agents")
    t.need(len(files(t)) == 4, "The command line adds two with both sessions")
    with_agents(t, files(t)[3])


def preview(t):
    t.say("Look around in a saved checkpoint")
    opens(t, restore=True)
    t.wait(lambda: len(named("checkpoint-entry-", t)) == 4, "It lists the four checkpoints")
    alpha = row_of(t, 2)
    t.click(rows(t)[1 - alpha].at(.7))
    t.wait(lambda: len(panes(t)) == 2, "The other session has two panes")
    t.shot("agents")
    t.click(rows(t)[alpha].at(.7))
    t.wait(lambda: len(named("checkpoint-preview-tab-", t)) == 2, "Alpha has two tabs", quiet=True)
    counts = []
    for index in (0, 1):
        t.click(f"checkpoint-preview-tab-{index}")
        t.wait(lambda: len(panes(t)) == 2 - index, f"Tab {index + 1} shows {2 - index} of its panes")
        counts.append(len(panes(t)))
    t.click(rows(t)[1 - alpha].at(.7))
    t.wait(lambda: len(named("checkpoint-preview-tab-", t)) == 1, "The other session again", quiet=True)

    area, fitted = t.find("checkpoint-preview-map"), panes(t)
    left, top, width, height = area.bounds
    t.check(all(x >= left and y >= top and x + w <= left + width and y + h <= top + height for x, y, w, h in fitted.values()), "At first every pane is inside the map")
    main = t.find("checkpoint-main-view").bounds
    t.check(main[0] >= left and main[1] >= top and main[0] + main[2] <= left + width and main[1] + main[3] <= top + height, "Main View has its outline inside the map")
    t.check(max(r[0] for r in fitted.values()) > main[0] + main[2], "And the floating agent is outside it")

    def fits(how, message):
        how()
        t.wait(lambda: panes(t) == fitted, message, 5)
    size = widest(t)
    t.move(area.at())
    pinch(t, 1.8)
    t.wait(lambda: widest(t) > 1.5 * size, "A pinch zooms in")
    t.shot("pinched")
    fits(lambda: t.click("checkpoint-preview-fit"), "The Fit button shows every pane again")
    t.move(area.at())
    t.scroll(2, lines=True, mods=["cmd"])
    t.wait(lambda: widest(t) > 1.05 * size, "Cmd and the wheel zoom in")
    fits(lambda: t.double_click(area.at(.5, .95)), "A double click fits too")
    start = min(r[1] for r in fitted.values())
    t.move(area.at())
    t.scroll(-60)
    t.wait(lambda: min(r[1] for r in panes(t).values()) < start - 30, "A scroll moves the map")
    fits(lambda: t.click("checkpoint-preview-fit"), "Fit")
    start = min(r[0] for r in fitted.values())
    t.drag(area.at(.4, .5), area.at(.55, .6))
    t.wait(lambda: min(r[0] for r in panes(t).values()) > start + 30, "So does a drag")
    fits(lambda: t.click("checkpoint-preview-fit"), "Fit")

    t.say("Choose with the keyboard")
    t.click(named("checkpoint-entry-", t)[0])
    t.wait(lambda: panes(t), "The first checkpoint", quiet=True)
    still(t)
    whole, size = panes(t), widest(t)
    t.move(area.at())
    pinch(t, 1.8)
    t.wait(lambda: widest(t) > 1.5 * size, "Zoomed in")
    t.keys("down")
    t.keys("up")
    t.wait(lambda: panes(t) == whole, "Another checkpoint starts with every pane in sight")
    t.keys("down")
    t.keys("down")
    t.wait(lambda: len(rows(t)) == 1 and len(panes(t)) == 2, "Two down is the third checkpoint, with one session")
    t.keys("down")
    t.wait(lambda: len(rows(t)) == 1 and len(named("checkpoint-preview-tab-", t)) == 2, "The next is the named one, with alpha")
    t.shot("named")
    t.keys("right")
    t.wait(lambda: len(named("checkpoint-entry-", t)) != 4, "Right shows the automatic ones")
    t.keys("left")
    t.wait(lambda: len(named("checkpoint-entry-", t)) == 4, "Left comes back")
    t.keys("escape")
    closed(t, "Escape closes it")
    t.check(len(live(t)) == 2, "Nothing was restored")


def names(t):
    """The names in the manual history, newest first."""
    return [json.loads(path.read_text()).get("name") for path in reversed(files(t))]


def tall(t, index):
    return t.find(f"checkpoint-entry-{index}").bounds[3]


def rename(t):
    t.say("Change a saved checkpoint's name")
    opens(t, restore=True)
    t.wait(lambda: len(named("checkpoint-entry-", t)) == 4, "The checkpoints are listed", quiet=True)
    t.click(named("checkpoint-entry-", t)[1])
    t.wait(lambda: len(rows(t)) == 2 and panes(t), "Its sessions are listed", quiet=True)
    t.click("checkpoint-session-check-0")
    still(t)
    was, counts, shown = names(t), crop(t, "checkpoint-counts"), panes(t)
    t.check(was[:2] == ["Two agents", "Everything"], f"Its name is Everything ({was})")

    t.keys("f2")
    t.wait(lambda: t.has("checkpoint-rename"), "F2 edits it in its row")
    t.shot("rename")
    t.type("No")
    for key in ("down", "space", "up", "right"):
        t.keys(key)
    time.sleep(.3)
    t.check(t.has("checkpoint-rename") and len(rows(t)) == 2 and crop(t, "checkpoint-counts") == counts, "Arrows and Space stay in the name")
    t.keys("escape")
    t.wait(lambda: not t.has("checkpoint-rename"), "Escape ends the edit")
    t.check(t.has("restore-checkpoint") and names(t) == was, "The dialog stays, and so does the name")

    t.keys("f2")
    t.wait(lambda: t.has("checkpoint-rename"), "F2 again", quiet=True)
    t.type("All of it")
    t.keys("enter")
    t.wait(lambda: names(t)[1] == "All of it", "The typed text replaces the name, and Enter saves it", 20)
    t.wait(lambda: not t.has("checkpoint-rename"), "The row shows it", quiet=True)
    t.check(crop(t, "checkpoint-counts") == counts and panes(t) == shown, "What is checked and shown did not change")
    t.shot("renamed")

    row = t.find("checkpoint-entry-3")
    t.click(row.at(.4), button="right")
    t.wait(lambda: t.has("checkpoint-entry-menu"), "A right click on another row opens its menu")
    t.shot("rename-menu")
    t.keys("escape")
    t.wait(lambda: not t.has("checkpoint-entry-menu"), "Escape closes only the menu")
    t.click(row.at(.4), button="right")
    t.wait(lambda: t.has("checkpoint-entry-menu"), "It opens again", quiet=True)
    t.click("checkpoint-entry-menu-0")
    t.wait(lambda: t.has("checkpoint-rename"), "Rename… edits that row")
    t.type("Alpha alone")
    t.click("checkpoint-preview-map")
    t.wait(lambda: names(t)[3] == "Alpha alone", "A click elsewhere saves it", 20)
    t.wait(lambda: not t.has("checkpoint-rename"), "The edit ends", quiet=True)

    t.click("checkpoint-rename-button")
    t.wait(lambda: t.has("checkpoint-rename"), "The pencil edits the selected row")
    t.keys("backspace")
    t.keys("enter")
    t.wait(lambda: not names(t)[1], "A blank name removes it", 20)
    t.wait(lambda: not t.has("checkpoint-rename"), "The row shows its age", quiet=True)
    t.shot("unnamed")

    file = files(t)[2]
    t.keys("f2")
    t.wait(lambda: t.has("checkpoint-rename"), "One more edit", quiet=True)
    t.type("Too late")
    file.rename(file.with_suffix(".away"))
    t.keys("enter")
    t.wait(lambda: t.has("checkpoint-message"), "A checkpoint that is gone says so in the dialog", 20)
    t.wait(lambda: len(named("checkpoint-entry-", t)) == 3, "And leaves the list")
    file.with_suffix(".away").rename(file)
    t.keys("escape")
    closed(t, "Escape closes the dialog")


def sidebar(t):
    t.say("Make the lists wider and narrower")
    opens(t, restore=True)
    t.wait(lambda: len(named("checkpoint-entry-", t)) == 4, "The checkpoints are listed", quiet=True)
    width = lambda: t.find("checkpoint-history").bounds[2]
    usual, line = width(), tall(t, 1)
    grip = lambda: t.find("checkpoint-divider").at()
    x, y = grip()
    t.drag((x, y), (x + 120, y))
    t.wait(lambda: abs(width() - usual - 120) < 3, "The divider follows the pointer")
    t.shot("wide-lists")
    x, y = grip()
    t.drag((x, y), (x - 600, y))
    t.wait(lambda: 120 < width() < usual, "They stop before they are too narrow to read")
    t.check(tall(t, 1) > line, "The counts take a second line instead of being cut")
    t.shot("narrow-lists")
    narrow = width()
    t.keys("escape")
    closed(t, "Escape")
    opens(t, restore=True)
    t.check(abs(width() - narrow) < 1, "The next dialog is as narrow")
    t.double_click(grip())
    t.wait(lambda: abs(width() - usual) < 1, "A double click restores the usual width")
    x, y = grip()
    t.drag((x, y), (x + 80, y))
    t.wait(lambda: abs(width() - usual - 80) < 3, "Wider again", quiet=True)
    t.keys("escape")
    closed(t, "Escape")

    t.say("The same in French, after a restart")
    config = t.home / "config/graffitty/client.toml"
    english = config.read_text()
    config.write_text(english.replace('"en-US"', '"fr"', 1))
    t.relaunch(video=True)
    t.action("Checkpoints")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The dialog opens", quiet=True)
    t.wait(lambda: t.has("checkpoint-mode-restore"), "It is ready", quiet=True)
    t.click("checkpoint-mode-restore")
    t.wait(lambda: t.has("checkpoint-history") and len(rows(t)) == 2 and panes(t), "It lists the checkpoints", 15)
    t.check(abs(width() - usual - 80) < 3, "The width outlives the app")
    t.double_click(grip())
    t.wait(lambda: abs(width() - usual) < 1, "The usual width", quiet=True)
    t.shot("french")
    t.keys("escape")
    closed(t, "Escape")
    config.write_text(english)
    t.relaunch(video=True)


def choose_alpha(t):
    """`Everything`, with only alpha checked."""
    opens(t, restore=True)
    t.wait(lambda: len(named("checkpoint-entry-", t)) == 4, "The checkpoints are listed", quiet=True)
    t.click(named("checkpoint-entry-", t)[1])
    t.wait(lambda: len(rows(t)) == 2 and panes(t), "Its sessions are listed", quiet=True)
    alpha = row_of(t, 2)
    t.click(f"checkpoint-session-check-{1 - alpha}")
    return alpha


def restore(t, home):
    t.say("Restore only alpha")
    before = set(live(t))
    choose_alpha(t)
    t.shot("restore-one")
    t.click("restore-checkpoint")
    closed(t, "The dialog closes when it is restored")
    t.wait(lambda: len(live(t)) == 3, "One session is new", 20)
    copy = next(iter(set(live(t)) - before))
    t.check(t.state()["workspace"] == home, "The window stays where it was")

    t.say("Restore it again")
    choose_alpha(t)
    t.keys("enter")
    t.wait(lambda: t.has("copy-checkpoint"), "It asks: alpha is open already", 20)
    t.shot("already-open")
    t.keys("escape")
    t.wait(lambda: not t.has("copy-checkpoint") and t.has("restore-checkpoint"), "Escape takes back the question, not the dialog")
    t.keys("enter")
    t.wait(lambda: t.has("open-checkpoint-session"), "It asks again", 20, quiet=True)
    t.click("open-checkpoint-session")
    closed(t, "Open the existing session closes the dialog")
    t.wait(lambda: t.state()["workspace"] == copy and t.state()["ready"], "The window shows the restored alpha", 20)
    t.settle()
    t.check(len(t.order()) == 2 and len(live(t)) == 3, "It has both tabs, and no other copy was made")
    choose_alpha(t)
    t.keys("enter")
    t.wait(lambda: t.has("copy-checkpoint"), "It asks once more", 20, quiet=True)
    t.click("copy-checkpoint")
    closed(t, "Restore another copy closes the dialog")
    t.wait(lambda: len(live(t)) == 4, "And makes one", 20)

    t.say("The other session was never restored, so there is nothing to ask")
    alpha = choose_alpha(t)
    for index in (0, 1):  # Now only the other one.
        t.click(f"checkpoint-session-check-{index}")
    t.click("restore-checkpoint")
    closed(t, "It is restored at once")
    t.wait(lambda: len(live(t)) == 5, "One more session", 20)


def imported(t):
    t.say("A checkpoint file from elsewhere")
    path = t.home / "elsewhere.json"
    shutil.copyfile(files(t)[2], path)
    before = set(live(t))
    made = json.loads(outside(t, "checkpoint", "restore", "--checkpoint", str(path), "--session", "alpha"))
    t.check(len(made["sessions"]) == 1 and len(set(live(t)) - before) == 1, "The command line restores only alpha from it")


def busy(t):
    """The workspace and the dialog's own window share a thread."""
    t.say("A terminal prints all the time behind the dialog")
    stop = t.home / "stop"
    t.type(f"i=0; while [ ! -e {stop} ]; do i=$((i+1)); echo busy $i; sleep .03; done", enter=True)
    t.wait(lambda: "busy 20" in t.text(t.state()["pane"]), "It prints", quiet=True)
    opens(t, restore=True)
    time.sleep(1)  # Its opening is over.

    def drawn(act):
        count = lambda: {w["desktop"]: w["frames"] for w in t.windows()}
        before, begun = count(), time.monotonic()
        act()
        after, took = count(), time.monotonic() - begun
        return (after[True] - before[True]) / took, (after[False] - before[False]) / took

    main, dialog = drawn(lambda: time.sleep(2))
    t.check(main > 12 and dialog < 6, f"The dialog does not follow each frame of the workspace ({main:.0f} and {dialog:.0f} a second)")
    t.move(t.find("checkpoint-preview-map").at())
    main, dialog = drawn(lambda: [pinch(t, factor, 40) for factor in (2, .5, 2)])
    t.check(dialog > 2 * main and main < 14, f"The workspace gives way while the map moves ({main:.0f} and {dialog:.0f} a second)")
    time.sleep(1)
    main, _ = drawn(lambda: time.sleep(2))
    t.check(main > 12, f"Then it draws as before ({main:.0f} a second)")
    t.keys("escape")
    closed(t, "Escape closes it")
    stop.touch()
    t.settle()


def fingers(t):
    t.say("On a touch screen the dialog is inside the window")
    t.args = ["--touch-controls"]
    t.relaunch(video=True)
    t.menu("Checkpoints…")
    t.wait(lambda: t.has("checkpoint-mode-restore"), "The dialog opens", quiet=True)
    t.click("checkpoint-mode-restore")
    t.wait(lambda: t.has("checkpoint-dialog") and len(rows(t)) == 2 and panes(t), "It opens", 15)
    t.check(len(t.windows()) == 1, "No other window does")
    hidden = [e.name for e in t.elements() if e.name.startswith(("terminal-surface-", "pane-header-", "tab-strip", "floating-control"))]
    t.check(not hidden, f"The workspace behind it is not drawn ({hidden})")
    t.settle()
    area, fitted, size = t.find("checkpoint-preview-map"), panes(t), widest(t)
    start = min(r[0] for r in fitted.values())
    t.swipe(area.at(.5, .5), area.at(.35, .5))
    t.wait(lambda: panes(t) and min(r[0] for r in panes(t).values()) < start - 20, "One finger moves the map")
    still(t)  # A tap while the map coasts only stops it.
    t.tap("checkpoint-preview-fit")
    t.wait(lambda: panes(t) == fitted, "A tap on Fit shows every pane", 5)
    for press, how in ((t.click, "A click"), (t.tap, "One tap")):
        t.check(any(coasts(t, area) for _ in range(6)), "The map coasts after a flick")
        press("checkpoint-preview-fit")
        t.wait(lambda: panes(t) == fitted, f"{how} on Fit during the coast shows every pane", 3)
        still(t)
        t.check(panes(t) == fitted, "And the coast does not move it again")
    before = t.state()["view"]
    t.move(area.at())
    t.pinch(1.8)
    t.wait(lambda: widest(t) > 1.5 * size, "A trackpad pinch zooms the map")
    t.check(t.state()["view"] == before, "And not the workspace behind the dialog")
    t.tap("checkpoint-preview-fit")
    t.wait(lambda: panes(t) == fitted, "Fit", 5)
    t.spread(area.at(), 60, 150)
    t.wait(lambda: widest(t) > 1.5 * size, "Two fingers zoom in")
    t.shot("fingers")

    width = lambda: t.find("checkpoint-history").bounds[2]
    usual, grip = width(), t.find("checkpoint-divider")
    t.swipe(grip.at(), (grip.at()[0] + 90, grip.at()[1]))
    t.wait(lambda: abs(width() - usual - 90) < 6, "A finger drags the divider")
    t.wait(lambda: panes(t), "The map is still there", quiet=True)

    t.say("As narrow as a phone")
    t.ask("resize", width=420, height=860)
    t.wait(lambda: t.find("checkpoint-dialog").bounds[2] < 420, "The dialog follows the window", 5)
    t.settle()
    body = t.find("checkpoint-dialog").bounds
    t.shot("narrow")
    for name in ("dismiss-checkpoints", "restore-checkpoint"):
        x, y, w, h = t.find(name).bounds
        t.check(x >= body[0] and x + w <= body[0] + body[2] and y + h <= body[1] + body[3], f"{name} is inside the dialog")
    area = t.find("checkpoint-preview-map")
    t.check(area.visible[2] > 250 and area.visible[3] > 100, f"The map can be used ({[round(v) for v in area.visible]})")
    pencil = t.find("checkpoint-rename-button").bounds
    t.check(min(pencil[2:]) >= 40, f"The pencil is large enough for a finger ({[round(v) for v in pencil]})")
    t.tap("checkpoint-rename-button")
    t.wait(lambda: t.has("checkpoint-rename"), "A tap on it edits the name")
    t.shot("narrow-rename")
    t.ask("resize", width=420, height=420)
    t.wait(lambda: t.find("checkpoint-dialog").bounds[3] < 420, "As low as over a keyboard", 5)
    t.settle()
    x, y, w, h = t.find("checkpoint-rename").visible
    t.check(w > 250 and h > 25 and y + h < 420, f"The edited row is still in sight ({[round(v) for v in (x, y, w, h)]})")
    t.shot("keyboard-rename")
    t.type("From a phone")
    t.keys("enter")
    t.wait(lambda: names(t)[0] == "From a phone", "Enter saves it", 20)
    t.wait(lambda: not t.has("checkpoint-rename") and t.has("restore-checkpoint"), "Then the whole dialog is back")
    t.ask("resize", width=420, height=860)
    t.wait(lambda: t.find("checkpoint-dialog").bounds[3] > 700, "Tall again", 5, quiet=True)
    t.settle()
    t.tap(t.find("checkpoint-entry-0").at(.4), hold=.7)
    t.wait(lambda: t.has("checkpoint-entry-menu"), "A long press opens the row's menu")
    t.shot("narrow-menu")
    t.tap("checkpoint-entry-menu-0")
    t.wait(lambda: t.has("checkpoint-rename"), "Rename… edits it")
    t.keys("escape")
    t.wait(lambda: not t.has("checkpoint-rename"), "Escape leaves it as it was")
    t.click("dismiss-checkpoints")
    t.wait(lambda: not t.has("checkpoint-dialog"), "Cancel closes it")
    t.wait(lambda: any(e.name.startswith("terminal-surface-") for e in t.elements()), "The workspace is drawn again")
