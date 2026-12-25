"""Save sessions, stop their server, and restore them beside a new shell.

The shared spec was written for Windows. This covers the shared behaviour on macOS, not
Windows. Restore works in the background in Graffitty: it opens no window
(docs/everyday-use/checkpoints.md), so the case opens the session afterwards.
A window started from the checkpoint also gets the saved camera, place and size."""
import json
import os
import signal
import stat
import subprocess

from _apps import App, alive, outside, sessions
from _defaults import receipt
from harness import GFT, ROOT, PrivateServer

SETUP = {"client": '[terminal]\ncursor_blink = "off"\n[world]\npath = "flat-3d"\n[effects]\ndisabled = ["sparks", "cursor_trail", "lighting", '
                   '"pane_zoom", "sheet.ripple", "sheet.splash", "sheet.curvature", "camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof"]\n'}
TIMEOUT = 400


def fixture(t, cwd):
    """Two sessions of three terminals: two tiled ones and one that floats, each."""
    data = json.loads((ROOT / "tests/fixtures/checkpoint-layout.json").read_text())
    for name, window in zip(("shown", "detached"), data["windows"]):
        window["session_name"] = name
        for i, pane in enumerate(window["panes"]):
            pane.update(cwd=str(cwd), font_size=14 + 2 * i, title=f"{name} {i + 1}")
        for tab in window["tabs"]:
            tab["tree"].update(physics=False, tiling_gap=8.0)
        pair = window["tabs"][0]["tree"]
        pair["tiling"] = True
        pair["tiles"] = {"axis": "h", "children": [{"pane": pair["windows"][0]["pane"], "weight": .375}, {"pane": pair["windows"][1]["pane"], "weight": .625}]}
    path = t.home / "fixture.json"
    path.write_text(json.dumps(data))
    return path


def show(t, name):
    """Open a session by its name."""
    target = sessions(t)[name]["id"]
    t.wait(lambda: any(s["id"] == target for s in t.state()["sessions"]), f"The window knows {name}", quiet=True)
    panel = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
    t.click(t.button(panel, f"session-shared://local-{target}"))
    t.wait(lambda: t.state()["workspace"] == target and t.state()["ready"], f"Session {name} opens", 20)
    t.settle()


def layout(t):
    """What the shown session is made of, whatever its ids."""
    state = t.state()
    title = lambda pane: state["metadata"][str(pane)]["pinned_title"]
    result = {}
    for index, tab in enumerate(t.order()):
        t.select_tab(index)
        t.wait(lambda: all(str(p) in t.state()["panes"] for p in t.tab_panes(tab)), "Its terminals are drawn", quiet=True)
        state = t.settle()
        for pane in t.tab_panes(tab):
            grid = state["panes"][str(pane)]
            result[title(pane)] = dict(tab=index, rect=[round(v) for v in t.rect(pane)], font=state["metadata"][str(pane)]["font_size"], grid=[grid["columns"], grid["rows"]])
    return result


def shells(t, cwd):
    """Every terminal of the shown session answers from its own shell and folder."""
    pids = {}
    for index, tab in enumerate(t.order()):
        t.select_tab(index)
        t.action("FitToAllPanes")
        t.settle()
        for pane in t.tab_panes(tab):
            state = t.state()
            t.click(f"terminal-surface-{pane}")
            t.wait(lambda: t.state()["pane"] == pane, "It has the focus", quiet=True)
            got, title = receipt(t), state["metadata"][str(pane)]["pinned_title"]
            grid = state["panes"][str(pane)]
            t.check((got["cwd"], got["parent"], got["size"]) == (str(cwd), t.pid(pane), [grid["columns"], grid["rows"]]), f"{title} answers from its folder, shell and grid")
            pids[title] = t.pid(pane)
    return pids


def saved(t, tag):
    folder = t.home / "state/graffitty/checkpoints" / tag.encode().hex()
    return sorted(folder.glob("checkpoint-*.json")) if folder.is_dir() else []


