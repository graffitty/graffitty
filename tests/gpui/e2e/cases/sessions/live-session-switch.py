"""Switching a window between live sessions: each keeps its shells and its view.

The shared spec's status past 400 ms has no counterpart: GPUI only highlights the chosen
row, and says something if the switch fails (docs/everyday-use/sessions.md)."""
import json
import re

from _apps import App, alive, new_session, outside, sessions
from harness import free_port

QUIET = 'cursor_blink = "off"\n'
SETUP = {"client": f'[effects]\nprofile = "off"\n[terminal]\n{QUIET}'}
FLY = '[world]\npath = "{0}"\n[terminal]\n' + QUIET + '[effects]\ndisabled = ["sparks", "cursor_trail", "lighting", "pane_zoom", "sheet.ripple", "sheet.splash", "sheet.curvature", "camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof"]\n[worlds.{0}.session_switch]\neffect = "{1}"\n'
TIMEOUT = 480
GREEN, BLUE, MAGENTA = (0, 200, 0), (0, 0, 220), (220, 0, 220)


def same(a, b):
    return a["tab"] == b["tab"] and all(abs(a[k] - b[k]) < (.002 if k == "scale" else .5) for k in ("scale", "x", "y"))


def row(t, session, server="shared://local"):
    """A session's row in the Sessions panel."""
    panel = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
    return t.button(panel, f"session-{server}-{session}")


def shown(t, session, what, seconds=10):
    t.wait(lambda: t.state()["workspace"] == session and t.state()["ready"] and "session" not in t.state()["moving"], what, seconds)


def look(t, factor, dx, dy):
    """Zoom about the middle, then pan. The switch may follow at once."""
    x, y, w, h = t.state()["area"]
    t.move((x + w / 2, y + h / 2))
    t.pinch(factor)
    t.pan(dx, dy)


