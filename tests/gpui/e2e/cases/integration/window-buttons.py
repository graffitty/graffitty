"""Which title bar buttons each window has on macOS.

A floating panel draws its own title, so it shows none. A dialog has no full
screen button: tiling window managers then leave it at its own size.
"""
SETUP = {"client": '[effects]\nprofile = "off"\n'}

# What opens a dialog in a window of its own. Only the native menu lists worlds.
DIALOGS = (("Servers…", "Servers"), ("InstallWorlds", "Install Worlds"), ("Remote Access Settings…", "Remote Access Settings"), ("Multi-Monitor", "Multi-Monitor"))


def play(t):
    main = t.windows()[0]
    t.check(main["title_buttons"] == [3, True], f"The workspace window has all three, one for full screen ({main['title_buttons']})")

    def others():
        return [w for w in t.windows() if w["id"] != main["id"]]

    t.say("Take a panel out into its own window")
    t.action("ResourceMonitor")
    t.wait(lambda: t.has("dock-title-3"), "Resource Monitor opens")
    t.settle()
    x, y, w, h = t.state()["area"]
    t.window = main["id"]
    t.move(t.find("dock-title-3").at(.3))
    t.press()
    t.move((x + w * .45, y + h * .6), seconds=.8)
    t.wait(lambda: len(others()) == 1, "It comes along in a window of its own")
    t.settle()
    t.release()
    t.settle()
    panel = others()[0]
    t.check(panel["title_buttons"] == [0, False], f"No window button covers its title ({panel['title_buttons']})")
    t.shot("panel")

    for title, name in DIALOGS:
        t.say(f"Open {name}")
        before = {w["id"] for w in t.windows()}
        t.window = main["id"]
        (t.action if title == "InstallWorlds" else t.menu)(title)
        t.wait(lambda: any(w["id"] not in before for w in t.windows()), f"{name} opens in its own window")
        t.settle()
        dialog = next(w for w in t.windows() if w["id"] not in before)
        shown, full_screen = dialog["title_buttons"]
        t.check(shown == (1 if name == "Multi-Monitor" else 2) and not full_screen, f"{name} can be closed, but not maximized or made full screen ({dialog['title_buttons']})")
        t.shot(name.lower().replace(" ", "-"))
