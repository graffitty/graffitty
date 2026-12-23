"""The address bar's list of visited pages: the arrow keys, Return and Escape."""
from _page import Browser, serve

SETUP = {"client": '[effects]\nprofile = "off"\n'}
NAMES = "lemon-one", "lemon-two", "lemon-three"
PAGE = "<!doctype html><title>{}</title><body style='background:#183044;color:white'>{}"


def play(t):
    site = serve(t, **{name: PAGE.format(name, name) for name in NAMES})
    browser = Browser.open(t, t.state()["pane"], f"{site}/{NAMES[0]}.html")
    pane = browser.pane
    for name in NAMES[1:]:
        browser.go(f"{site}/{name}.html")

    def rows():
        return sorted((e for e in t.elements() if e.path[-1].startswith("url-suggestion-") and e.visible), key=lambda e: e.bounds[1])

    def lit():
        """The rows drawn lighter than the list's own background."""
        picture = t.capture(draw=True)
        shade = [t.pixels(picture, (*e.at(.985, .5), 2, 2)).getpixel((1, 1)) for e in rows()]
        darkest = min(map(sum, shade))
        return [i for i, color in enumerate(shade) if sum(color) > darkest + 30]

    def ask(text):
        t.click(t.find(f"url-{pane}"))
        t.keys("cmd+a")
        t.type(text)
        t.wait(lambda: len(rows()) == 3, "The three visited pages are listed", 10)
        t.move(5, t.state()["size"][1] - 5)
        t.settle()

    t.say("Type a word that all three pages have")
    ask("lemon")
    t.shot("list")
    field, first = t.find(f"url-{pane}").bounds, rows()[0].bounds
    t.check(first[1] >= field[1] + field[3] and first[1] - field[1] - field[3] < 20, "The list is right below the address")
    t.check(lit() == [], "No page is chosen yet")

    t.say("Down and Up go around the list")
    for key, row in (("down", 0), ("down", 1), ("down", 2), ("down", 0), ("up", 2), ("up", 1)):
        t.keys(key)
        t.wait(lambda: lit() == [row], f"{key.capitalize()} chooses row {row + 1}", 3)
    t.shot("second-row")

    t.say("Escape closes the list and keeps the text")
    here = browser.page()["url"]
    t.keys("escape")
    t.wait(lambda: not rows(), "The list closes")
    t.ask("clipboard", text="nothing")
    t.keys("cmd+a")
    t.keys("cmd+c")
    t.wait(lambda: t.ask("clipboard")["text"] == "lemon", "The address still reads what was typed")
    t.check(browser.page()["url"] == here, "The page stays")

    t.say("Return opens the chosen page")
    ask("lemon")
    t.keys("up")
    t.wait(lambda: lit() == [2], "Up starts at the last row", 3)
    t.keys("up")
    t.keys("up")
    t.wait(lambda: lit() == [0], "The first row is chosen", 3)
    seen = set()
    for step in range(3):
        if step:
            ask("lemon")
            for _ in range(step + 1):
                t.keys("down")
            t.wait(lambda: lit() == [step], f"Row {step + 1} is chosen", 3)
        t.keys("enter")
        t.wait(lambda: not rows(), "The list closes", quiet=True)
        t.wait(lambda: not browser.page()["loading"], "A page opens", 10, quiet=True)
        seen.add(browser.page()["url"])
    t.check(seen <= {f"{site}/{name}.html" for name in NAMES} and len(seen) > 1, f"Return opens visited pages ({len(seen)} different ones)")
    t.shot("opened")
