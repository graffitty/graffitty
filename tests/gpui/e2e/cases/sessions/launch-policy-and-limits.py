"""Shell integration, history budgets and image limits of new shells.

The shared spec was written for Windows with PowerShell. This covers the shared
behaviour with zsh on macOS, not Windows."""
import hashlib

from _apps import alive
from _defaults import APPLIED, Defaults, quiet_zsh

CALM = 'cursor_blink = "off"\n[effects]\nprofile = "off"\n'
SETUP = {"client": "[terminal]\n" + CALM}
TIMEOUT = 400
BUDGET = "Scrollback byte budget (0–134217728)"  # The message names the field; the dialog adds the bounds.
RED, GREEN = (255, 0, 0), (0, 255, 0)
IMAGE = "\\033_Ga=T,f=32,s=1,v=1,i=4729,c=8,r=4,q=2;/wAA/w==\\033\\\\"


def dialog(t):
    """The dialog itself, in a short window: its ends stay in view."""
    for scale in (None, 1.5):
        t.say(f"Session Defaults in a short window{f', at scale {scale}' if scale else ''}")
        if scale:
            t.relaunch(client=f"[window]\nui_scale = {scale}\n[terminal]\n" + CALM)
        t.ask("resize", width=1000, height=520)
        t.settle()
        with Defaults(t) as form:
            top = t.find("session-field-0").bounds[1]
            for value in ("-1", "134217729", "1.5"):
                form.fill(scrollback=value)
                t.check(form.apply() == BUDGET, f"A budget of {value} is refused")
            t.settle()
            panel = t.find("editor-panel").visible
            # The message is between the title and the fields.
            message = (panel[0], panel[1] - 45, panel[2], 40)
            t.check(sum(t.pixels(t.capture(), message).convert("L").histogram()[140:]) > 100, "The reason is written above the fields")
            before = t.capture()
            for name in ("session-login", "session-field-0"):
                form.show(name)
                window = t.state()["size"]
                for button in ("submit-editor", "cancel-rename"):
                    x, y, w, h = t.find(button).bounds
                    t.check(t.find(button).visible == [x, y, w, h] and y + h <= window[1], f"{'Apply' if button == 'submit-editor' else 'Cancel'} is whole with the form at its {'end' if name == 'session-login' else 'start'}")
                t.check(t.changed(before, message, by=40) < .002, "The reason stays where it was")
                t.shot(f"short-{'scaled-' if scale else ''}{'end' if name == 'session-login' else 'start'}")
            form.show("session-login")
        with Defaults(t):
            t.settle()
            t.check(abs(t.find("session-field-0").bounds[1] - top) < 1 and t.find("session-field-0").shown, "Opened again, it starts at its top")
            t.check(t.state()["editor"]["message"] is None, "Without the old reason")
    t.relaunch(client=SETUP["client"], video=True)


def tab(t):
    old = t.state()["tab"]
    t.action("NewTab")
    t.wait(lambda: t.state()["tab"] != old and t.state()["ready"], "A new tab opens", quiet=True)
    t.settle()
    return t.state()["pane"]


def limits(t, pane):
    return t.state()["metadata"][str(pane)]["limits"]


def last_output(t, word):
    """What Copy Last Output takes, after a real command."""
    t.ask("clipboard", text="NOTHING")
    t.run(f"echo {word}-$((40+2))", expect=f"\n{word}-42")
    t.wait(lambda: t.text().rstrip().endswith("$"), "The next prompt is there", quiet=True)
    t.action("CopyLastOutput")


def red(t):
    surface = t.find(f"terminal-surface-{t.state()['pane']}").visible
    data = t.pixels(t.capture(), surface).getdata()
    close = lambda color: sum(max(abs(a - b) for a, b in zip(c, color)) < 60 for c in data)
    return close(RED), close(GREEN)


def image(t, name, reset=""):
    """Clear, write a green word and send a red image after it."""
    word = f"IMAGE_{name.upper()}"
    t.type(f"{reset}printf '\\033[2J\\033[H\\033[38;2;0;255;0mIMAGE_%s\\033[0m\\r\\n{IMAGE}\\n\\n\\n\\n' {name.upper()}", enter=True)
    t.wait(lambda: t.text().lstrip().startswith(word) and t.text().rstrip().endswith("$"), f"The shell writes {word}", quiet=True)
    t.settle()
    t.soon(lambda: red(t)[1] > 200, "The green word is there")
    return red(t)[0]


RESETS = {"zero": "", "whole-reset": "printf '\\033c'; ", "split-reset": "printf '\\033'; sleep .15; printf c; "}