def play(t):
    cwd, node_cwd = t.home / "private cwd 한글 Ω", t.home / "node dir"
    cwd.mkdir()
    node_cwd.mkdir()
    t.say("Two sessions, of which one is shown")
    first = t.pid(t.state()["pane"])
    made = json.loads(outside(t, "checkpoint", "restore", "--checkpoint", str(fixture(t, cwd))))
    t.check(len(made["sessions"]) == 2 and set(sessions(t)) == {"main", "shown", "detached"}, "Both are there")
    t.check(t.state()["workspace"] == sessions(t)["main"]["id"] and len(t.windows()) == 1, "The window stays where it was")
    t.ask("resize", width=1180, height=760)
    t.settle()  # The panel's rows move with the window.
    show(t, "shown")
    os.kill(first, signal.SIGHUP)  # Only the six shells of the file are left.
    t.wait(lambda: set(sessions(t)) == {"shown", "detached"}, "The first shell's session ends with it")
    t.pane_env = None
    before = layout(t)
    t.check(len(before) == 3 and [before[f"shown {i}"]["font"] for i in (1, 2, 3)] == [14, 16, 18], f"Its titles and fonts are the file's ({before})")
    widths = [before[f"shown {i}"]["rect"][2] for i in (1, 2)]
    t.check(abs(widths[0] / sum(widths) - .375) < .01, f"Its split is 3 to 5 ({widths})")
    old = shells(t, cwd)
    t.select_tab(0)
    t.action("FitToMainView")
    t.settle()
    x, y, w, h = t.state()["area"]
    t.move((x + w / 2, y + h / 2))
    t.pinch(.7)
    t.pan(40, -30)
    view = t.settle()["view"]
    t.shot("before")

    t.say("Save, by the command line and by the menu")
    t.gft("checkpoint", "save", "--tag", "runtime")
    t.check(len(saved(t, "runtime")) == 1, "The command line writes one file")
    t.menu("Save checkpoint…")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The dialog opens", quiet=True)
    t.wait(lambda: t.has("checkpoint-pane-0"), "It asks first, and shows what it will save")
    t.shot("save-dialog")
    t.keys("enter")
    t.wait(lambda: saved(t, "manual"), "The menu writes another")
    t.wait(lambda: len(saved(t, "manual")) == 1, "Only one", quiet=True)
    t.wait(lambda: all(w["desktop"] for w in t.windows()), "The dialog closes", quiet=True)
    t.window = None
    t.shot("saved")
    runtime, desktop = (json.loads(saved(t, tag)[0].read_text()) for tag in ("runtime", "manual"))
    for name, data in (("command line", runtime), ("menu", desktop)):
        by_name = {w["session_name"]: w for w in data["windows"]}
        t.check(set(by_name) == {"shown", "detached"} and [len(by_name[n]["panes"]) for n in ("shown", "detached")] == [3, 3], f"The {name}'s file has both sessions, and their six shells")
    window = next(w for w in desktop["windows"] if w["session_name"] == "shown")
    (px, py, w, h) = next(w for w in t.windows() if w["desktop"])["bounds"]
    dpi = window["scale_factor"]  # Its place and size are in pixels.
    t.check(dpi == 2 and window["position"] == [round(px * dpi), round(py * dpi)] and window["size"] == [round(w * dpi), round(h * dpi)], f"The menu's file has the window's place and size ({window['position']}, {window['size']})")
    t.check(window["plugin"] == "flat-3d", f"And its world ({window['plugin']})")
    modes = [stat.S_IMODE(p.stat().st_mode) for p in (saved(t, "manual")[0], saved(t, "manual")[0].parent)]
    t.check(modes == [0o600, 0o700], f"Only this user can read it ({[oct(m) for m in modes]})")
    count = len(list((t.home / "state").rglob("checkpoint-*.json")))
    wrong = subprocess.run([str(GFT), "checkpoint", "save", "--tag", "wrong"], env={**t.pane_env, "GRAFFITTY_TOKEN": "0" * 64}, capture_output=True, text=True, timeout=20)
    t.check(wrong.returncode != 0 and not saved(t, "wrong") and len(list((t.home / "state").rglob("checkpoint-*.json"))) == count, f"With a wrong capability nothing is written ({wrong.stderr.strip()[:80]})")

    t.say("Stop the server")
    show(t, "detached")
    old.update(shells(t, cwd))
    before.update(layout(t))
    if t.recorder:  # None with --no-video.
        t.recorder.stop()
        t.recorder = None
    t.process.terminate()
    t.process.wait(10)
    t.log.close()
    outside(t, "server", "stop", "--kill-sessions")
    server = t.server
    t.wait(lambda: server.process.poll() is not None, "It ends")
    t.soon(lambda: not any(map(alive, old.values())), "All of the shells have ended")
    server.__exit__(None, None, None)

    t.say("A new server, with a shell of its own")
    script = t.home / "node.py"
    script.write_text("import json, os, sys\njson.dump(dict(args=sys.argv[2:], cwd=os.getcwd(), mode=os.environ['MODE'], "
                      "state=json.load(open(os.environ['GRAFFITTY_NODE_STATE']))), open(sys.argv[1], 'w'))\n")
    path, note = saved(t, "manual")[0], t.home / "node.json"
    data = json.loads(path.read_text())
    pane = next(p for w in data["windows"] for p in w["panes"] if p.get("title") == "shown 1")
    pane["node"] = {"command": ["/usr/bin/python3", str(script), str(note), "two words", "it's"], "cwd": str(node_cwd), "env": {"MODE": "judge"}, "state": {"cursor": 3}}
    path.write_text(json.dumps(data))
    t.server, t.pane_env = PrivateServer(t.env, t.home / "s2", "/bin/sh").__enter__(), None
    (t.home / "pane-env").unlink(missing_ok=True)
    t.launch()
    t.ask("resize", width=1180, height=760)  # Tiles fill the window, so compare in the same one.
    t.settle()
    own, home = t.state()["pane"], t.state()["workspace"]
    pid = t.pid(own)
    t.gft("session", "list")  # Its first use clears the terminal.
    t.run("echo OWN-$((40+2))", own, "OWN-42")
    made = json.loads(t.gft("checkpoint", "restore", "--checkpoint", str(path)))
    t.check(len(made["sessions"]) == 2, "Both sessions are restored")
    t.check(len(t.windows()) == 1 and t.state()["workspace"] == home and t.pid(own) == pid and "OWN-42" in t.text(own), "The window, its session, shell and text stay")
    show(t, "shown")
    t.shot("after")
    after = layout(t)
    t.wait(note.exists, "The saved node runs again", quiet=True)
    t.soon(lambda: json.loads(note.read_text() or "0") == {"args": ["two words", "it's"], "cwd": str(node_cwd), "mode": "judge", "state": {"cursor": 3}}, "The saved node ran again, with its arguments, folder, variable and state")
    new = shells(t, cwd)
    show(t, "detached")
    after.update(layout(t))
    new.update(shells(t, cwd))
    t.shot("after-detached")
    for title in sorted(before):
        t.check(after.get(title) == before[title], f"{title}: tab, place, font and grid are as before ({after.get(title)})")
    t.check(len(set(new.values())) == 6 and not set(new.values()) & set(old.values()), "They are six new shells")
    panel = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
    t.click(t.button(panel, f"session-shared://local-{home}"))
    t.wait(lambda: t.state()["workspace"] == home and t.state()["ready"], "The window's first session opens again", 20)
    t.settle()
    t.check(t.pid(own) == pid and alive(pid) and "OWN-42" in t.text(own), "Its shell and text went on through all of it")
    t.run("echo STILL-$((40+2))", own, "STILL-42")

    t.say("A window started from the checkpoint")
    note.unlink()
    window = next(w for w in data["windows"] if w["session_name"] == "shown")
    window["position"] = [v - 80 for v in window["position"]]  # To tell it from the usual place.
    data["windows"].sort(key=lambda w: w is not window)
    path.write_text(json.dumps(data))
    prepared = json.loads(t.gft("checkpoint", "restore", "--checkpoint", str(path), "--prepare-only"))["prepared"]
    with App(t, "window", session="", server=t, args=(f"--restore-checkpoint={prepared}",), client=SETUP["client"]) as app:
        now = app.settle()["view"]
        app.shot("window")
        t.check(abs(now["scale"] - view["scale"]) < .01 and all(abs(now[k] - view[k]) < 1.5 for k in "xy"), f"Its camera is the saved one ({now} for {view})")
        frame = next(w for w in app.windows() if w["desktop"])["bounds"]
        t.check([round(v * dpi) for v in frame] == [*window["position"], *window["size"]], f"So are its place and size ({frame})")
        got = layout(app)
        t.check(got == {title: before[title] for title in got} and len(got) == 3, f"And its three terminals ({got})")
        t.soon(note.exists, "The saved node runs here too")
        t.check(not set(shells(app, cwd).values()) & {*old.values(), *new.values()}, "They have new shells again")
    t.check(t.pid(own) == pid and alive(pid) and "OWN-42" in t.text(own), "The first window's shell still goes on")
