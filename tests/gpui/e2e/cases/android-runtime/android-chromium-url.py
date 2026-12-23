"""The address bar follows every navigation within 3 seconds, while a busy terminal
shares the connection. It is read from the page list the app draws it from, and the
bar's picture must change too.
Not covered: a slow network."""
import time

from _browser import Page, calm, main_view, serve, terminal
from _touch import released, zoom
from harness import Test


def play(t):
    owner = t.state()["pane"]
    site = serve(t, plain="<!doctype html><title>Plain</title>")
    # Wider than the phone, and drawn at half size: the bar then shows whole addresses.
    t.gft("pane", "list")  # Learns the shell's access.
    t.set_physics(False)
    t.set_tiling(False)
    calm(t)
    main_view(t)
    x, y, w, _ = t.state()["area"]
    t.place(owner, x + 4, y + 520, w - 8, 200)
    calm(t)
    main_view(t)
    page = Page.open(t, owner, f"{site}/plain.html", (x - 140, y, 500, 500))
    main_view(t)
    t.say("A terminal prints without a pause")
    terminal(t, owner)
    Test.type(t, "while :; do seq 1 4000; done", enter=True)  # Setup, straight to the app.
    t.wait(lambda: t.state()["panes"][str(owner)]["history"] > 4000, "It is busy", 20)
    main_view(t)
    zoom(t, .5)
    bar = lambda: t.pixels(t.capture(), t.find(f"url-{page.pane}").bounds).tobytes()

    t.say("Eight addresses: in the page, by history, and by loading")
    times = []
    for step in range(8):
        wanted = f"{'?' if step % 3 == 2 else '#'}step{step}"
        old = bar()
        script = [f"location.hash='{wanted}'", f"history.pushState(null,'','{wanted}')", f"setTimeout(()=>location.href='{wanted}',1)"][step % 3]
        start = time.monotonic()
        page.eval(script + ";1")
        t.wait(lambda: page.page()["url"].endswith(wanted), f"{wanted} reaches the phone", 15, quiet=True)
        times.append(time.monotonic() - start)
        t.wait(lambda: bar() != old, f"The address bar is drawn anew for {wanted}", 3, quiet=True)
        time.sleep(.3 * step)
    t.check(max(times) < 3, f"Every address arrives within 3 seconds ({', '.join(f'{s * 1000:.0f}' for s in times)} ms)")
    t.shot("last-address")
    t.keys("ctrl+c")
    released(t, owner)
    calm(t)  # The view eases on; a moving button is easy to miss.
    main_view(t)
    page.close()
