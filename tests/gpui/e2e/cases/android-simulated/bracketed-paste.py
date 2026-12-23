"""Not covered here: pasting an image or files. The test connection's clipboard
holds text only (`clipboard` in frontends/gpui/src/e2e.rs)."""
from _touch import TOUCH, calm, clipboard, python, released

SETUP = TOUCH
TEXT = "first 한글\nsecond 😀"
READER = r"""
import os, termios, tty
old = termios.tcgetattr(0)
try:
    tty.setraw(0)
    os.write(1, b'\x1b[?2004hPASTE_READY\r\n')
    data = b''
    while not data.endswith(b'AFTER_PASTE'):
        data += os.read(0, 4096)
    want = b'\x1b[200~' + 'first 한글\nsecond 😀'.encode() + b'\x1b[201~AFTER_PASTE'
    os.write(1, b'PASTE_MATCH\r\n' if data == want else b'PASTE_WRONG ' + repr(data).encode() + b'\r\n')
finally:
    os.write(1, b'\x1b[?2004l')
    termios.tcsetattr(0, termios.TCSANOW, old)
"""


def play(t):
    pane = t.state()["pane"]
    for way in ("the shortcut", "the Paste command"):
        t.say(f"Paste two lines with {way}")
        t.type("clear", enter=True)
        t.wait(lambda: "PASTE_" not in t.text(pane), "The screen is clear", quiet=True)
        python(t, READER, "PASTE_READY")
        clipboard(t, TEXT)
        t.keys("ctrl+shift+v") if way == "the shortcut" else t.menu("Paste")
        t.type("AFTER_PASTE")
        t.wait(lambda: "PASTE_MATCH" in t.text(pane) or "PASTE_WRONG" in t.text(pane), "The program receives it")
        t.check("PASTE_MATCH" in t.text(pane), "Text, newline and one pair of markers are exact, and typing follows")
        t.shot(way.split()[-1])
        calm(t)
    t.type("echo RAN-$((40+2))", enter=True)
    t.wait(lambda: "RAN-42" in t.text(pane), "The shell works again")
    t.check("second" not in t.text(pane).split("RAN-42")[1], "No pasted line ran as a command")
    released(t, pane)