def near(picture, color, by=60):
    """The share of the picture close to a colour."""
    data = picture.convert("RGB").resize((picture.width // 4, picture.height // 4)).getdata()
    return sum(max(abs(a - b) for a, b in zip(c, color)) < by for c in data) / len(data)


def fill(t, color):
    """Colour the middle of the focused terminal, with letters on it."""
    r, g, b = color
    t.type(f"clear; i=0; while [ $i -lt 18 ]; do printf '\\033[48;2;{r};{g};{b}m%055d\\033[0m\\n' $i; i=$((i+1)); done", enter=True)
    t.wait(lambda: "0" * 50 in t.text() and near(t.capture(), color) > .1, "The terminal is coloured", quiet=True)


def switching(t):
    t.say("Two sessions; the first has two tabs")
    t.run("echo ALPHA-$((40+2))", expect="ALPHA-42")
    t.run("seq 1000 1200; export KEPT=yes", expect="1200")
    first_tab, first_pane = t.state()["tab"], t.state()["pane"]
    beside = t.split(first_pane)
    t.open_tabs(2)
    t.wait(lambda: t.state()["tab"] != first_tab, "The second tab is shown", quiet=True)
    a, alpha = t.state()["workspace"], t.state()["pane"]
    pid, tab = t.pid(alpha), t.state()["tab"]
    new_session(t, "beta")
    b = sessions(t)["beta"]["id"]
    window = t.windows()[0]["id"]

    t.say("Another window of the same session, with a view of its own")
    with App(t, "observer", "--workspace=main", server=t, client=SETUP["client"]) as other:
        other.select_tab(1) if other.state()["tab"] != tab else None
        look(other, .5, 60, 40)
        its_view = other.settle()["view"]

        t.say("Zoom and pan, and at once run `gft session attach` in the shell")
        t.type("printf 'DONE_%s\\n' SOON; clear", enter=True)
        look(t, .63, -90, 60)
        first = t.settle()["view"]
        t.check(first["scale"] < .9, "The first session is zoomed out", )
        t.type('"$GRAFFITTY_BIN" session attach -t beta; printf \'ATTACH_%s\\n\' DONE', enter=True)
        shown(t, b, "The window goes to beta")
        beta = t.state()["pane"]
        t.check([w["id"] for w in t.windows()] == [window], "It is the same window")
        t.check(beta != alpha and t.pid(beta) != pid, "It shows beta's own shell")
        t.check(t.settle()["view"]["scale"] == 1, "A first visit starts in Main View")
        t.check(other.state()["workspace"] == a and other.state()["pane"] == alpha, "The other window stays in its session")
        t.check(same(other.state()["view"], its_view), "It keeps its own view")
        other.run("echo OTHER-$((40+2))", alpha, "OTHER-42")

    t.say("Zoom in on beta, and choose the first session in the Sessions panel at once")
    look(t, 1.37, 80, -50)
    second = dict(t.state()["view"])
    t.click(row(t, a))
    shown(t, a, "The panel's row opens it")
    t.check(same(t.settle()["view"], first), "Its pan and zoom are back")
    t.check(t.state()["tab"] == tab and t.state()["pane"] == alpha and t.pid(alpha) == pid, "Its second tab and shell too")
    t.soon(lambda: "ATTACH_DONE" in t.text(alpha) and "OTHER-42" in t.text(alpha), "The command ended in the first shell")
    t.shot("first-session")

    t.say("Choose beta by name, after the command line's $")
    def choose(name):
        t.keys("ctrl+a")
        t.type("$" + name)
        t.wait(lambda: t.state()["command"]["open"], "The command line is open", quiet=True)
    choose("bet")
    t.wait(lambda: [r["title"] for r in t.state()["command"]["rows"]] == [f"beta  {b}"], "It lists beta alone")
    t.shot("by-name")
    t.keys("enter")
    shown(t, b, "Return opens beta")
    t.check(same(t.settle()["view"], second), "Beta has its own pan and zoom")

    t.say("Sessions that do not exist, and names that are taken")
    view = t.state()["view"]
    choose("nowhere")
    t.wait(lambda: not t.state()["command"]["rows"], "Nothing is listed for an unknown name")
    t.keys("enter")
    t.soon(lambda: t.state()["command"]["open"] and t.state()["command"]["status"], "The command line stays open and says so")
    t.say(f"It says: {t.state()['command']['status']}")
    t.shot("unknown")
    t.keys("escape")
    t.wait(lambda: not t.state()["command"]["open"], "It closes", quiet=True)
    for i, command in enumerate(("session attach -t nowhere", "session new -s main")):
        t.type(f'clear; "$GRAFFITTY_BIN" {command}; echo "end{i} $?"', enter=True)
        t.wait(lambda: re.search(rf"^end{i} \d", t.text(beta), re.M), "The command ends", quiet=True)
        reason = re.search(rf"^gft: (.+?)^end{i} [1-9]", t.text(beta), re.M | re.S)
        t.check(reason, f"`gft {command}` fails with a reason ({reason and reason[1].strip()})")
        t.check(t.state()["workspace"] == b and same(t.state()["view"], view) and alive(t.pid(beta)), "The window and its view stay")
    t.check(sorted(sessions(t)) == ["beta", "main"], "No session is made")

    t.say("A session made elsewhere appears without a switch")
    new_session(t, "later")
    c = sessions(t)["later"]["id"]
    t.wait(lambda: c in [s["id"] for s in t.state()["sessions"]] and any(k == f"session-shared://local-{c}" for p in t.state()["hits"]["panels"].values() for k, _ in p["hits"]),
           "It is in the panel")
    t.check(t.state()["workspace"] == b and same(t.state()["view"], view), "Beta is still shown, unmoved")

    t.say("Make a session here, rename it, and return")
    known = {s["id"] for s in t.state()["sessions"]}
    t.action("NewSession")
    t.wait(lambda: t.state()["workspace"] not in known and t.state()["ready"], "A new session opens at once, without asking for a name")
    d = t.state()["workspace"]
    t.check(t.settle()["view"]["scale"] == 1, "It starts in Main View")
    record = lambda: next(s for s in t.state()["sessions"] if s["id"] == d)
    t.wait(lambda: record() and not record()["name"], "Its name is automatic")
    fresh = t.pid(t.state()["pane"])
    outside(t, "session", "rename", "-t", d, "renamed")
    t.wait(lambda: record()["name"] == "renamed", "Its new name arrives")
    t.check(t.state()["workspace"] == d and t.pid(t.state()["pane"]) == fresh, "It is the same session and shell")
    t.click(row(t, a))
    shown(t, a, "The first session opens")
    t.check(same(t.settle()["view"], first) and t.pid(alpha) == pid, "It still has its view and shell")
    t.click(f"tab-{first_tab}")
    t.wait(lambda: t.state()["tab"] == first_tab, "Its first tab opens", quiet=True)
    t.check(set(t.tab_panes(first_tab)) == {first_pane, beside}, "That tab kept its split")
    past = t.text(first_pane, scrollback=True)
    t.check("ALPHA-42" in past and all(str(n) in past for n in range(1000, 1201)), "Its shell kept all its output")
    t.wait(lambda: t.elements(f"terminal-surface-{first_pane}"), "Its first pane is painted", quiet=True)
    t.click(f"terminal-surface-{first_pane}")
    t.run("echo kept-$KEPT", first_pane, "kept-yes")
    t.click(f"tab-{tab}")
    t.wait(lambda: t.state()["pane"] == alpha, "The second tab again", quiet=True)
    return a, b


def metrics(t):
    """How much is written where a zoomed-out pane's CPU and RAM are: left of it, right of their icons."""
    box = t.find(f"pane-{t.state()['pane']}").visible
    picture = t.pixels(t.capture(), (box[0] - 30, box[1] + 24, 24, 40)).convert("L")
    return sum(picture.histogram()[150:]) / (picture.width * picture.height)


def resources(t):
    """A session that was running all along, but never shown."""
    c = sessions(t)["later"]["id"]
    t.say("CPU and RAM of a session shown for the first time")
    t.click(row(t, c))
    shown(t, c, "It opens")
    look(t, .5, 0, 0)
    t.settle()
    t.soon(lambda: metrics(t) > .03, "Its CPU and RAM are there")
    t.shot("resources")


def interrupted(t, a, b):
    t.say("Turn back during a flight")
    if t.state()["workspace"] != a:
        t.click(row(t, a))
        shown(t, a, "The first session opens")
    view, rest = t.settle()["view"], t.capture()
    with t.slow_motion():
        t.click(row(t, b))
        t.wait(lambda: t.state()["workspace"] == b, "The flight to beta begins", quiet=True)
        begun = t.state()["frames"]
        t.wait(lambda: t.state()["frames"] > begun + 5, "It is on its way", quiet=True)
        t.check("session" in t.state()["moving"], "Beta is still flying in")
        t.click(row(t, a))
        t.wait(lambda: t.state()["workspace"] == a, "The first session is chosen again", quiet=True)
        t.shot("turned-back")
    shown(t, a, "It ends in the first session", 20)
    t.check(same(t.settle()["view"], view), "Its view is as before")
    x, y, w, h = t.state()["area"]
    t.soon(lambda: t.changed(rest, (x, y, w, h), by=60) < .005, "The picture is as before, with nothing left of beta")


def flights(t, a, b):
    """The transition itself, from Main View to a zoomed-out session."""
    for world in ("flat-2d", "flat-3d"):
        for effect in ("fly_away", "fly_away_and_in"):
            t.say(f"{effect.replace('_', ' ').capitalize()} in {world}")
            t.relaunch(client=FLY.format(world, effect), video=True)
            for session, color, factor in ((b, BLUE, .5), (a, GREEN, 1)):
                if t.state()["workspace"] != session:
                    t.click(row(t, session))
                    shown(t, session, "The session opens", 20)
                    t.settle()
                if t.state()["view"]["scale"] != 1:
                    t.action("FitToMainView")
                    t.wait(lambda: t.state()["view"]["scale"] == 1, "It is in Main View", quiet=True)
                fill(t, color)
                if factor != 1:
                    look(t, factor, 0, 0)
                t.settle()
            for start, end, old in ((a, b, GREEN), (b, a, BLUE)):
                before, frames = t.settle()["view"], []
                box = t.find(f"terminal-surface-{t.state()['pane']}").visible
                rest = t.capture()
                target = views.get((world, effect, end))
                with t.slow_motion():
                    t.click(row(t, end))
                    t.wait(lambda: "session" in t.state()["moving"], "The flight begins", quiet=True)
                    while "session" in t.state()["moving"]:
                        frames.append(t.capture())
                        if len(frames) == 4:
                            t.shot(f"{world}-{effect}-{'out' if start == a else 'back'}")
                shown(t, end, f"It ends in the {'zoomed-out' if end == b else 'fitted'} session", 20)
                after = t.settle()["view"]
                # Its letters leave one after another. Whatever has not left is where it
                # was, at the size it had: judged in the first frame that differs.
                kept = next((k for k in (1 - t.changed(rest, box, after=f, by=60) for f in frames) if k < .999), 0)
                t.check(len(frames) > 4 and kept > .5, f"The old session leaves at its own size ({kept:.1%} of it is unmoved when the first letters go, {len(frames)} frames)")
                if target:
                    t.check(same(after, target), "It ends in that session's own view")
                views[world, effect, start] = before
                views[world, effect, end] = after
                t.check(near(t.capture(), old) < .01, "Nothing of the old session is left")


views = {}


def other_server(t):
    """From a session P of another server to two of this one. A GPUI window is
    connected to one server at a time (saved-servers.md: Connect uses the
    current window), so P's rows leave the panel with it."""
    port = free_port()
    config = f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {port}\n'
    with App(t, "server-p", server_config=config, client=SETUP["client"]) as far:
        fill(far, MAGENTA)
        remote, p = far.remote(), far.state()["workspace"]
        file = t.home / "p.json"
        file.write_text(json.dumps({"url": remote["url"], "token": remote["token"]}))
        for visit in ("first", "second"):
            t.say(f"From another server's session P to two of this server, {visit} time")
            with App(t, f"both-{visit}", server=t, client=FLY.format("flat-2d", "fly_away"), args=(f"--remote-connection={file}",)) as app:
                app.wait(lambda: near(app.capture(), MAGENTA) > .1, "The window shows P", 20)
                rows = lambda: [k for v in app.state()["hits"]["panels"].values() if v["name"] == "sessions" for k, _ in v["hits"] if k.startswith("session-") and "/" not in k.rsplit("-", 1)[-1]]
                app.wait(lambda: {k.startswith("session-shared://local-") for k in rows()} == {True, False}, "The panel lists sessions of both servers")
                app.settle()
                app.click(row(app, A))
                app.wait(lambda: app.state()["workspace"] == A and near(app.capture(), GREEN) > .1 and "session" not in app.state()["moving"], "The first local session is shown", 20)
                app.settle()
                with app.slow_motion():
                    app.click(row(app, B))
                    app.wait(lambda: "session" in app.state()["moving"], "The flight begins", quiet=True)
                    pictures = []
                    while "session" in app.state()["moving"]:
                        pictures.append(app.capture())
                app.check(near(pictures[0], GREEN) > .05, "The flight to beta leaves from the first session")
                worst = max(near(picture, MAGENTA, 40) for picture in pictures)
                app.check(worst < .001, f"P is in none of its {len(pictures)} frames ({worst:.2%})")
                app.check(app.state()["workspace"] == B, "It arrives in beta")
        far.check(far.state()["workspace"] == p and near(far.capture(), MAGENTA) > .1, "The other server's window stays")


def play(t):
    global A, B
    A, B = switching(t)
    resources(t)
    flights(t, A, B)
    interrupted(t, A, B)
    other_server(t)
