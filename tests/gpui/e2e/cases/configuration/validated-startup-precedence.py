"""Configuration files are checked, and layered, before the first terminal.

The shared spec was written for Windows. The rules are shared: this covers macOS, not
Windows. FPS limits are checked as the app reports them, not on the screen."""
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

from harness import APP, ROOT

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _apps import App, alive  # noqa: E402

LITERAL = "$(touch MUST_NOT_EXECUTE); café 한글"
AUTOMATIC = """[window]
max_fps = 73
[terminal]
font_size = 17
[tiling]
gap = 31.0
[effects]
profile = "off"
"""
SERVER = f"""[terminal]
shell = ["/bin/bash", "--noprofile", "--norc"]
login_shell = false
shell_integration = false
[terminal.font]
size = 23
[terminal.environment]
LITERAL = "{LITERAL}"
"""
INVALID = {
    "an unknown key": ("[terminal]\nnot_a_setting = true\n", "not_a_setting"),
    "a value out of range": ("[terminal]\nfont_size = -1\n", "font_size"),
    "a value of the wrong type": ('[terminal]\nfont_size = "huge"\n', "font_size"),
    "a missing font file": ('[terminal]\nfont_regular_path = "missing.ttf"\n', "missing.ttf"),
    "a wrong color": ('[terminal]\nforeground = "not-a-color"\n', "color"),
    "a wrong frame rate": ("[window]\nmax_fps = -1\n", "max_fps"),
    "wrong syntax": ("[terminal\nfont_size = 20\n", "line 1"),
    "a capability": ("[terminal]\nclipboard_primary_supported = true\n", "clipboard_primary_supported"),
    "an unknown action": ('[bindings]\nnew_tab = "Ctrl+T"\n', "new_tab"),
    "one key for two actions": ('[bindings]\nNewTab = "Ctrl+Alt+T"\nShowAllTabs = "Ctrl+Alt+T"\n', "ShowAllTabs"),
}
SETUP = {"client": AUTOMATIC}


