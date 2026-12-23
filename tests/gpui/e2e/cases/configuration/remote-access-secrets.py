"""The passwords in Remote Access Settings: hidden until their eye is pressed,
hidden again when the settings close, and no temporary one when it is not used.

GPUI only: it has no shared scenario."""
import runpy
from pathlib import Path

shared = runpy.run_path(str(Path(__file__).parents[1] / "tabs-and-panes/remote-access.py"))
Dialog = shared["Dialog"]
SETUP = {"server_config": shared["CONFIG"].format("true", shared["PORT"])}
TEMPORARY = "remote-temporary-eye"


def look(t, name):
    """The pixels of the field beside an eye."""
    x, y, w, h = t.find(name).bounds
    picture = t.capture(draw=True)
    scale = picture.width / next(win["bounds"][2] for win in t.windows() if win["id"] == t.window)
    return picture.crop([round(n * scale) for n in (x - 495, y, x - 2, y + h)]).convert("RGB").tobytes()


def play(t):
    t.say("The temporary password")
    with Dialog(t):
        t.wait(lambda: t.has(TEMPORARY), "The temporary password is listed")
        hidden = look(t, TEMPORARY)
        t.shot("hidden")
        t.click(TEMPORARY)
        t.move("remote-cancel")
        t.wait(lambda: look(t, TEMPORARY) != hidden, "Its eye shows it")
        t.shot("shown")
        t.click(TEMPORARY)
        t.move("remote-cancel")
        t.wait(lambda: look(t, TEMPORARY) == hidden, "The eye hides it again")
        t.click(TEMPORARY)
        t.move("remote-cancel")
        t.wait(lambda: look(t, TEMPORARY) != hidden, "It is shown once more", quiet=True)
        t.click("remote-cancel")
    with Dialog(t):
        t.wait(lambda: t.has(TEMPORARY), "The settings open again", quiet=True)
        t.move("remote-cancel")
        t.soon(lambda: look(t, TEMPORARY) == hidden, "After closing the settings it is hidden again")

        t.say("A password of your own")
        t.click("remote-mode-1")
        t.wait(lambda: t.has("remote-field-3"), "The password fields show")
        t.check(not t.has(TEMPORARY) and not t.has("remote-copy") and not t.has("remote-regenerate"), "The temporary password and its buttons are gone")
        t.click("remote-field-2")
        t.type("secret-words")
        t.move("remote-cancel")
        masked = look(t, "remote-eye-2")
        t.click("remote-eye-2")
        t.move("remote-cancel")
        t.wait(lambda: look(t, "remote-eye-2") != masked, "Its eye shows what was typed")
        t.shot("own-password")
        t.click("remote-eye-2")
        t.move("remote-cancel")
        t.wait(lambda: look(t, "remote-eye-2") == masked, "The eye hides it again")
        t.click("remote-cancel")
    t.check(t.remote()["token"], "Cancel leaves the temporary password in use")
