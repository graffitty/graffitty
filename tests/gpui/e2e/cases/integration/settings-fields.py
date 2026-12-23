"""Settings forms with the keyboard: Tab visits every field and keeps what was
typed, and a value that cannot be drawn is refused."""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    editor = lambda: t.state()["editor"] or {}

    for title in ("Session Defaults…", "Effects…"):
        t.say(title)
        t.menu(title)
        t.wait(lambda: t.has("editor-panel") and editor(), f"{title} opens")
        typed = []
        for number in range(60):
            if number and editor()["text"] == typed[0]:
                break
            typed.append(f"7{number}")
            t.keys("cmd+a")
            t.type(typed[-1])
            t.check(editor()["text"] == typed[-1], f"Field {number + 1} takes text") if editor()["text"] != typed[-1] else None
            t.keys("tab")
        t.check(1 < len(typed) < 60, f"Tab goes through {len(typed)} fields and starts over")
        kept = []
        for _ in typed:
            t.keys("shift+tab")
            kept.append(editor()["text"])
        t.check(kept == typed[::-1], f"Shift+Tab goes back through them, each with its text ({kept})" if kept != typed[::-1] else "Shift+Tab goes back through them, each with its text")
        t.shot(title.split()[0].strip("…").lower())
        t.keys("escape")
        t.wait(lambda: not t.state()["editor"], "Escape closes the form", quiet=True)

    t.say("A size that cannot be drawn")
    t.menu("Effects…")
    t.wait(lambda: editor(), "The form opens again", quiet=True)
    t.keys("cmd+a")
    t.type("1e300")
    t.click("submit-editor")
    t.wait(lambda: editor().get("message"), "Apply refuses it and names the field")
    t.check(editor()["text"] == "1e300", "The form stays open with it")
    t.shot("refused")
    t.keys("escape")
    t.run("echo fields-$((40+2))", expect="fields-42")