def play(t):
    dialog(t)
    first = t.state()["pane"]
    pid, own = t.pid(first), limits(t, first)
    zsh = quiet_zsh(t)
    startup = hashlib.sha256((zsh / ".zshrc").read_bytes()).hexdigest()

    t.say("Shell integration")
    with Defaults(t) as form:
        form.fill(shell="/bin/zsh", environment=f"ZDOTDIR={zsh}", scrollback="16777216")
        form.press("Shell integration: enabled")
        t.check(form.apply() == APPLIED, "A 16 MiB budget and integration are applied")
    large = tab(t)
    last_output(t, "SEMANTIC")
    if not t.soon(lambda: t.ask("clipboard")["text"].strip() == "SEMANTIC-42", "Copy Last Output takes the command's output alone"):
        print("clipboard", repr(t.ask("clipboard")["text"]), "screen", repr(t.text()), flush=True)
    t.check(hashlib.sha256((zsh / ".zshrc").read_bytes()).hexdigest() == startup and [p.name for p in zsh.iterdir() if "history" not in p.name and "sessions" not in p.name] == [".zshrc"],
            "The shell's startup file is as it was")

    t.say("5000 lines in 16 MiB")
    lines = "for i in {0..4999}; do printf 'KEEP_%04d\\n' $i; done"
    t.run(lines, expect="KEEP_4999", seconds=30)
    t.wait(lambda: t.text().rstrip().endswith("$"), "They are written", quiet=True)
    kept = t.text(large, scrollback=True)
    t.check(all(f"KEEP_{i:04d}" in kept for i in range(5000)), "Every line is kept")
    t.check(limits(t, large)["scrollback_bytes"] == 16777216, "The pane has that budget")
    t.check(image(t, "large") > 1000, "It shows a red image")
    t.shot("image-allowed")
    kept = t.text(large, scrollback=True)

    t.say("The same in 64 bytes")
    with Defaults(t) as form:
        t.check(form.value("scrollback") == "16777216", "The dialog shows the budget in use")
        form.fill(scrollback="64")
        t.check(form.apply() == APPLIED, "64 bytes are applied")
    small = tab(t)
    t.run(lines, expect="KEEP_4999", seconds=30)
    t.wait(lambda: t.text().rstrip().endswith("$"), "They are written", quiet=True)
    rest = t.text(small, scrollback=True)
    t.check("KEEP_0000" not in rest and "KEEP_4990" in rest, f"Old lines are gone, recent ones stay ({rest.count('KEEP_')} left)")
    t.check(limits(t, small)["scrollback_bytes"] == 64, "The pane has that budget")

    t.say("No history, no images, no integration")
    with Defaults(t) as form:
        form.fill(scrollback="0", kitty_storage="0")
        form.press("Shell integration: disabled")
        t.check(form.apply() == APPLIED, "Zeros are applied")
        t.shot("zero-limits")
    zero = tab(t)
    last_output(t, "PLAIN")
    t.run("echo later-$((40+2))", expect="later-42")  # The window has taken the action.
    t.check(t.ask("clipboard")["text"] == "NOTHING", "Copy Last Output finds no output")
    t.run("for i in {0..249}; do printf 'ZERO_%03d\\n' $i; done", expect="ZERO_249")
    t.move(f"terminal-surface-{zero}")
    t.scroll(400)
    t.settle()
    pane = t.state()["panes"][str(zero)]
    t.check(pane["history"] == 0 and not pane["scroll"], f"Nothing is above the screen to scroll to ({pane['history']} rows)")
    t.check("ZERO_249" in t.text() and "ZERO_000" not in t.text(zero, scrollback=True), "The old lines are gone")
    for name, reset in RESETS.items():
        found = image(t, name, reset)
        t.check(found == 0, f"No red image after {name} ({found} pixels)")
        t.shot(f"image-{name}")
    got = limits(t, zero)
    t.check(got["scrollback_bytes"] == 0 and got["kitty_image_storage_mb"] == 0, "The pane has those limits")
    t.check(limits(t, first) == own and t.pid(first) == pid, "The first shell and its limits are as before")

    t.say("Start the app again; the server lives on")
    panes = (first, large, small, zero)
    before = {p: (t.pid(p), limits(t, p)) for p in panes}
    t.relaunch(video=True)
    t.wait(lambda: all(str(p) in t.state()["metadata"] for p in panes), "Every pane is back", quiet=True)
    t.check({p: (t.pid(p), limits(t, p)) for p in panes} == before and all(alive(b[0]) for b in before.values()), "The same shells, with the same limits")
    t.select_tab(1)
    t.wait(lambda: t.state()["pane"] == large and str(large) in t.state()["panes"], "The 16 MiB pane is shown", quiet=True)
    t.soon(lambda: t.text(large, scrollback=True) == kept, "Its history is exactly as it was")
    now = t.text(large, scrollback=True)
    t.say(f"{len(kept.splitlines())} lines before, {len(now.splitlines())} after")
    t.select_tab(3)
    t.wait(lambda: t.state()["pane"] == zero, "The pane without history is shown", quiet=True)
    t.soon(lambda: red(t)[0] == 0 and red(t)[1] > 200, "It still has the green word and no image")
    t.check(t.state()["panes"][str(zero)]["history"] == 0, "It still has no history")
    t.check(image(t, "again") == 0, "It still refuses images")
    t.run("echo alive-$((40+2))", expect="alive-42")
    t.shot("after-restart")
    with Defaults(t) as form:
        t.check(form.value("scrollback") == "", "The defaults were this run's only")