def play(t):
    folder = t.home / "settings"
    folder.mkdir()
    # A server that must never start: these runs end before they need one.
    owner = t.home / "never/server.json"
    env = {**t.env, "GRAFFITTY_SERVER_DESCRIPTOR": str(owner)}
    sources = [t.home / "config/graffitty/client.toml"]

    def write(name, text):
        path = folder / name
        path.write_text(text)
        sources.append(path)
        return path

    def hashes():
        return {path: hashlib.sha256(path.read_bytes()).hexdigest() for path in sources}

    def run(*args):
        """Its exit code, report and complaint. The test socket keeps the app
        windowless, should it start after all."""
        before = hashes()
        done = subprocess.run([str(APP), f"--e2e-socket={t.home / 'unused.sock'}", *args], env=env, cwd=t.home / "home",
                              capture_output=True, text=True, timeout=30)
        t.need(hashes() == before, "It leaves the files as they are")
        report = next((json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")), None)
        return done.returncode, report, done.stderr.strip()

    t.say("The automatic file, then two more")
    first = write("first.toml", "[window]\ninactive_max_fps = 19\n[terminal]\nfont_size = 21\n")
    second = write("second.toml", "[terminal]\nfont_size = 23\n")
    layers = (f"--config={first}", f"--config={second}")
    code, got, said = run("--check-config", *layers)
    t.need(code == 0 and got, f"They are valid ({said or code})")
    t.check((got["font_size"], got["max_fps"], got["inactive_max_fps"]) == (23, 73, 19), f"The last file wins, and keys it lacks remain ({got})")
    code, got, said = run("--check-config", "--no-config", *layers)
    t.check(code == 0 and (got["font_size"], got["max_fps"], got["inactive_max_fps"]) == (23, 120, 19), f"--no-config leaves out the automatic file alone ({got})")

    t.say("A path beside its file")
    font = folder / "relative.ttf"
    shutil.copyfile(next((ROOT / "frontends").rglob("*.ttf")), font)
    sources.append(font)
    relative = write("relative.toml", '[terminal]\nfont_regular_path = "relative.ttf"\n')
    code, got, said = run("--check-config", "--no-config", f"--config={relative}")
    t.check(code == 0 and Path(got["font_paths"][0]).samefile(font), f"A relative font is looked for beside its file ({said or 'found'})")

    t.say("Files that are wrong")
    for i, (what, (text, word)) in enumerate(INVALID.items()):
        path = write(f"invalid-{i}.toml", text)
        code, got, said = run("--check-config", "--no-config", f"--config={path}")
        t.check(code == 2 and got is None and word.lower() in said.lower(), f"{what[0].upper()}{what[1:]} is refused: {said.splitlines()[0].replace(str(t.home), '') if said else 'nothing said'} ({code})")
    code, _, said = run("--no-config", f"--config={folder / 'invalid-0.toml'}")
    t.check(code == 2 and "not_a_setting" in said, f"An ordinary launch refuses it too ({code}, {'with the reason' if said else 'nothing said'})")
    t.check(not owner.parent.exists() or not list(owner.parent.iterdir()), "No server was started")

    t.say("A key taken away")
    unbound = write("unbound.toml", "[bindings]\nNewTab = []\n")
    code, got, said = run("--check-config", f"--config={unbound}")
    t.check(code == 0, f"An action may have no key ({said or 'valid'})")

    t.say("Start with all of it")
    start = t.home / "configured cwd"
    start.mkdir()
    before = hashes()
    with App(t, "configured", client=AUTOMATIC, server_config=SERVER, shell=None, cwd=start, args=(*layers, f"--config={unbound}")) as app:
        own = [app.home / "config/graffitty" / name for name in ("client.toml", "server.toml")]
        kept = [path.read_bytes() for path in own]
        pane, tab = app.state()["pane"], app.state()["tab"]
        pid = app.pid(pane)
        receipt = app.home / "receipt.json"

        def shell(pane):
            """What a child of the pane's shell finds."""
            receipt.unlink(missing_ok=True)
            app.type(f"""/usr/bin/python3 -c 'import json,os,sys; open(sys.argv[1],"w").write(json.dumps([os.getcwd(),os.environ["LITERAL"],os.getppid()]))' {receipt}""", enter=True)
            app.wait(lambda: receipt.exists() and receipt.read_text().endswith("]"), "The shell answers", quiet=True)
            return json.loads(receipt.read_text())

        cwd, literal, parent = shell(pane)
        app.check(Path(cwd) == start, "The first shell starts in the launch's folder")
        app.check(literal == LITERAL, f"The configured variable is literal ({literal!r})")
        app.check(not list(start.iterdir()) and not (app.home / "home/MUST_NOT_EXECUTE").exists(), "Nothing in it was run")
        app.check(parent == pid, "It is the pane's own process")
        size = lambda pane: app.state()["metadata"][str(pane)]["font_size"]
        app.check(size(pane) == 23, f"Its font is the server's ({size(pane)})")
        gap = lambda tab: app.tab_layout(tab)["gap"]
        beside = app.split(pane)
        app.check(gap(tab) == 31, f"A split has the configured gap ({gap(tab)})")
        a, b = (app.rect(p) for p in (pane, beside))
        app.check(abs(b[0] - (a[0] + a[2]) - 31) < 1.5, f"The panes are that far apart ({b[0] - a[0] - a[2]:.1f} points)")
        app.check(size(beside) == 23 and app.pid(beside) not in (pid, None) and alive(pid), "The new pane has the font and its own shell")
        app.check(shell(beside)[1] == LITERAL, "It has the variable too")
        app.shot("configured-startup")
        rest = json.dumps(app.tab_layout(tab), sort_keys=True)

        app.keys("cmd+t")
        app.run("echo after-$((40+2))", beside, "after-42")  # The window has taken the key.
        app.check(len(app.titles()) == 1, "The key taken away opens no tab")
        app.action("NewTab")
        app.wait(lambda: app.state()["tab"] != tab and app.state()["ready"], "A new tab opens")
        now = app.state()
        app.check(gap(now["tab"]) == 31 and size(now["pane"]) == 23, "It has the configured gap and font")
        app.check(json.dumps(app.tab_layout(tab), sort_keys=True) == rest and app.pid(pane) == pid, "The first tab and its shell are as before")
        app.check([path.read_bytes() for path in own] == kept, "Its own files are as they were")
    t.check(hashes() == before, "Every file is as it was")
