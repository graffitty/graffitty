"""Chromium pages in a pane over the shared D3D path: three tabs from the plus
button, each with its own state, a steady 55 pictures a second, and page zoom.
Not covered: the default Chrome-style pages, which Windows cannot draw without a
display (this uses `backend = "alloy"`), a separate Chrome window (Graffitty
keeps pages in its panes), and how many pictures a real display shows: the
check counts imported ones, and motion.json also has what the app drew."""
import json
from pathlib import Path
import sys
import time

sys.path.append(str(Path(__file__).parents[1] / "chromium"))
from _page import Browser, serve
from _windows import STILL, Pipe, server
from harness import number

# Chrome-style pages first draw into a hidden window, which needs a display.
SETUP = {"client": STILL, "server_config": server("pwsh.exe") + '[chromium]\nbackend = "alloy"\n', "shell": None}
TIMEOUT = 300

# A page counts its clicks and keeps a random number, so a reload would show.
PAGE = """<!doctype html><title>-</title><style>body{margin:0;height:100vh}</style><script>
const born=Math.random(),name=location.hash.slice(1);let clicks=0,ticks=0,moving=false;
const tell=()=>document.title=JSON.stringify({name,born,clicks,ticks,moving,ratio:devicePixelRatio,size:[innerWidth,innerHeight]});
const step=()=>{if(!moving)return;ticks++;document.body.style.background=`hsl(${ticks*7%360} 80% 50%)`;requestAnimationFrame(step)};
const paint=()=>document.body.style.background={first:'#d04040',second:'#2040b0',third:'#206030'}[name];
onload=()=>{paint();tell()};
onclick=()=>{clicks++;tell()};onresize=tell;
onkeydown=e=>{if(e.key=='m'){moving=!moving;moving?step():paint();tell()}};
</script>"""
COLORS = {"first": (208, 64, 64), "second": (32, 64, 176), "third": (32, 96, 48)}


def play(t):
    owner = t.state()["pane"]
    url = serve(t, page=PAGE) + "/page.html#"
    t.say("Open a page from the shell")
    pane = number(Pipe(t).ask(owner, "chromium.create", {"url": url + "first"})["pane"])
    browser = Browser(t, pane)
    browser.ready()
    host = browser.host()
    process = host["pid"]
    t.check(host["captureTransport"] == "d3d-shared-texture", f"Chromium shares its pictures as D3D textures ({host['captureTransport']})")
    t.check(t.state()["imported"].get(str(pane)), "The app imports them")
    browser.fits("The page fills its pane")
    t.wait(lambda: all(abs(a - b) <= 1 for a, b in zip(browser.told()["size"], browser.size())), "The picture has the page's shape and scale")
    t.check(True, f"The page is {browser.told()['size']}, its picture {t.state()['imported'][str(pane)][1:]} at {browser.host().get('renderScale')}, after {browser.host()['gpuFrames']:.0f} pictures")
    still = browser.host()["gpuFrames"]
    time.sleep(2)
    t.check(browser.host()["gpuFrames"] == still, f"A still page then draws no more pictures ({browser.host()['gpuFrames'] - still:.0f} more)")

    def shows(name):
        def painted():
            x, y, w, h = browser.content()
            color = t.pixels(t.capture(draw=True), (x + w * .3, y + h * .3, 4, 4)).getpixel((1, 1))
            return max(abs(a - b) for a, b in zip(color, COLORS[name])) < 24
        t.soon(painted, f"The pane shows the {name} page's colour", 8)

    def click_page(count):
        left, top, width, height = browser.content()
        t.click(left + width * .5, top + height * .5)
        browser.tells(f"The page counts click {count}", clicks=count)

    shows("first")
    click_page(1)
    ids, born = [browser.page()["id"]], {"first": browser.told()["born"]}
    for name in ("second", "third"):
        t.say(f"Add the {name} page with the plus button")
        t.click(f"page-new-{pane}")
        t.wait(lambda: len(browser.pages()) == len(ids) + 1 and browser.page()["id"] not in ids, "Plus adds a page and selects it", 20)
        ids.append(browser.page()["id"])
        browser.go(url + name)
        browser.tells("It is a page of its own", name=name, clicks=0)
        born[name] = browser.told()["born"]
        shows(name)
        for _ in ids[1:]:
            click_page(browser.told()["clicks"] + 1)
    first, second, third = ids

    def is_same(name, clicks):
        browser.tells(f"The {name} page kept its state", name=name, born=born[name], clicks=clicks)
        shows(name)

    t.say("Select the first page, then close it")
    t.click(t.find(f"page-{pane}-{first}").at(.3))
    t.wait(lambda: browser.page()["id"] == first, "A click selects the first page")
    is_same("first", 1)
    t.click(f"page-close-{pane}-{first}")
    t.wait(lambda: [p["id"] for p in browser.pages()] == [second, third], "Its close button leaves two pages")
    is_same("second" if browser.page()["id"] == second else "third", 1 if browser.page()["id"] == second else 2)
    t.click(t.find(f"page-{pane}-{third}").at(.3))
    t.wait(lambda: browser.page()["id"] == third, "A click selects the last page")
    is_same("third", 2)

    t.say("Animate the page for ten seconds")
    click_page(3)
    t.keys("m")
    browser.tells("The page moves", moving=True)
    time.sleep(2)
    before, start = (t.state()["pictures"], browser.host(), t.state()["frames"]), time.monotonic()
    time.sleep(10)
    after, seconds = (t.state()["pictures"], browser.host(), t.state()["frames"]), time.monotonic() - start
    speed = (after[0] - before[0]) / seconds
    motion = {"seconds": round(seconds, 2), "imported": after[0] - before[0], "a_second": round(speed, 1),
              "captured": after[1]["gpuFrames"] - before[1]["gpuFrames"], "sent": after[1]["sentFrames"] - before[1]["sentFrames"],
              "app_frames": after[2] - before[2]}
    (t.folder / "motion.json").write_text(json.dumps(motion, indent=1))
    t.check(speed >= 55, f"The app imports at least 55 pictures a second {motion}")
    t.keys("m")
    browser.tells("The page stops", moving=False)

    t.say("Zoom the page")
    ratio = browser.told()["ratio"]
    t.keys("ctrl+=")
    t.wait(lambda: browser.told()["ratio"] > ratio, "Ctrl+= zooms the page in")
    t.keys("ctrl+0")
    browser.tells("Ctrl+0 restores its size", ratio=ratio)
    is_same("third", 3)
    t.check(browser.host()["pid"] == process, "Chromium is the same process throughout")
