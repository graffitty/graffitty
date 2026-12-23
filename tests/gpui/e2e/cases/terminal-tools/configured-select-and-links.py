"""Quick Select and links with configured patterns, letters and handler, and
very small text. Ported from a Windows replay: Windows itself is not covered."""
import json
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _tty import Tty, clipboard, held  # noqa: E402

HANDLER = "import json, os, sys; name = os.environ['HOME'] + '/opened.jsonl'; open(name, 'a').write(json.dumps(sys.argv[1:]) + chr(10))"
LITERAL = "literal space $value `tick`;"
SETUP = {"client": f"""[effects]
profile = "off"
[terminal]
quick_select_defaults = false
quick_select_alphabet = "xy"
quick_select_patterns = ['ISSUE-(\\d+)']
hyperlink_patterns = ['https://allowed\\.test/[^\\s]+']
hyperlink_handler = [{json.dumps(sys.executable)}, "-c", {json.dumps(HANDLER)}, {json.dumps(LITERAL)}, "{{url}}"]
"""}


def play(t):
    tty = Tty(t)
    screen = "\x1b[2J\x1b[2;1HISSUE-123 ISSUE-456\x1b[4;1Hhttps://allowed.test/a;$x`y\x1b[5;1Hhttps://ignored.test/no\x1b[8;1H"
    tty.write(screen, "ignored.test")
    t.settle()

    t.say("Quick Select shows the configured letters on the issue numbers")
    plain = t.capture()
    t.action("QuickSelect")
    t.settle()
    picture = t.shot("labels")
    marked = [c for c in range(20) if t.changed(plain, tty.box(c, 1), picture) > .3]
    t.check(6 in marked and 16 in marked and not {0, 1, 2, 10, 11, 12} & set(marked), f"Labels stand on 123 and 456 only (cells {marked})")
    t.check(t.changed(plain, tty.box(0, 3, 30, 2), picture) < .02, "The links have no label: built-in patterns are off")
    t.type("y")
    t.soon(lambda: clipboard(t) == "123", "y, the older match, copies its digits")
    tty.got("", "It pastes nothing")
    t.action("QuickSelect")
    t.type("X")
    tty.got("456", "The uppercase label pastes the newest match")

    t.say("Ctrl+click links")
    opened = t.home / "home/opened.jsonl"
    with held(t, "ctrl"):
        t.click(tty.cell(5.5, 4.5))
        t.click(tty.cell(5.5, 3.5))
    t.wait(opened.exists, "The configured link starts the handler")
    t.wait(lambda: opened.read_text().endswith("\n"), "The handler ends", quiet=True)
    t.check([json.loads(line) for line in opened.read_text().splitlines()] == [[LITERAL, "https://allowed.test/a;$x`y"]],
            "It gets its arguments literally, for this link only")

    t.say("Very small text keeps the terminal and the program in step")
    size = lambda: t.state()["metadata"][str(tty.pane)]["font_size"]
    grid = lambda: tuple(t.state()["panes"][str(tty.pane)][k] for k in ("columns", "rows"))
    original, before = size(), grid()
    for wanted in (7, 4, 1):
        while (now := size()) > wanted:
            t.action("DecreaseFontSize")
            t.wait(lambda: size() < now, "The text gets smaller", quiet=True)
        t.check(size() == wanted, f"The text is {wanted} px")
        t.settle()
        t.check(tty.size() == grid(), f"The program and the terminal both have {grid()[0]} x {grid()[1]} cells")
    t.action("ResetFontSize")
    t.wait(lambda: size() == original and grid() == before, "The original size comes back")
    t.settle()
    t.check(tty.size() == before, "For the program too")
    tty.write(screen.replace("ISSUE-123", "RESTORED"), "RESTORED")
    t.settle()
    t.shot("restored")
    tty.got("456", "Only the deliberate paste reached the program")
    tty.finish()
