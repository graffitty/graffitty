"""Steps shared by the Android cases: the real keyboard app, and leaving the app."""
import re
import sys
import time
import xml.etree.ElementTree as xml
from pathlib import Path

from phone import PACKAGE, SERIAL, adb, shell

from _touch import KEYBOARD, grid

for suite in ("integration", "chromium"):
    sys.path.append(str(Path(__file__).parents[1] / suite))

GBOARD = "com.google.android.inputmethod.latin"
SETTINGS = f"{GBOARD}/com.google.android.apps.inputmethod.latin.preference.SettingsActivity"
# Gboard names Korean keys by the letter's own name.
LETTERS = dict(zip("ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡ",
                   "비읍 지읒 디귿 기역 시옷 요 여 야 애 에 미음 니은 이응 리을 히읗 오 어 아 이 키읔 티읕 치읓 피읖 유 우 으".split()))
NAMES = {" ": ("Space", "스페이스"), "⌫": ("Delete", "삭제"), "⏎": ("Enter", "입력"), "⇧": ("Shift",), **{k: (v,) for k, v in LETTERS.items()}}


class Gboard:
    """The emulator's own keyboard app, tapped key by key. Finding the keys takes
    seconds, so they are looked up once per layout."""
    def __init__(self, t):
        self.t, self.keys = t, None

    def open(self):
        """Tap the app's keyboard button, and start in English."""
        t = self.t
        if not t.keyboard():
            t.tap(KEYBOARD)
            t.wait(lambda: t.keyboard() and t.has("touch-keys"), "The keyboard button opens Android's keyboard and the key strip")
        calm(t)
        self.look()
        if "히읗" in self.keys:
            self.language()
        return self

    def look(self):
        self.t.wait(lambda: self.read(), "The keyboard's keys are listed", 20, quiet=True)

    def read(self):
        self.keys = self.t.keyboard_keys()
        return "Space" in self.keys or "스페이스" in self.keys

    def has(self, *labels):
        return next((self.keys[label] for label in labels if label in self.keys), None)

    def tap(self, text):
        """Tap the keys of `text`: letters, ` `, ⌫, ⏎ and ⇧."""
        for char in text:
            key = self.has(*NAMES.get(char, (char, char.upper())))  # Shift is on in an empty field.
            if not key:
                self.t.need(False, f"The keyboard has a {char} key ({', '.join(self.keys)})")
            self.t.overlay.key(char)
            self.t.tap(key)
            time.sleep(.06)  # A quick typist.

    def page(self, *labels, hold=.05):
        """Tap a key that shows other keys, such as `Symbol keyboard`."""
        key = self.has(*labels)
        self.t.need(key, f"The keyboard has {labels[0]}")
        self.t.tap(key, hold=hold)
        time.sleep(.4)
        self.look()

    def language(self):
        """Tap the globe key. On a busy Mac a tap can last long enough to open the
        keyboard's own list of languages: close it and tap again."""
        before = "히읗" in self.keys
        for _ in range(3):
            key = self.has("Next language", "다음 언어")
            time.sleep(.6)  # Gboard ignores this key right after a letter.
            self.t.tap(key)
            time.sleep(.4)
            if not self.read():
                self.t.key("BACK")
                self.look()
            if ("히읗" in self.keys) != before:
                return
        self.t.need(False, "The keyboard changes its language")

    def korean(self):
        """Switch to the Korean 두벌식 layout."""
        if "히읗" not in self.keys:
            self.language()
        self.t.need("히읗" in self.keys, "The Korean layout is shown")

    def english(self):
        if "히읗" in self.keys:
            self.language()

    def close(self):
        self.t.key("BACK")
        self.t.wait(lambda: not self.t.keyboard() and not self.t.has("touch-keys"), "Back hides the keyboard and the key strip")
        self.t.settle(30)


def screen_texts():
    """The texts of the app in front, with their boxes in display pixels."""
    shell("uiautomator", "dump", "/data/local/tmp/screen.xml", timeout=30, check=False)
    found = {}
    for node in xml.fromstring(adb("exec-out", "cat", "/data/local/tmp/screen.xml")).iter("node"):
        text = node.get("text") or node.get("content-desc")
        if text:
            found.setdefault(text, list(map(int, re.findall(r"-?\d+", node.get("bounds")))))
    return found


