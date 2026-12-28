"""Zoom a remote page far past the window: the visible part turns sharp, stays
in place while the view moves, and the whole page returns when zooming out."""
import statistics

from _page import Browser, serve

from harness import free_port

SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'}
# Red and green name the position: 30 to 225 across and down the page. Every
# point is lighter or darker than its neighbours, like small text.
PAGE = """<!doctype html><title>-</title><style>body{margin:0;overflow:hidden}canvas{display:block}</style><canvas id=c></canvas><script>
let hits=[];
const draw=()=>{c.width=innerWidth;c.height=innerHeight;const g=c.getContext('2d'),d=g.createImageData(c.width,c.height);
 for(let y=0,i=0;y<c.height;y++)for(let x=0;x<c.width;x++,i+=4){const n=(x^y)&1?30:-30;d.data[i]=n+30+195*x/c.width;d.data[i+1]=n+30+195*y/c.height;d.data[i+2]=n+128;d.data[i+3]=255}
 g.putImageData(d,0,0);tell()};
const tell=()=>document.title=JSON.stringify({wide:innerWidth,high:innerHeight,at:hits.at(-1)});
addEventListener('resize',draw);addEventListener('mousedown',e=>{hits.push([e.clientX,e.clientY]);tell()});draw();
</script>"""


class Seen:
    """What the window shows of the page, away from the window's bars."""
    def __init__(self, g, page):
        picture = g.capture(draw=True).convert("RGB")
        self.scale = picture.width / g.state()["size"][0]
        self.width, self.height = picture.size
        self.picture = picture
        x, y, w, h = (n * self.scale for n in page.content())
        self.page = x, y, w, h
        self.box = [round(n) for n in (max(self.width * .1, x + w * .05), max(self.height * .15, y + h * .05),
                                       min(self.width * .9, x + w * .95), min(self.height * .85, y + h * .95))]
        self.middle = (self.box[0] + self.box[2]) // 2, (self.box[1] + self.box[3]) // 2

    def shift(self):
        """How far the page's picture is from where the pane has its page, as
        a share of the page. Video colours are slightly off everywhere."""
        x, y, w, h = self.page
        shown = self.place(*self.middle)
        return shown[0] - (self.middle[0] - x) / w, shown[1] - (self.middle[1] - y) / h

    def place(self, x, y, reach=24):
        """The page position at a pixel, 0 to 1 each way."""
        part = self.picture.crop((x - reach, y - reach, x + reach, y + reach))
        red, green, _ = part.split()
        return tuple((statistics.fmean(side.get_flattened_data()) - 30) / 195 for side in (red, green))

    def fine(self):
        """How far the page's points stand out from each other, 0 to 1. Video
        keeps about a third of it; the whole page's stream, enlarged, 0.06."""
        left, top, right, bottom = self.box
        spots = [(x, y) for x in range(left, right, (right - left) // 5) for y in range(top, bottom, (bottom - top) // 5)]
        spread = [statistics.pstdev(self.picture.crop((x, y, x + 32, y + 32)).convert("L").get_flattened_data()) for x, y in spots]
        return statistics.median(spread) / 30

    def straight(self):
        """How far any place is from where the others say it belongs, as a share of the page."""
        left, top, right, bottom = self.box
        points = [(x, y) for x in range(left, right, (right - left) // 6) for y in range(top, bottom, (bottom - top) // 6)]
        worst = 0
        for axis in (0, 1):
            pairs = [(p[axis], self.place(*p)[axis]) for p in points]
            slope, start = statistics.linear_regression(*zip(*pairs))
            worst = max(worst, max(abs(start + slope * at - value) for at, value in pairs))
        return worst


def play(t):
    site = serve(t, page=PAGE)
    owner = t.state()["pane"]
    page = Browser.open(t, owner, f"{site}/page.html")
    tab = t.state()["tab"]
    t.set_physics(False)
    t.click(t.find(f"pane-header-{owner}").at(.3))  # The next app starts on the terminal.
    t.settle()
    t.action("NewTab")
    t.wait(lambda: t.state()["tab"] != tab, "The first app leaves the page", quiet=True)
    with t.guest("laptop", t.remote()["url"], t.remote()["token"]) as g:
        g.wait(lambda: g.state()["ready"], "Another app signs in", 20)
        if g.state()["tab"] != tab:
            g.select_tab(0)
        there = Browser(g, page.pane)
        there.ready()
        x, y, w, h = there.content()

        g.say("Zoom far into the page")
        whole = Seen(g, there)
        g.move(x + w / 2, y + h / 2)
        g.pinch(6)
        g.settle()
        g.wait(lambda: Seen(g, there).fine() > .2, "Every point of the page becomes visible", 10)
        seen = Seen(g, there)
        print(f"    detail {whole.fine():.2f} before, {seen.fine():.2f} zoomed")
        g.shot("zoomed")
        t.check(seen.straight() < .01, f"The sharp part sits exactly in its page ({seen.straight():.1%} of the page off)")

        off = max(abs(a - b) for a, b in zip(seen.shift(), whole.shift()))
        t.check(off < .01, f"It is where the whole page showed it ({off:.1%} of the page off)")

        g.say("Click a point of it")
        size = there.told()
        at = [n / seen.scale for n in seen.middle]
        g.click(*at)
        g.wait(lambda: there.told().get("at"), "The page gets the click")
        hit = there.told()["at"]
        x, y, w, h = there.content()
        want = (at[0] - x) / w * size["wide"], (at[1] - y) / h * size["high"]
        t.check(abs(hit[0] - want[0]) < 2 and abs(hit[1] - want[1]) < 2, f"It lands under the pointer ({hit}, expected {[round(n) for n in want]})")

        g.say("Move the view")
        for dx, dy in ((-260, -120), (-260, 160), (420, 60)):
            before = seen.place(*seen.middle)
            g.pan(dx, dy)
            crooked = max(Seen(g, there).straight() for _ in range(4))
            t.check(crooked < .01, f"Nothing is out of place while it moves ({crooked:.1%})")
            g.settle()
            g.wait(lambda: Seen(g, there).fine() > .2, "The newly visible part turns sharp", 10)
            seen = Seen(g, there)
            t.check(seen.place(*seen.middle) != before, "The view moved")
        g.shot("moved")

        g.say("Zoom out again")
        g.pinch(1 / 6)
        g.settle()
        g.wait(lambda: Seen(g, there).straight() < .01, "The whole page is back in place")
        seen = Seen(g, there)
        t.check(max(abs(a - b) for a, b in zip(seen.shift(), whole.shift())) < .02, "It fills its pane again")
        g.shot("whole")
        t.check(there.told()["wide"] == size["wide"], "The page never changed size")
