"""A browser goes on while the app is away for 11 seconds, twice: the same browser and
page, and new pictures on the phone at once.
Not covered: a phone maker's video decoder. This is the emulator's."""
import time

from _browser import Page, calm, decoders, moving, serve
from _phone import back, leave
from _touch import released

PAGE = """<!doctype html><title>Moving</title><body><script>
let ticks=0;window.kept='nothing';(function step(){document.body.style.background=`hsl(${ticks++*7%360} 80% 50%)`;requestAnimationFrame(step)})()
</script>"""


def play(t):
    owner = t.state()["pane"]
    page = Page.open(t, owner, serve(t, moving=PAGE) + "/moving.html")
    page.eval("kept='preserved';1")
    browser, codecs = page.host()["pid"], page.codecs()
    t.check(codecs and decoders(), f"The phone's decoder shows the page as video ({', '.join(codecs)}, {decoders()})")
    for cycle in (1, 2):
        t.say(f"Away for 11 seconds, {cycle} of 2")
        ticks = page.eval("ticks")
        leave(t)
        time.sleep(11)
        back(t)
        t.wait(lambda: {str(owner), str(page.pane)} <= set(t.state()["panes"]) | set(t.state()["metadata"]), "The app is connected", 30)
        calm(t)
        t.check(page.host()["pid"] == browser, "It is the same browser on the Mac")
        t.check(page.eval("kept") == "preserved" and page.eval("ticks") > ticks, "It is the same page, and it went on")
        t.wait(decoders, "Android's video decoder is in use again", 15)
        new, pause, _ = moving(t, [page], 5)
        t.check(new[0] >= 10, f"New pictures arrive on the phone ({new[0]} in 5 seconds, longest pause {pause[0]:.2f} s)")
        t.check(not page.host()["error"] and not t.has(f"chromium-restart-{page.pane}"), "The browser shows no error")
        t.shot(f"resumed-{cycle}")
    page.close()
    released(t, owner)
