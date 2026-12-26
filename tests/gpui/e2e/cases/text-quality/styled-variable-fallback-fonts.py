"""Font files for styles, variable weights, features, symbol maps, fallback
order and exact cell sizes, set as JSON in the Fonts dialog. Ported from
Windows replays with macOS fonts: Windows itself is not covered."""
from itertools import groupby
import json
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _fonts import BUNDLED, SYSTEM, Fonts, cells, config, grid, ink, metrics, request, use  # noqa: E402
from _tty import Tty, copied  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n'}
LINE = "MMMM minimum -> != === Ω 한글 가나다 😀🚀"
PARTS = {"letters": (0, 12), "operators": (13, 9), "omega": (23, 1), "korean": (25, 11), "emoji": (37, 4)}
SAMPLE = "\x1b[?25l\x1b[2J\x1b[H" + "\r\n".join(f"\x1b[0{style}m{LINE}" for style in ("", ";1", ";3", ";1;3")) + "\x1b[0m"
COURIER = [str(SYSTEM / f"Supplemental/Courier New{style}.ttf") for style in ("", " Bold", " Italic", " Bold Italic")]


def play(t):
    tty = Tty(t)
    pane = tty.pane

    def sample(name, **changes):
        use(t, **changes)
        tty.write(SAMPLE, LINE)
        return t.shot(name)

    def differ(a, b, part, row=0):
        column, width = PARTS[part]
        return t.changed(a, tty.box(column, row, width), b)

    t.say("One font file for each style")
    regular = sample("style-control", size=20, cell_width=14, cell_height=28, paths=[COURIER[0]] * 4,
                     fallbacks=["Apple SD Gothic Neo", "AppleGothic"])
    for row, name in ((1, "bold"), (2, "italic"), (3, "bold italic")):
        paths = [COURIER[0]] * 4
        paths[row] = COURIER[row]
        styled = sample(f"style-{name.replace(' ', '-')}", paths=paths)
        t.check(differ(regular, styled, "letters", row) > .03, f"The {name} file changes the {name} line")
        t.check(all(t.changed(regular, tty.box(0, other, 41), styled) == 0 for other in range(4) if other != row), "And no other line")

    other = sample("style-other-family", paths=[COURIER[0], str(SYSTEM / "Supplemental/Andale Mono.ttf"), COURIER[0], COURIER[0]])
    t.check(differ(regular, other, "letters", 1) > .03, "A file of another family changes the bold line too")
    bold = sample("bold-as-regular", paths=[COURIER[1]] * 4)
    amounts = [ink(cells(t, tty, p, 0, 0, 12)) for p in (regular, bold)]
    t.check(amounts[1] > amounts[0] * 1.15, f"A bold file as the regular font draws bold letters ({amounts[0]:.1%}, {amounts[1]:.1%})")

    t.say("A variable font")
    mono = str(SYSTEM / "SFNSMono.ttf")
    light = sample("weight-350", paths=[mono], variations={"wght": 350})
    heavy = sample("weight-650", variations={"wght": 650})
    amounts = [ink(cells(t, tty, p, 0, 0, 12)) for p in (light, heavy)]
    t.check(amounts[1] > amounts[0] * 1.15, f"Weight 650 draws thicker letters than 350 ({amounts[0]:.1%}, {amounts[1]:.1%})")

    t.say("Ligatures and font features")
    bundled = [str(BUNDLED / "JetBrainsMonoNerdFont-Regular.ttf")]
    on = sample("ligatures-on", paths=bundled, variations={}, features={"liga": 1, "calt": 1}, ligatures=True)
    for name, changes in (("features-off", {"features": {"liga": 0, "calt": 0}}),
                          ("ligatures-off", {"features": {"liga": 1, "calt": 1}, "ligatures": False})):
        off = sample(name, **changes)
        t.check(differ(on, off, "operators") > .02, f"{name}: the operators are separate signs")
        t.check(differ(on, off, "letters") == 0, f"{name}: the letters stay the same")

    t.say("A symbol map and the order of the fallbacks")
    plain = sample("symbol-control", paths=[COURIER[0]], features={}, ligatures=True)
    mapped = sample("symbol-omega", symbol_maps=[{"first": 937, "last": 937, "family": "Arial"}])
    t.check(differ(plain, mapped, "omega") > .02, "Ω comes from the mapped font")
    t.check(all(differ(plain, mapped, part) == 0 for part in PARTS if part != "omega"), "Nothing else does")
    other = sample("fallback-order", symbol_maps=[], fallbacks=["AppleMyungjo", "Apple SD Gothic Neo"])
    t.check(differ(plain, other, "korean") > .02, "Korean comes from the first fallback that has it")
    t.check(differ(plain, other, "letters") == 0 and differ(plain, other, "omega") == 0, "The first font's own letters stay")
    colors = {tuple(n // 32 for n in p) for p in cells(t, tty, other, 37, 0, 4).getdata() if max(p) - min(p) > 80}
    t.check(len(colors) > 8, f"The emoji have their colours ({len(colors)})")

    t.say("Exact cells of 14 by 24")
    use(t, fallbacks=["Apple SD Gothic Neo", "AppleGothic"], cell_height=24, symbol_maps=[{"first": 937, "last": 937, "family": "Arial"}])
    t.check(metrics(t, pane) == (14, 24), f"The cells have that size ({metrics(t, pane)})")
    size = grid(t, pane)
    t.check(tty.size() == size, f"The program's own size is the drawn grid ({tty.size()}, {size})")
    bottom, shaped = "METRIC_BOTTOM_Ω", "fi -> !== === Ω 한글"
    tty.write(f"\x1b[2J\x1b[2;1H{shaped}\x1b[{size[1] - 1};1HUPPER\x1b[{size[1]};1H{bottom}"
              "\x1b[6;5H\x1b_Ga=T,f=32,s=1,v=1,i=4729,c=4,r=2,q=2;/wD//w==\x1b\\\x1b[10;8H", bottom)
    picture = t.shot("cells-image")
    scale, wide = picture.width / t.state()["size"][0], picture.convert("RGB")
    magenta = [(i % wide.width, i // wide.width) for i, (r, g, b) in enumerate(wide.getdata()) if r > 180 and b > 180 and g < 70]
    t.need(magenta, "The inline image shows")
    xs, ys = [x for x, _ in magenta], [y for _, y in magenta]
    shown = [n / scale for n in (min(xs), min(ys), max(xs) + 1 - min(xs), max(ys) + 1 - min(ys))]
    t.check(all(abs(a - b) <= 1 for a, b in zip(shown, tty.box(4, 5, 4, 2))), f"It covers four by two of the new cells ({[round(n) for n in shown]})")

    def select(row, columns):
        t.click(tty.cell(40, 9.5))
        t.drag(tty.cell(.1, row), tty.cell(columns - .1, row))
        return copied(t)
    t.check((got := select(1.5, 20)) == shaped, f"Shaped text is copied as it was written ({got!r})")
    t.say("Move the last row half out of view")
    x, y, w, h = t.state()["area"]
    t.move(tty.cell(0, 1))  # The first column stays in place.
    t.pinch(1.25)  # At Main View's own size a small pan would snap back.
    t.settle()
    t.pan(0, y + h - tty.cell(0, size[1] - .5)[1], tty.cell(40, 12))
    t.settle()
    edge = tty.cell(0, size[1] - .5)[1]
    t.check(abs(edge - y - h) < 2, f"The view ends in the middle of the row ({edge:.0f}, {y + h})")
    t.check((got := select(size[1] - .75, 15)) == bottom, f"Its visible half selects that row, not the one above ({got!r})")
    t.shot("half-row")
    t.click(tty.cell(40, 9.5))
    t.action("FitToMainView")
    t.settle()

    t.say("Apply the basic form unchanged")
    document = config(t)
    with Fonts(t) as form:
        t.check(form.text("line_height") == "100" and form.text("column_width") == "100", "Heights and widths are percentages")
        t.need(form.apply() is None, "The unchanged form is accepted")
    t.check(config(t) == document, "Files, fallbacks, symbol maps and cells are all kept")

    t.say("Refused documents")
    with Fonts(t) as form:
        form.advanced()
        t.shot("advanced")

        def letters():
            """How tall a selected line of the editor shows, in pixels. The first may be
            partly scrolled away: the editor follows its caret."""
            t.keys("cmd+a")
            t.settle()
            x, y, w, h = t.find("environment-lines").bounds
            crop = t.pixels(t.capture(), (x, y, 40, h))
            rows = [any(min(crop.getpixel((i, j))) > 200 for i in range(crop.width)) for j in range(crop.height)]
            tall = [len(list(run)) for drawn, run in groupby(rows) if drawn]
            return tall[len(tall) // 2]
        form.write("MMM")
        alone = letters()
        form.write("\n".join(["MMM"] * 24))
        among = letters()
        t.shot("selected-lines")
        t.check(among == alone > 10, f"Selected lines do not cover each other ({among} of {alone} pixels show)")
        form.write("{ broken font JSON 한글")
        message = form.apply()
        t.check(message and "JSON" in message, f"Broken JSON is refused in the dialog ({message})")
        t.shot("broken-json")
    t.allow_message("Font settings")
    for changes in ({"paths": ["/missing/글꼴-없는.ttf"]}, {"features": {"bad": 1}}, {"line_height": 4.0}, {"variations": {"wght": 850}},
                    {"symbol_maps": [{"first": 55296, "last": 55300, "family": "Arial"}]}):
        message = request(t, **changes)
        t.check(message, f"{json.dumps(changes, ensure_ascii=False)} is refused ({message})")
        t.check("paths" not in changes or "글꼴-없는" in str(message), "The message names a missing file")
    t.check(config(t) == document and metrics(t, pane) == (14, 24), "The working fonts are still those")

    t.say("Cells too wide for a narrow pane")
    for name in ("dismiss-messages",):
        if t.has(name):
            t.click(name)
            t.settle()
    t.split(pane)
    t.split(t.state()["pane"])
    sizes = {p: grid(t, p) for p in t.tab_panes()}
    message = request(t, cell_width=512)
    t.check(message and "column" in message, f"They are refused, with the reason ({message})")
    if t.has("dismiss-messages"):
        t.click("dismiss-messages")
        t.settle()
    t.check({p: grid(t, p) for p in t.tab_panes()} == sizes, "Every pane keeps its grid")
    t.check(tty.received == "", f"Nothing reached the program ({tty.received!r})")
    tty.finish()
