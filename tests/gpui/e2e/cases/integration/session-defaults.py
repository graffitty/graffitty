"""Session Defaults: how new shells start, and what running ones keep.

The shared spec was written for Windows. This covers the shared behaviour on macOS, not Windows."""
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _apps import App, alive  # noqa: E402
from _defaults import APPLIED, Defaults, quiet_zsh, receipt  # noqa: E402

CALM = '[effects]\nprofile = "off"\n'
LITERAL = "$(touch MUST_NOT_RUN); café 한글"
SETUP = {"client": CALM}


def new_shell(t, action):
    old = t.state()["pane"]
    t.action(action)
    t.wait(lambda: t.state()["pane"] not in (old, None) and t.state()["ready"], f"A {'tab' if action == 'NewTab' else 'split'} opens", quiet=True)
    t.settle()
    return t.state()["pane"], receipt(t)


def cut(t, field):
    """Whether letters touch the bottom edge of a field."""
    x, y, w, h = field.visible
    edge = t.pixels(t.capture(), (x + 6, y + h - 1.5, w - 20, 1)).convert("L")
    return sum(edge.histogram()[110:]) > 0


def defaults(t):
    folder = {name: t.home / name for name in ("source directory", "configured directory", "split directory")}
    for path in folder.values():
        path.mkdir()
    source, configured, moved = folder.values()
    first = t.state()["pane"]
    pid = t.pid(first)
    t.say("A shell from before")
    t.check(receipt(t)["cwd"] == str(t.home / "home"), "The first shell is in the folder the app started in")
    old = receipt(t, f'cd "{source}"; export LITERAL=ORIGINAL; ')
    t.check((old["cwd"], old["env"]["LITERAL"], old["parent"]) == (str(source), "ORIGINAL", pid), "It moves to another, with a variable of its own")

    t.say("Defaults that are wrong")
    with Defaults(t) as dialog:
        t.check(dialog.value("shell") == "" and dialog.value("directory") == "", "Nothing is set yet")
        dialog.fill(shell=str(t.home / "missing-shell"))
        t.check("does not exist" in dialog.apply(), "A missing shell is refused")
        dialog.fill(shell="/bin/zsh", directory=str(t.home / "missing directory"))
        t.check("existing absolute" in dialog.apply(), "A missing folder is refused")
        dialog.fill(directory=str(configured), environment="GRAFFITTY_SESSION=forbidden")
        t.check("managed by the session server" in dialog.apply(), "A variable of Graffitty's own is refused")
        t.settle()
        t.shot("refused")
    with Defaults(t) as dialog:
        t.check([dialog.value(n) for n in ("shell", "directory", "environment")] == ["", "", ""], "None of it was kept")
    t.check(t.tab_panes() == [first] and t.pid(first) == pid, "The only shell is the first one")

    t.say("Defaults that are right")
    zsh = f"ZDOTDIR={quiet_zsh(t)}"
    with Defaults(t) as dialog:
        dialog.fill(shell="/bin/zsh", directory=str(configured), environment=f"{zsh}\nLITERAL={LITERAL}")
        dialog.press("session-login")
        t.check(dialog.apply() == APPLIED, "They are applied to future sessions")
        dialog.show("session-field-0")
        for name, element in (("shell", "session-field-0"), ("folder", "session-field-2")):
            t.check(not cut(t, dialog.show(element)), f"The {name}'s text is whole, not cut at the field's edge")
        t.shot("session-defaults-dialog")
        dialog.show("session-login")
        t.shot("session-defaults-end")
    tab, got = new_shell(t, "NewTab")
    t.check(got["parent"] == t.pid(tab) != pid, "A new tab has a shell of its own")
    t.check(got["env"]["ZSH"] and not old["env"]["ZSH"], "It is the chosen shell")
    t.check(got["cwd"] == str(source), "It is where the shell before it is, not in the configured folder")
    t.check(got["env"]["LITERAL"] == LITERAL, f"Its variable is literal ({got['env']['LITERAL']!r})")
    t.check(not list(t.home.rglob("MUST_NOT_RUN")), "Nothing in it was run")
    t.check(got["env"]["LOGIN"] == "on", "It is a login shell")
    t.shot("new-tab")

    t.say("Other defaults, then a split")
    with Defaults(t) as dialog:
        t.check(LITERAL in dialog.value("environment") and dialog.value("shell") == "/bin/zsh", "The dialog shows what was applied")
        dialog.fill(environment=f"{zsh}\nLITERAL=SPLIT")
        dialog.press("session-login")
        t.check(dialog.apply() == APPLIED, "They are applied")
        dialog.fill(environment=f"{zsh}\nLITERAL=CANCELLED")
    split, got = new_shell(t, "NewPaneRight")
    t.check((got["cwd"], got["env"]["LITERAL"], got["env"]["LOGIN"]) == (str(source), "SPLIT", "off"),
            f"The split has them, without the edit that was cancelled ({got['env']['LITERAL']}, login {got['env']['LOGIN']})")
    receipt(t, f'cd "{moved}"; ')
    last, got = new_shell(t, "NewPaneBelow")
    t.check(got["cwd"] == str(moved), "A split of that split follows it to another folder")
    t.shot("splits")

    t.say("The first shell")
    t.select_tab(0)
    now = receipt(t)
    t.check((now["cwd"], now["env"]["LITERAL"], now["parent"]) == (str(source), "ORIGINAL", pid), "Its folder, variable and process are as before")
    t.check(all(alive(t.pid(p)) for p in (first, tab, split, last)), "Every shell goes on")


def fallback(t):
    t.say("Folders that are gone")
    launch, home = t.home / "launch directory", t.home / "home"
    launch.mkdir()
    with App(t, "fallback", client=CALM, cwd=launch) as app:
        first, home = app.state()["pane"], app.home / "home"
        app.check(receipt(app)["cwd"] == str(launch), "The first shell is in the launch folder")

        def gone(name):
            """Move the shell to a folder, and delete that."""
            path = app.home / name
            path.mkdir()
            receipt(app, f'cd "{path}"; ')
            shutil.rmtree(path)

        gone("gone 1")
        made = []
        for action in ("NewPaneRight", "NewTab"):
            app.select_tab(0)
            app.click(f"terminal-surface-{first}")
            app.wait(lambda: app.state()["pane"] == first, "The first shell has the focus", quiet=True)
            pane, got = new_shell(app, action)
            made.append(pane)
            app.check(got["cwd"] == str(launch), f"From a deleted folder, a {'tab' if action == 'NewTab' else 'split'} opens in the launch folder ({Path(got['cwd']).name})")
        gone("gone 2")
        _, got = new_shell(app, "NewPaneRight")
        app.check(got["cwd"] == str(launch), "So does a split of that new tab, from another deleted folder")
        gone("gone 3")
        shutil.rmtree(launch)
        for action in ("NewPaneBelow", "NewTab"):
            pane, got = new_shell(app, action)
            app.check(got["cwd"] == str(home), f"With the launch folder gone too, a {'tab' if action == 'NewTab' else 'split'} opens in the home folder ({Path(got['cwd']).name})")
            gone(f"gone {action}")
        app.check(alive(app.pid(first)), "The first shell goes on")
        app.shot("home")


def play(t):
    defaults(t)
    fallback(t)
