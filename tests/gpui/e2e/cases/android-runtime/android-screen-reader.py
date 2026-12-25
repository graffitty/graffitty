"""What Android tells a screen reader such as TalkBack about the server list.
Not covered: TalkBack itself, its gestures and speech."""
import time

from _phone import screen_texts

from phone import shell

SETUP = {"connect": False}


def play(t):
    t.say("Ask Android for the names on screen, as a screen reader does")
    names = t.wait(lambda: [box for name, box in screen_texts().items() if "Add server" in name], "Android lists Add server", 30)
    x, y, right, bottom = names[0]
    t.geometry()
    left, top, width, height = t.find("add-server").bounds
    want = (*t.on_display(left, top), *t.on_display(left + width, top + height))
    t.check(all(abs(a - b) < 6 for a, b in zip((x, y, right, bottom), want)), f"Its box is where it is drawn ({(x, y, right, bottom)}, {want})")

    t.say("Tap the place it gave")
    shell("input", "tap", (x + right) // 2, (y + bottom) // 2)
    t.wait(lambda: t.has("server-form"), "The form opens")
    t.settle_page()

    t.say("Close the form, leave the app and come back")
    for _ in range(3):  # The first Back may only hide the keyboard.
        if t.has("server-form"):
            t.key("BACK")
            t.settle_page()
    t.key("HOME")
    time.sleep(1)
    t.start_app()
    t.wait(lambda: any("Add server" in name for name in screen_texts()), "Android still gets the names", 30)

    t.say("Connect and leave ten times while the screen changes")
    for _ in range(10):
        screen_texts()
    t.check(t.has("add-server"), "The app is still open")
