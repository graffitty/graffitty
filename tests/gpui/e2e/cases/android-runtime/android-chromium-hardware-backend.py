"""A moving page on the phone through Android's video decoder: it never freezes, keeps
its layout when it is drawn small, and its last picture arrives.
The emulator's speed is only printed.
Not covered: 30 pictures a second, which needs a phone's decoder, Alloy as a second
browser kind, a direct network route, and a Windows server."""
import time

from _browser import Page, calm, decoders, main_view, moving, serve
from _touch import released, zoom

PAGE = """<!doctype html><title>Moving</title><body><script>
let ticks=0,on=true;(function step(){if(on)document.body.style.background=`hsl(${ticks++*7%360} 80% 50%)`;requestAnimationFrame(step)})()
</script>"""


def play(t):
    owner = t.state()["pane"]
    page = Page.open(t, owner, serve(t, moving=PAGE) + "/moving.html")
    t.say("Ten seconds of a page that changes 60 times a second")
    time.sleep(2)
    decoder, codecs = decoders(), page.codecs()
    t.check(decoder and codecs, f"Android's decoder shows the page ({decoder}, sent as {codecs})")
    layout, captured = page.eval("[innerWidth,innerHeight]"), page.host()["captureFrames"]
    start = page.eval("[ticks,performance.now()]")
    new, pause, _ = moving(t, [page], 10)
    end = page.eval("[ticks,performance.now()]")
    speed = (end[0] - start[0]) * 1000 / (end[1] - start[1])
    print(f"    the page drew {speed:.0f} pictures a second, the server took {(page.host()['captureFrames'] - captured) / 10:.0f}, "
          f"the recording of the phone saw {new[0] / 10:.0f}; longest pause {pause[0]:.2f} s")
    t.check(new[0] >= 30, f"The phone shows new pictures all along ({new[0]})")
    t.check(pause[0] < 1.5, f"It never freezes ({pause[0]:.2f} s at most)")
    t.check(page.codecs() == codecs and len(decoders()) == len(decoder), "The same decoder is in use")

    t.say("Draw it small, and large again")
    zoom(t, .5)
    small, *_ = moving(t, [page], 3)
    t.check(small[0] >= 5, f"The small page still moves ({small[0]})")
    t.check(page.eval("[innerWidth,innerHeight]") == layout, "Its layout is the same")
    t.shot("small")
    main_view(t)
    calm(t)
    large, *_ = moving(t, [page], 3)
    t.check(large[0] >= 5 and page.eval("[innerWidth,innerHeight]") == layout, f"Large again, it moves and has the same layout ({large[0]})")

    t.say("The page stops")
    page.eval("on=false;document.body.style.background='rgb(20,80,160)';1")
    page.shows((20, 80, 160), "Its last picture arrives")
    page.close()
    released(t, owner)
