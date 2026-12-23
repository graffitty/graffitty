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


def choices(t):
    """The dialog's rows."""
    return [e for e in t.elements() if e.path[-1].startswith("checkpoint-choice-")]


def restore(t):
    """The command line's row, which takes the newest checkpoint."""
    t.menu("Restore checkpoint")


def answer(t, index):
    """Choose a row of the checkpoint dialog, in this window or its own."""
    t.window = next((w["id"] for w in t.windows() if not w["desktop"]), None)
    t.click(f"checkpoint-choice-{index}")
    t.window = None


def asks(t):
    t.window = next((w["id"] for w in t.windows() if not w["desktop"]), None)
    try:
        return len(choices(t)) == 2
    finally:
        t.window = None


def play(t):
    t.say("Save this session as a checkpoint")
    first, pane = t.state()["workspace"], t.state()["pane"]
    pid = t.pid(pane)
    t.run("echo KEPT-$((40+2))", pane, "KEPT-42")
    t.gft("checkpoint", "save", "--tag", "manual")
    window = [w["id"] for w in t.windows()]

    t.say("Restore it")
    restore(t)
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
    answer(t, 0)
    t.soon(lambda: t.state()["workspace"] == copy, "It shows the existing one")
    t.check(len(live(t)) == 2, "Still nothing is restored")
    restore(t)
    t.wait(lambda: asks(t), "It asks again", 10, quiet=True)
    answer(t, 1)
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
