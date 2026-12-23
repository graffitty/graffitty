"""Clipboard requests that programs print, and the consent dialog."""
import base64
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _tty import Tty, clipboard, held  # noqa: E402,F401


def encoded(value):
    return base64.b64encode(value if isinstance(value, bytes) else value.encode()).decode()


def osc52(text=None, bel=False):
    """Write `text`, or ask for the clipboard's text."""
    return "\x1b]52;c;" + ("?" if text is None else encoded(text)) + ("\x07" if bel else "\x1b\\")


def config(read, write=True, more=""):
    return f'[effects]\nprofile = "off"\n[terminal]\nclipboard_read = "{read}"\nclipboard_write = {str(write).lower()}\n{more}'


def consent(t, name):
    """Wait for the dialog; the workspace behind it is dimmed."""
    t.wait(lambda: t.has("clipboard-consent"), "The clipboard dialog opens")
    t.settle()
    t.shot(name)


def answer(t, button):
    t.click(button)
    t.wait(lambda: not t.has("clipboard-consent"), f"Clicking {'Allow once' if button.endswith('allow') else 'Deny'} closes it")
