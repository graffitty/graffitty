"""A restore keeps this window as it is, says when it is done and opens the
session here on request. Restoring the same checkpoint again asks first.
A Claude Code setup from an older Graffitty is updated only on request.

GPUI only: it has no shared scenario.

Not covered: checkpoints on other computers."""
import json

SETUP = {"client": '[effects]\nprofile = "off"\n'}
OLD = "gft internal agent-hook-integrate session-start --provider claude"


def live(t):
    return {s["id"]: s for s in json.loads(t.gft("session", "list", "--json"))}


def restore(t):
    """The dialog opens on the newest checkpoint, all of it checked."""
    t.menu("Checkpoints…")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The dialog opens", quiet=True)
    t.wait(lambda: t.has("checkpoint-mode-restore"), "It has Save and Restore", quiet=True)
    t.click("checkpoint-mode-restore")
    t.wait(lambda: t.has("restore-checkpoint") and t.has("checkpoint-pane-0"), "It shows the checkpoint", quiet=True)
    t.click("restore-checkpoint")


def closed(t):
    t.wait(lambda: all(w["desktop"] for w in t.windows()), "The dialog closes", 20, quiet=True)
    t.window = None


def answer(t, button):
    t.click(button)
    closed(t)


def asks(t):
    return t.has("open-checkpoint-session") and t.has("copy-checkpoint")


def play(t):
    t.say("Save this session as a checkpoint")
    first, pane = t.state()["workspace"], t.state()["pane"]
    pid = t.pid(pane)
    t.run("echo KEPT-$((40+2))", pane, "KEPT-42")
    t.gft("checkpoint", "save", "--tag", "manual")
    window = [w["id"] for w in t.windows()]

    t.say("Restore it")
    restore(t)
    closed(t)
    t.wait(lambda: len(live(t)) == 2, "A second session exists", 20)
    copy = next(id for id in live(t) if id != first)
    t.wait(lambda: any(e.path[-1].startswith("open-restored-") for e in t.elements()), "A notification says so", 10)
    t.shot("restored")
    t.check(t.state()["workspace"] == first and [w["id"] for w in t.windows()] == window, "This window still shows its session, and no other opened")

    t.say("Choose Open session")
    button = next(e for e in t.elements() if e.path[-1].startswith("open-restored-"))
    t.click(button)
    t.wait(lambda: t.state()["workspace"] == copy and t.state()["ready"], "The restored session opens here", 20)
    t.check([w["id"] for w in t.windows()] == window, "In the same window")
    t.check(t.pid(t.state()["pane"]) != pid, "It has a shell of its own")

    t.say("Restore the same checkpoint again")
    restore(t)
    t.wait(lambda: asks(t), "It asks whether to open the existing session", 10)
    t.shot("already-open")
    t.check(len(live(t)) == 2, "Nothing is restored yet")
    answer(t, "open-checkpoint-session")
    t.soon(lambda: t.state()["workspace"] == copy, "It shows the existing one")
    t.check(len(live(t)) == 2, "Still nothing is restored")
    restore(t)
    t.wait(lambda: asks(t), "It asks again", 10, quiet=True)
    answer(t, "copy-checkpoint")
    t.wait(lambda: len(live(t)) == 3, "Restore another copy makes a third", 20)

    t.say("Start with the hooks of an older Graffitty")
    t.gft("integrate", "agent", "claude", "--apply")
    settings = t.home / "home/.claude/settings.json"
    config = json.loads(settings.read_text())
    hook = config["hooks"]["SessionStart"][0]["hooks"][0]
    new, hook["command"] = hook["command"], OLD
    settings.write_text(json.dumps(config))
    before = settings.read_bytes()
    t.relaunch(video=True)
    button = t.wait(lambda: next((e for e in t.elements() if e.path[-1].startswith("update-hooks-")), None), "A notification offers to update them", 15)
    t.shot("old-hooks")
    t.check(settings.read_bytes() == before, "The file is unchanged until then")
    t.click(button)
    t.wait(lambda: json.loads(settings.read_text())["hooks"]["SessionStart"][0]["hooks"][0]["command"] == new, "Update writes the current hooks", 10)
    t.settle()
    t.shot("updated")
