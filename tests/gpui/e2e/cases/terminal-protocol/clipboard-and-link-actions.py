"""Programs write and read the clipboard (OSC 52), and print links (OSC 8).
Ported from a Windows replay: Windows and its clipboard are not covered."""
import os
import signal

from _osc import Tty, answer, clipboard, config, consent, held, osc52

TEXT = "Private Unicode café 🏰 한글 4729"
SETUP = {"client": config("allow")}


def play(t):
    def restart(settings):
        """The test app's own clipboard ends with it, so fill the new one."""
        t.relaunch(client=settings)
        t.ask("clipboard", text=TEXT)

    t.say("Allowed: write, then read back")
    tty = Tty(t)
    tty.write(osc52(TEXT) + osc52(bel=True) + osc52())
    expected = osc52(TEXT, bel=True) + osc52(TEXT)
    tty.got(expected, "Both replies carry the text, each with its question's ending")
    t.check(clipboard(t) == TEXT, "The clipboard holds it")

    t.say("Writes off, then reads off")
    restart(config("allow", write=False))
    since = len(tty.received)
    tty.write(osc52("DISABLED WRITE") + osc52())
    tty.got(osc52(TEXT), "A denied write leaves the clipboard's text", since)
    restart(config("deny"))
    since = len(tty.received)
    tty.write(osc52(bel=True))
    t.settle()
    tty.got("", "A denied read gets no reply", since)
    t.check(not t.has("clipboard-consent"), "It asks nobody")

    t.say("Ask each time")
    ask = config("ask", more="open_hyperlinks = true\n")
    restart(ask)
    t.settle()
    plain = t.capture()
    tty.write(osc52(bel=True))
    consent(t, "consent")
    corner = [40, 400, 300, 60]
    light = lambda picture: sum(sum(pixel) for pixel in t.pixels(picture, corner).getdata())
    t.check(light(t.capture()) < .8 * light(plain), "The workspace behind it is dimmed")
    answer(t, "clipboard-deny")
    tty.got("", "Deny sends nothing", since)
    tty.write(osc52())
    consent(t, "consent-again")
    at = t.find("clipboard-allow").at()
    answer(t, "clipboard-allow")
    tty.got(osc52(TEXT), "Allow once sends the text once", since)
    t.click(at)
    tty.got(osc52(TEXT), "A second click there sends no more", since)

    since = len(tty.received)
    tty.write(osc52(bel=True))
    consent(t, "consent-third")
    t.say("Restart the app while its question is open")
    restart(ask)
    t.settle()
    t.check(not t.has("clipboard-consent"), "The old question is gone")
    tty.got("", "It is not answered", since)
    tty.write(osc52())
    consent(t, "consent-after-restart")
    answer(t, "clipboard-allow")
    tty.got(osc52(TEXT), "A new question works", since)

    t.say("Close a pane while its question is open")
    t.keys("cmd+t")
    second = t.wait(lambda: next((p for p in t.order() if t.state()["pane"] != tty.pane), None) and t.state()["pane"], "A second terminal opens", quiet=True)
    t.settle()
    other = Tty(t, name="other")
    t.check(other.pane == second, "The second terminal asks")
    other.write(osc52())
    consent(t, "consent-closing")
    os.kill(other.pid, signal.SIGKILL)  # The dialog covers the pane's own close button.
    t.wait(lambda: str(second) not in t.state()["panes"], "Its pane closes")
    t.wait(lambda: not t.has("clipboard-consent"), "The question closes with it")
    t.check(not other.received, "It got nothing")
    t.check(t.pid(tty.pane) == tty.pid, "The first shell lives on")

    t.say("Links")
    t.wait(lambda: t.state()["pane"] == tty.pane, "The first terminal is back", quiet=True)
    link = lambda uri, label: f"\x1b]8;;{uri}\x1b\\{label}\x1b]8;;\x1b\\"
    since = len(tty.received)
    tty.write("\x1b[2J\x1b[H" + link("https://example.invalid/actual?x=4729", "VISIBLE LABEL")
              + "\x1b[2;1Hhttps://example.invalid/plain\x1b[3;1H" + link("javascript:alert(4729)", "UNSUPPORTED") + "\x1b[4;1H", "UNSUPPORTED")
    t.settle()
    t.shot("links")
    opened = lambda: [entry for entry in t.link.ask("guard")["blocked"] if "open " in entry]
    opened()

    def click_all():
        with held(t, "ctrl"):
            for row, column in ((0, 4.5), (1, 5.5), (2, 4.5)):
                t.click(tty.cell(column, row + .5))
                t.settle()
        return opened()
    found = click_all()
    t.check(found == ["open https://example.invalid/actual?x=4729", "open https://example.invalid/plain"],
            f"Ctrl+click opens a label's real target and a plain link, never javascript ({found})")
    restart(config("ask", more="open_hyperlinks = false\n"))
    t.settle()
    found = click_all()
    t.check(not found, f"With link opening off, nothing opens ({found})")
    tty.got("", "The program gets no bytes from the links", since)
    tty.finish()
