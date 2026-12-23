"""Starting the app is enough to get a terminal: no address, password or Connect.
Every way to close the last pane is in sessions/last-session-shutdown."""
import atexit
import shutil
import sys
import tempfile
from pathlib import Path

from PIL import ImageChops, ImageStat

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _apps import App, alive, sessions  # noqa: E402

# The configured shell writes a line each time it starts. It must exist before
# the server does, so it has a folder of its own.
SHELL = Path(tempfile.mkdtemp(prefix="gft-shell-", dir="/tmp")).resolve()
atexit.register(shutil.rmtree, SHELL, True)
(SHELL / "shell").write_text('#!/bin/sh\necho start >> "${0%/*}/$LOCAL_STARTUP_CASE"\nexec /bin/sh "$@"\n')
(SHELL / "shell").chmod(0o700)
SERVER = """[terminal]
login_shell = false
shell_integration = false
shell = ["%s/shell"]
[terminal.environment]
LOCAL_STARTUP_TEST_ENV = "configured-value"
LOCAL_STARTUP_CASE = "%s"
"""
STILL = ["sparks", "cursor_trail", "lighting", "pane_zoom", "sheet.ripple", "sheet.splash", "sheet.curvature",
         "camera.zoom", "camera.drift", "camera.shake"]
SETUP = {"shell": None, "server_config": SERVER % (SHELL, "typing")}
OUTLINE = 142, 202, 255


def starts(shell):
    log = SHELL / shell
    return len(log.read_text().splitlines()) if log.exists() else 0


def says(t, *lines):
    """What the shell prints, long lines joined again."""
    t.soon(lambda: all(line in t.text(scrollback=True).replace("\n", "") for line in lines), f"The shell prints {' and '.join(lines)}", 5)


def startup(t, name, folder):
    """Every kind of launch, expected to start its shells in `folder`."""
    pane, shell = t.state()["pane"], t.pid(t.state()["pane"])
    calm = lambda: t.check(not t.dialogs and len(t.windows()) == 1, "It showed one window and no connection form")
    calm()
    t.check(len(t.state()["metadata"]) == 1 and alive(shell), "An empty session gets one terminal")
    t.type("printf 'AUTO_%s\\n' READY; printf 'CWD=%s\\nENV=%s\\n' \"$PWD\" \"$LOCAL_STARTUP_TEST_ENV\"", enter=True)
    says(t, "AUTO_READY", f"CWD={folder}", "ENV=configured-value")
    t.shot("started")
    home = t.state()["workspace"]

    t.say("Start again, attached to that session")
    t.again("--workspace=main", "--attach-session")
    calm()
    t.check(t.state()["workspace"] == home and list(t.state()["metadata"]) == [str(pane)] and t.pid(pane) == shell, "It shows the same terminal, and no other")
    says(t, "AUTO_READY")
    seen = [home]
    for turn in ("Start with --new-session", "And once more"):
        t.say(turn)
        t.again("", "--new-session", *t.args)
        calm()
        now = t.state()
        t.check(now["workspace"] not in seen and len(now["metadata"]) == 1 and now["pane"] != pane, f"It is a new session with one pane ({now['workspace']})")
        seen.append(now["workspace"])
        t.type("printf 'FRESH_%s\\n' \"$PWD\"", enter=True)
        says(t, f"FRESH_{folder}")
    t.say("Start with no arguments")
    t.again()
    calm()
    t.check(t.state()["workspace"] == seen[-1] and len(t.state()["metadata"]) == 1, "It returns to the session shown last")
    t.check(len(sessions(t)) == 3 and alive(shell), "The other sessions live on")
    t.check(starts(name) == 3, f"The configured shell started once for each new session ({starts(name)} times)")


