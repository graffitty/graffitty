"""Restoring a checkpoint runs an npm-installed agent in its own pane.
npm puts `pi`, `pi.cmd` and `pi.ps1` side by side, and the first is a Unix
script, which Windows would open in a window of its own.

GPUI only: it has no shared scenario.

Not covered: the real Pi; stand-ins print their arguments."""
from _windows import STILL, Pipe, server, shows

SETUP = {"client": STILL, "shell": None, "server_config": server("pwsh.exe")}


def play(t):
    first, pane = t.state()["workspace"], t.state()["pane"]
    folder = t.home / "npm tools"
    folder.mkdir()
    (folder / "pi").write_text("#!/bin/sh\necho 'WRONG: the Unix script ran'\n", newline="\n")
    (folder / "pi.cmd").write_text("@echo WRONG: the cmd file ran\n")
    (folder / "pi.ps1").write_text("Write-Output ('PI=' + $args.Count + ':' + ($args -join '|'))\n")

    t.say("Save a checkpoint of a pane with a node that npm installed")
    Pipe(t).ask(pane, "agent.event", {"kind": "custom", "event": "SessionStart", "pid": t.pid(pane), "transport": "inbox",
                                      "restore": {"command": [str(folder / "pi"), "--session", "a b"]}})
    t.gft("checkpoint", "save", "--tag", "manual")

    t.say("Restore it and open the restored session")
    t.menu("Checkpoints…")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The dialog opens", 20)
    t.wait(lambda: t.has("checkpoint-mode-restore"), "It has Save and Restore", quiet=True)
    t.click("checkpoint-mode-restore")
    t.wait(lambda: t.has("restore-checkpoint") and t.has("checkpoint-pane-0"), "It shows the checkpoint", 20)
    t.click("restore-checkpoint")
    t.wait(lambda: all(w["desktop"] for w in t.windows()), "The dialog closes", 30)
    t.window = None
    opened = lambda: next((e for e in t.elements() if e.path[-1].startswith("open-restored-")), None)
    t.click(t.wait(opened, "A notification says that it is restored", 30))
    t.wait(lambda: t.state()["workspace"] != first and t.state()["ready"], "The restored session opens here", 20)

    pane = t.state()["pane"]
    shows(t, "PI=2:--session|a b", "The pane shows the output of pi.ps1, with both arguments", pane)
    t.check("WRONG" not in t.text(pane, scrollback=True), "Neither other file ran")
    t.wait(lambda: t.text(pane).rstrip().endswith(">"), "A prompt follows")
    t.type("Write-Output ('USABLE=' + (6*7))", enter=True)
    shows(t, "USABLE=42", "PowerShell takes commands there", pane)
    t.shot("restored")
