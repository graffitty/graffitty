"""Three moving browsers at once on one phone: all go on moving, and the app keeps
answering. Slow times of the emulator are printed; only pauses of two seconds fail.
Not covered: a real phone's frame times (no pause over 250 ms), and the bit rate."""
import time

from _browser import Page, calm, decoders, main_view, moving, serve, terminal
from _touch import released

# Every picture is new noise, which video cannot make small.
PAGE = """<!doctype html><title>Noise</title><style>body{margin:0}canvas{display:block;width:100%}</style><canvas id=c width=640 height=360></canvas><script>
let ticks=0;const g=c.getContext('2d'),img=g.createImageData(640,360),px=new Uint32Array(img.data.buffer);
(function step(){const hue=(ticks++*9)%256;let s=ticks*7919;for(let i=0;i<px.length;i++){s=(s*1103515245+12345)|0;px[i]=0xff000000|(s>>>8&0x3f3f3f)+(hue<<16|(255-hue)<<8)*.7;}
g.putImageData(img,0,0);requestAnimationFrame(step)})()</script>"""


def play(t):
    owner = t.state()["pane"]
    address = serve(t, noise=PAGE) + "/noise.html"
    t.say("Setup: three browsers, one above another")
    t.set_physics(False)
    t.set_tiling(False)
    calm(t)
    main_view(t)
    x, y, w, h = t.state()["area"]
    t.place(owner, x + 4, y + 625, w - 8, 120)
    pages = []
    for index in range(3):
        calm(t)
        main_view(t)
        terminal(t, owner)
        calm(t)
        main_view(t)
        pages.append(Page.open(t, owner, address, (x + 4, y + 4 + index * 205, w - 8, 200)))
    # A page less than 128 points high on the screen pauses on purpose, so the three
    # take all the room, with the terminal below the view.
    t.place(owner, x + 4, y + 800, w - 8, 120)
    for index, page in enumerate(pages):
        t.place(page.pane, x + 4, y + 1 + index * 248, w - 8, 247)
    calm(t)
    main_view(t)
    for page in pages:
        page.fits("The page fills its pane")
    t.shot("three")

    t.say("Watch for 15 seconds")
    time.sleep(3)
    held, drawn, start = decoders(), t.state()["frames"], time.monotonic()
    new, pause, shown = moving(t, pages, 15)
    seconds = time.monotonic() - start
    frames = (t.state()["frames"] - drawn) / seconds
    waits = []
    for _ in range(40):
        asked = time.monotonic()
        t.state()
        waits.append(time.monotonic() - asked)
        time.sleep(.05)
    print(f"    the app drew {frames:.0f} frames a second; answers took {sorted(waits)[37] * 1000:.0f} ms (95%), {max(waits) * 1000:.0f} ms at most")
    for index in range(3):
        print(f"    browser {index + 1}: {new[index] / seconds:.1f} new pictures a second, longest pause {pause[index]:.2f} s")
    t.check(len(held) >= 3 and len(decoders()) == len(held), f"Each browser has its own decoder, all along ({len(held)})")
    # The recording cannot show more than it has: the emulator records less than the app draws.
    least = min(20, .6 * min(frames, shown / seconds))
    t.check(min(new) / seconds >= least, f"No browser falls behind ({[round(n / seconds, 1) for n in new]} a second, {least:.1f} needed)")
    t.check(max(pause) < 2, f"None freezes ({max(pause):.2f} s at most)")
    t.check(max(waits) < 2, f"The app never hangs ({max(waits):.2f} s for its slowest answer)")
    t.place(owner, x + 4, y + 625, w - 8, 120)
    for page in pages:
        page.close()
    released(t, owner)