def play(t):
    pane = t.state()["pane"]
    border = lambda: t.outlined(t.capture(), t.state()["area"], OUTLINE)

    t.say("Main View's outline shows only away from Main View")
    x, y, w, h = t.state()["area"]
    t.check(border() < .1, "It is hidden after startup")
    t.move((x + w / 2, y + h / 2))
    t.pinch(.6)
    t.settle()
    t.soon(lambda: border() > .8, "Zooming out shows it")
    t.shot("zoomed-out")
    t.action("FitToMainView")
    t.soon(lambda: border() < .1, "Back in Main View, it is hidden")
    t.settle()
    t.pan(100, 0, (x + w / 2, y + h / 2))
    t.settle()
    left = lambda: t.pixels(t.capture(), (x + 90, y + 100, 24, h - 200)).getdata()
    t.soon(lambda: sum(max(abs(a - b) for a, b in zip(c, OUTLINE)) < 30 for c in left()) > h - 250, "Panning without a zoom shows it too")
    t.action("FitToMainView")
    t.soon(lambda: border() < .1, "It is hidden again")
    t.settle()

    t.say("Resize the window: the text gets more rows or columns, not another size")
    cell = lambda: t.find(f"terminal-surface-{pane}").bounds[3] / t.state()["panes"][str(pane)]["rows"]
    before, grids = cell(), []
    for step in range(8):  # Faster than the server answers.
        t.ask("resize", width=850 + step * 35, height=1000 - step * 40)
    for width, height in ((800, 1000), (1400, 700), (1280, 800)):
        t.ask("resize", width=width, height=height)
        t.wait(lambda: t.state()["size"] == [width, height], f"The window is {width} x {height}", quiet=True)
        now = t.settle()
        area, tile = now["area"], now["rects"][f"t{pane}"]
        saved = now["layout"]["layout"]["tabs"][str(now["tab"])].get("area")
        t.check(all(abs(a - b) <= 20 for a, b in zip(tile, area)), f"{width} x {height}: the pane fills the main area ({[round(n) for n in tile]} of {[round(n) for n in area]})")
        t.check(saved is None or all(abs(a - b) < 1 for a, b in zip(saved, area)), "The server keeps that area")
        t.check(now["view"]["scale"] == 1 and abs(cell() - before) < .5, f"The text keeps its size ({cell():.1f} pt rows)")
        grid = now["panes"][str(pane)]
        grids.append((grid["columns"], grid["rows"]))
        t.type("clear; stty size", enter=True)
        t.soon(lambda: f"{grid['rows']} {grid['columns']}" in t.text(pane), f"The shell knows its {grid['columns']} x {grid['rows']} cells")
        t.shot(f"window-{width}x{height}")
    t.check(grids[0][1] > grids[1][1] and grids[0][0] < grids[1][0], "The tall window has more rows, the wide one more columns")

    pictures = {}
    # Flat 2D has no typing camera, so this is Flat 3D. The blur is by depth: only a tilted sheet has some.
    for name, off in (("tilt", [*STILL, "camera.dof"]), ("blur", STILL)):
        t.say("Type with the camera's tilt alone" if name == "tilt" else "Type with tilt and depth of field")
        t.relaunch(client=f"[terminal]\ncursor_blink = \"off\"\n[world]\npath = \"flat-3d\"\n[effects]\nprofile = \"exaggerated\"\ndisabled = {off}\n".replace("'", '"'), video=True)
        rest = t.state()["wall"]["grid"]
        t.type("clear; i=0; while [ $i -lt 16 ]; do echo \"DEPTH $i $(printf %090d $i)\"; i=$((i+1)); done", enter=True)
        t.wait(lambda: "DEPTH 15" in t.text(pane), "Sixteen lines of text are on screen", quiet=True)
        surface = t.find(f"terminal-surface-{pane}").bounds
        rows = surface[0] + surface[2] * .45, surface[1] + 3 * before, surface[2] * .3, 9 * before  # Far from the caret.
        for letter in "printf TYPING_CAMERA":
            t.type(letter)
        t.wait(lambda: "printf TYPING_CAMERA" in t.text(pane), "What is typed reaches the shell", quiet=True)
        turned = lambda: max(max(abs(a - b) for a, b in zip(p, q)) for old, new in zip(rest, t.state()["wall"]["grid"]) for p, q in zip(old, new))
        t.soon(lambda: turned() > 20, "The view tilts while typing")
        typing = t.shot(f"typing-{name}")
        pictures[name] = t.pixels(typing, rows).convert("L")
        t.keys("ctrl+u")
    def sharp(picture):
        return ImageStat.Stat(ImageChops.difference(picture, ImageChops.offset(picture, 1, 0))).mean[0]
    t.check(sharp(pictures["blur"]) < sharp(pictures["tilt"]) * .9, f"The depth of field blurs the text ({sharp(pictures['blur']):.2f} against {sharp(pictures['tilt']):.2f})")

    for name in ("launched", "configured"):
        folder, other = SHELL / f"{name} folder", SHELL / "elsewhere"
        for path in (folder, other):
            path.mkdir(exist_ok=True)
        t.say(f"Start in {'the folder it is launched from' if name == 'launched' else 'the folder --cwd names'}")
        options = dict(cwd=folder) if name == "launched" else dict(cwd=other, args=(f"--cwd={folder}",))
        with App(t, name, shell=None, server_config=SERVER % (SHELL, name), client='[terminal.background]\nalpha = 0.85\n', **options) as app:
            alpha = app.capture(draw=True).getpixel(tuple(int(n * 2 * .8) for n in app.state()["size"]))[3]
            # The pane's glass lies over the world's: .85 + .85 * (1 - .85).
            app.check(abs(alpha / 255 - .9775) < .01, f"The pane has the configured glass over the world ({alpha / 255:.3f} opaque)")
            startup(app, name, folder)
