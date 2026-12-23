"""Close every pane of one session while another window shows a second one.
The second session keeps its shell, its view and its keyboard.

GPUI only: it has no shared scenario."""
from _windows import STILL, server, shows

SETUP = {"client": STILL, "shell": None, "server_config": server("pwsh.exe")}


def play(t):
    desks = lambda: [w["id"] for w in t.windows() if w["desktop"]]
    a = desks()[0]
    first = t.state()["pane"]
    ready = lambda name, pane: (t.type(f"Write-Output ('{name}_' + 'READY')", enter=True), shows(t, f"{name}_READY", f"PowerShell runs in {name}", pane))

    t.say("Session B gets a window of its own")
    t.action("NewWindow")
    t.wait(lambda: len(desks()) == 2, "Another window opens")
    b = next(w for w in desks() if w != a)
    t.window = b
    t.wait(lambda: t.state()["ready"], "It has a terminal", 30, quiet=True)
    t.settle()
    kept = t.state()
    shell = t.pid(kept["pane"])
    ready("B", kept["pane"])
    kept = t.settle()

    t.say("Session A has two panes and another tab")
    t.window = a
    t.ask("activate")
    ready("A1", first)
    second = t.split(first)
    ready("A2", second)
    t.action("NewTab")
    t.wait(lambda: len(t.order()) == 2 and t.state()["ready"], "A second tab opens", 20)
    third = t.state()["pane"]
    ready("A3", third)
    t.shot("session-a")

    t.say("Exit its shells, one after another")
    for left in (2, 1, 0):
        t.type("exit", enter=True)
        if left:
            t.wait(lambda: len(t.state()["metadata"]) == left, f"One pane closes, {left} left", 20)
            t.wait(lambda: t.state()["ready"], "Another pane has the keyboard", quiet=True)
            t.settle()
    t.wait(lambda: desks() == [b], "Session A's window closes with its last shell", 20)

    t.say("Session B goes on")
    t.window = b
    t.ask("activate")
    now = t.settle()
    t.check(now["workspace"] == kept["workspace"] and now["pane"] == kept["pane"], "The window shows the same session and pane")
    t.check(now["view"] == kept["view"], "Its view did not move")
    t.check(t.pid(now["pane"]) == shell, "Its shell is the same")
    t.check("B_READY" in t.text(now["pane"], scrollback=True), "Its earlier output is still there")
    t.type("Write-Output ('SURVIVOR=' + (6*7))", enter=True)
    shows(t, "SURVIVOR=42", "It takes typing", now["pane"])
    t.shot("session-b")
