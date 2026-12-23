"""A moving page in a remote window whose video link drops or delays packets."""
import time

from _halves import Halves

from harness import Test, free_port

SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'}
MOVE = "(()=>{let n=0;const f=()=>{n+=2;a.style.background=`hsl(${n%360} 90% 50%)`;requestAnimationFrame(f)};f();return true})()"


def opened(t, script=None):
    """A page whose left half changes colour all the time."""
    owner = t.state()["pane"]
    page = Halves.open(t, owner)
    t.set_physics(False)
    if script:
        page.eval(script)
    page.eval(MOVE)
    t.click(t.find(f"pane-header-{owner}").at(.3))  # The next app starts on the terminal.
    t.settle()
    return page


def keeps_moving(t, page, name, link):
    """Open it in another app over this link, and watch it."""
    log = lambda: (t.server.directory / "server.log").read_text(errors="replace")
    before = len(log())
    guest = t.guest(name, t.remote()["url"], t.remote()["token"])
    def start(*args, guest=guest, link=link):
        guest.env.update(link)
        Test.start_app(guest, *args)
    guest.start_app = start
    with guest:
        there = Halves(guest, page.pane)
        there.ready()
        t.wait(lambda: "video moved to udp" in log()[before:], "Its video comes as packets", 20)
        def color():
            x, y, w, h = there.content()
            return guest.pixels(guest.capture(draw=True), (x + w * .3, y + h * .1, 2, 2)).getpixel((0, 0))
        # The first picture is the largest: 10 Mbit/s alone needs over a second for it.
        before_any, opened_at = color(), time.monotonic()
        t.wait(lambda: color() != before_any, "The page starts to move within 4 s", 4)
        print(f"    after {time.monotonic() - opened_at:.2f} s")
        seen, longest, last = set(), 0, time.monotonic()
        until = last + 6
        while time.monotonic() < until:
            now = color()
            if now not in seen:
                seen.add(now)
                longest, last = max(longest, time.monotonic() - last), time.monotonic()
        longest = max(longest, time.monotonic() - last)
        t.check(len(seen) > 12, f"The page keeps moving ({len(seen)} different pictures in 6 s)")
        t.check(longest < 1.5, f"It never stands still for long ({longest:.2f} s at most)")
        t.check("returns to the WebSocket" not in log()[before:], "The video stays on that link")
        guest.shot("moving")