def press(t, text, seconds=10):
    """Tap a text in another app."""
    box = t.wait(lambda: screen_texts().get(text), f"{text} is on screen", seconds, quiet=True)
    shell("input", "tap", (box[0] + box[2]) // 2, (box[1] + box[3]) // 2)
    time.sleep(.6)  # The page slides in.


def add_korean(t):
    """Setup: English and Korean in Gboard. It keeps them for the next case."""
    if ";" in shell("settings", "get", "secure", "enabled_input_methods").split(":")[0].partition(";")[2]:
        return
    if SERIAL:  # Its owner's keyboard keeps its languages.
        t.need(False, "Gboard on this phone has Korean: add it in Gboard's settings first")
    t.say("Setup: add Korean in the keyboard's settings")
    shell("am", "start", "-W", "--activity-clear-task", "-n", SETTINGS)
    for text in ("Languages", "Add keyboard", "Search language"):
        press(t, text)
    shell("input", "text", "Korean")
    press(t, "한국어")
    press(t, "Done")
    t.wait(lambda: "한국어, 두벌식" in screen_texts(), "Gboard has the Korean 두벌식 layout")
    back(t)


def leave(t, how="HOME"):
    t.key(how)
    t.wait(lambda: PACKAGE not in t.focused(), "The app is left", quiet=True)


def back(t):
    """Bring the app to the front again; it must answer."""
    t.start_app()
    t.link = t.wait(t._connect, "The app answers again", 20, quiet=True)


def pid():
    return shell("pidof", PACKAGE, check=False).strip()


def full_height(t, size, message):
    """The workspace has all its rows again, down to the bottom of the window."""
    t.wait(lambda: grid(t) == size and not t.has("touch-keys"), message)


# Rows of the floating menu: (its icon, the row). Each case checks what the row did.
FIT_PANE, SERVERS, INFO = (3, 11), (4, 7), (5, 0)


def choose(t, entry):
    """Tap the floating menu open, then its icon, then a row. Every target must be on screen."""
    group, row = entry
    names = ["expand-menu", f"menu-group-{group}", f"main-menu-{row}"]
    if t.has("collapse-menu"):
        names.pop(0)
    for name in names:
        t.wait(lambda: t.has(name), f"The menu shows {name}", quiet=True)
        reachable(t, name)
        t.tap(name)


def reachable(t, *names):
    """Each target is whole inside the app's window, clear of the system bars."""
    width, height = t.windows()[0]["bounds"][2:]
    for name in names:
        x, y, w, h = t.find(name).bounds
        t.check(x >= -.5 and y >= -.5 and x + w <= width + .5 and y + h <= height + .5, f"{name} is whole on screen")


def calm(t):
    """End the typing effect."""
    t.action("SettleEffects")
    return still(t)


def still(t, seconds=40):
    """Wait until the view is still to the eye. On a busy Mac the camera eases on by
    thousandths of a point for a minute more."""
    last, since, end = None, time.monotonic(), time.monotonic() + seconds
    while time.monotonic() < end:
        state = t.state()
        view = state["view"] or {}
        now = [state["pane"], *map(str, state["rects"].values())], [view.get("x", 0), view.get("y", 0), view.get("scale", 0) * 400]
        if state["moving"] or not last or now[0] != last[0] or max(abs(a - b) for a, b in zip(now[1], last[1])) > .3:
            last, since = now, time.monotonic()
        elif time.monotonic() - since > .5:
            return state
        time.sleep(.05)
    t.need(False, f"The view is still within {seconds} s")


def main_view(t):
    """Go to Main View. Its command goes back to the last view when already there."""
    for last in (False, True):
        state = calm(t)
        view = state["view"]
        if abs(view["scale"] - 1) < .002 and abs(view["x"] - state["area"][0]) < 1 and abs(view["y"]) < 1:
            return state
        t.need(not last, f"The view is Main View ({view})")
        t.action("FitToMainView")
        t.wait(lambda: t.state()["view"] != view, "The view moves", quiet=True)
