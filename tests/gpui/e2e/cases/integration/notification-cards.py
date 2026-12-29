"""Exercise the Chromium state-change path without crashing a real renderer."""
import time

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    def snapshot(**fields):
        return t.ask("notice", **fields)

    def visible():
        return [c["id"] for c in snapshot()["cards"] if c["shown"]]

    # Keep Clear accessible while live toasts cover the upper-right corner.
    main = t.windows()[0]["id"]
    t.window = main
    t.action("Notifications")
    t.wait(lambda: t.has("dock-sidebar-edge-1"), "The history sidebar opens")
    t.click("dock-sidebar-edge-1", clicks=2)
    t.wait(lambda: t.has("dock-title-4"), "The sidebar expands")
    t.settle()
    x, y, w, h = t.state()["area"]
    t.move(t.find("dock-title-4").at(.3))
    t.press()
    t.move((x + w * .45, y + h * .6), seconds=.8)
    t.settle()
    t.release()
    history = t.wait(lambda: next((w["id"] for w in t.windows() if w["id"] != main), None), "History has its own window")
    first, text = snapshot(page="Report %s")["entries"][-1]
    t.need(text[1] == "Report %s stopped unexpectedly: stopped", "Page titles stay literal")
    t.wait(lambda: t.has(f"toast-{first}"), "The stop notice appears")
    text = snapshot(language="ko")["entries"][-1][1]
    t.need(text[1] == "Report %s이(가) 예기치 않게 중지됨: stopped", "The existing body follows the language")
    t.settle()
    t.shot("translated")
    second = snapshot(page="Second")["entries"][-1][0]
    t.wait(lambda: visible() == [first, second], "Both cards appear")
    t.ask("resize", width=840, height=360)
    t.wait(lambda: visible() == [first], "The lower card returns to the queue")
    t.ask("resize", width=960, height=740)
    t.wait(lambda: visible() == [first, second], "The lower card returns")
    t.settle()
    x, y, w, h = t.find(f"toast-{first}").bounds
    start = (x + 24, y + h / 2)
    t.move(start)
    t.press()
    t.move(x + .3 * w, start[1], seconds=.5)
    time.sleep(.15)
    t.shot("held")
    t.release()
    t.settle()
    t.need(first in visible(), "A short drag returns the card")
    t.drag(start, (x + .6 * w, start[1]))
    t.wait(lambda: visible() == [second], "A long swipe dismisses only the first card")
    t.settle()
    t.window = history
    t.wait(lambda: t.has("clear-notifications"), "History still offers Clear")
    t.click("clear-notifications")
    t.window = main
    t.wait(lambda: not snapshot()["entries"] and not snapshot()["cards"], "Clear removes history and finishes the exit")
    t.shot("cleared")
