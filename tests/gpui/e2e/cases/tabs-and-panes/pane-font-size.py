import json
import subprocess
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "sessions"))
from _apps import end_video, outside

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    a = t.state()["pane"]
    data = lambda p: t.state()["metadata"][str(p)]
    font = lambda p: data(p)["font_size"]
    grid = lambda p: [t.state()["panes"][str(p)][k] for k in ("columns", "rows")]
    default = font(a)
    expected, pids = {}, {}

    def remember(pane, size):
        expected[pane], pids[pane] = size, t.pid(pane)

    def verify(when):
        now = {p: font(p) for p in expected}
        t.check(now == expected, f"{when}: every pane has its own size ({now}, expected {expected})")
        t.check(all(t.pid(p) == pid for p, pid in pids.items()), f"{when}: every shell is the same process")

    def change(pane, keys):
        if t.state()["pane"] != pane:
            t.click(t.find(f"pane-header-{pane}").at(.4))
        # The keys change the terminal under the pointer.
        t.move(t.find(f"terminal-surface-{pane}"))
        t.wait(lambda: t.state()["pane"] == pane, "The pane has the keyboard", quiet=True)
        before, columns = font(pane), grid(pane)
        t.keys(keys)
        ok = {"cmd+=": lambda: font(pane) > before, "cmd+-": lambda: font(pane) < before, "cmd+0": lambda: font(pane) == default}[keys]
        t.soon(ok, f"{keys} makes the text {({'=': 'larger', '-': 'smaller', '0': 'the default size'})[keys[-1]]}")
        t.settle()
        if font(pane) != before:
            t.check((grid(pane)[0] < columns[0]) == (font(pane) > before), "Its columns follow")
        expected[pane] = font(pane)

    b = t.split(a)
    remember(a, default)
    remember(b, default)
    verify("At first")
    t.say("Only the focused pane's text changes")
    columns = grid(b)
    change(a, "cmd+=")
    change(a, "cmd+=")
    verify("After two increases")
    t.check(grid(b) == columns, "The other pane keeps its columns and rows")
    change(b, "cmd+-")
    verify("After a decrease in the other pane")
    t.shot("sizes")

    t.say("New panes use the size chosen last, not the focused pane's")
    c = t.split(a, "split_down")
    remember(c, expected[b])
    verify("After splitting the larger pane")
    change(c, "cmd+=")
    change(c, "cmd+=")
    t.open_tabs(2)
    d = t.state()["pane"]
    remember(d, expected[c])
    verify("In a new tab")
    t.select_tab(0)
    verify("Back in the first tab")
    t.set_tiling(False)
    t.settle()
    verify("Floating")
    t.set_tiling(True)
    t.settle()

    t.say("Reset changes one pane, and is the size chosen last")
    change(a, "cmd+0")
    verify("After a reset")
    t.select_tab(1)
    e = t.split(d)
    remember(e, default)
    verify("A pane opened after the reset")
    t.select_tab(0)
    change(b, "cmd+-")
    verify("After another decrease")

    t.say("A checkpoint keeps each pane's size")
    t.gft("checkpoint", "save", "--tag", "fonts")
    saved = checkpoint_sizes(t)
    t.check(all(saved.get(p) == size for p, size in expected.items()), f"The checkpoint has every size ({saved})")

    t.say("A new window uses the size chosen last")
    t.keys("cmd+n")
    t.wait(lambda: len(t.windows()) == 2, "A window opens")
    has_first = lambda w: str(a) in t.link.ask("state", window=w)["metadata"]
    main, new = sorted((w["id"] for w in t.windows()), key=has_first, reverse=True)
    t.window = new
    t.wait(lambda: t.state()["ready"], "It is ready", 20, quiet=True)
    t.settle()
    fresh = t.state()["pane"]
    t.check(font(fresh) == expected[b], f"Its pane has the last size ({font(fresh)}, expected {expected[b]})")
    t.window = main
    verify("With a second window")

    t.say("The server restarts, and still knows the size chosen last")
    running = lambda: json.loads(t.server.descriptor.read_text())["pid"]
    server = running()
    t.gft("server", "restart")
    t.wait(lambda: t.server.descriptor.exists() and running() != server and t.state()["ready"], "A new server takes over", 40)
    t.settle()
    verify("After the restart")
    t.open_tabs(3)
    after = t.state()["pane"]
    t.check(font(after) == expected[b], f"A new tab has the last size ({font(after)}, expected {expected[b]})")

    t.say("The server stops with every terminal, and a new one still knows that size")
    last = expected[b]
    end_video(t)
    t.process.terminate()
    t.process.wait(10)
    t.log.close()
    outside(t, "server", "stop", "--kill-sessions")
    t.wait(lambda: not t.server.descriptor.exists(), "The server ends", 20)
    start_server(t.server)
    t.pane_env = None
    (t.home / "pane-env").unlink(missing_ok=True)
    t.launch()
    first = t.state()["pane"]
    t.check(font(first) == last, f"Its first terminal has the last size ({font(first)}, expected {last})")


def start_server(server):
    """The same command again, for the same state folder."""
    server.process.wait(10)
    server.process = subprocess.Popen(server.process.args, env=server.env, stdin=subprocess.DEVNULL, stdout=server.log, stderr=subprocess.STDOUT)


def checkpoint_sizes(t):
    """Every pane and font size in the newest checkpoint file."""
    sizes = {}
    def walk(value):
        if isinstance(value, list):
            for item in value:
                walk(item)
        elif isinstance(value, dict):
            if "font_size" in value and "id" in value:
                sizes[int(str(value["id"]).lstrip("%tc"))] = value["font_size"]
            for item in value.values():
                walk(item)
    files = sorted((t.home / "state").rglob("*.json"), key=lambda f: f.stat().st_mtime)
    for file in files:
        if "checkpoint" in str(file):
            walk(json.loads(file.read_text()))
    return sizes
