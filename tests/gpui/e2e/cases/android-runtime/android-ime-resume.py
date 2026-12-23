"""Korean survives a visit to the keyboard's settings, to Home and to the lock screen,
and typing reaches the program at once. Not covered: Samsung Keyboard and SwiftKey,
which the emulator does not have."""
import time
from urllib.parse import urlsplit

from _phone import KEYBOARD, SETTINGS, Gboard, add_korean, back, full_height, leave
from _touch import Relay, grid, key, key_look, main_view, released
from phone import PACKAGE, adb, shell

from _tty import Tty

EMULATOR_ONLY = "it locks the phone"
SETUP = {"connect": False}
TIMEOUT = 480


def play(t):
    # Through a relay, so that the connection can break later.
    relay = Relay(urlsplit(t.remote()["url"]).port)
    adb("reverse", f"tcp:{relay.port}", f"tcp:{relay.port}")
    try:
        add_korean(t)
        t.sign_in(url=f"ws://127.0.0.1:{relay.port}")
        typed(t, relay)
    finally:
        adb("reverse", "--remove", f"tcp:{relay.port}", check=False)
        relay.close()


def typed(t, relay):
    main_view(t)
    pane, size = t.state()["pane"], grid(t)
    program = Tty(t)
    board = Gboard(t).open()
    rest = {name: key_look(t, name) for name in ("ctrl", "alt", "shift")}

    t.say("Compose 한글 and correct its last letter")
    board.korean()
    board.tap("ㅎㅏㄴㄱㅡㄹ⌫ㄹ ")
    program.got("한글 ", "The composed word")
    t.tap(KEYBOARD)
    full_height(t, size, "The keyboard button closes the keyboard: the terminal fills the height")
    t.settle(30)
    board.open()

    t.say("Visit Gboard's settings and come back")
    shell("am", "start", "-W", "-n", SETTINGS)
    t.wait(lambda: "SettingsActivity" in t.focused(), "The keyboard's settings are in front")
    time.sleep(1)
    returned(t, size)
    start = len(program.received)
    board.open()
    board.korean()
    board.tap("ㅎㅏㄴㄱㅡㄹ ")
    program.got("한글 ", "Whole syllables again, no loose letters", start)

    t.say("Home and the lock screen, five times, in the middle of a word")
    for cycle in range(5):
        start = len(program.received)
        board.korean()
        board.tap("ㅎㅏㄴㄱ")
        key(t, "ctrl")
        t.wait(lambda: key_look(t, "ctrl") != rest["ctrl"], "Ctrl is held", quiet=True)
        if cycle % 2:
            t.key("SLEEP")
            t.wait(lambda: "mWakefulness=Awake" not in shell("dumpsys", "power"), "The screen locks", quiet=True)
            time.sleep(1)
            t.key("WAKEUP")
            shell("wm", "dismiss-keyguard")
            t.wait(lambda: PACKAGE in t.focused(), "The screen unlocks", quiet=True)
        else:
            leave(t)
            time.sleep(1)
        returned(t, size, cycle + 1)
        # What happens to the unfinished ㄱ is up to the keyboard. 한 was finished.
        program.write("")
        before = program.received[start:]
        t.check(before in ("한", "한ㄱ"), f"The finished syllable arrived once ({before!r})")
        start = len(program.received)
        board.open()
        t.check(all(key_look(t, name) == look for name, look in rest.items()), "The Ctrl that was held is released")
        board.english()
        word = "abcde"[cycle] * 2
        board.tap(word)
        program.got(word, "One tap opens the keyboard, and a new word arrives once", start)
        if cycle == 0:
            t.shot("after-home")
        if cycle < 4:
            continue
        board.close()
        full_height(t, size, "Back closes the new keyboard")

    t.say("Lose the connection with the keyboard open")
    board.open()
    relay.cut()
    time.sleep(1)
    relay.open = True
    start = len(program.received)
    t.wait(lambda: relay.links and t.state()["ready"], "The app reconnects", 40)
    t.settle(30)
    t.check(len(t.elements("touch-keys")) == 1, "There is one key strip")
    strip, bottom = t.find("touch-keys").bounds, t.windows()[0]["bounds"][3]
    height = keyboard_top(t)
    t.check(abs(strip[1] + strip[3] - height) < 3, f"It sits on the keyboard ({strip[1] + strip[3]:.0f} and {height:.0f} of {bottom:.0f})")
    t.shot("reconnected")
    board.tap("k")
    program.got("k", "A key arrives once after reconnecting", start, 10)

    immediate(t, board, program)
    board.close()
    full_height(t, size, "Every row returns")
    released(t, pane)


def returned(t, size, cycle=0):
    back(t)
    # The whole height returns, and nothing is left of the keyboard.
    t.wait(lambda: not t.keyboard() and not t.has("touch-keys") and grid(t) == size, f"Return {cycle}: the old keyboard and its space are gone" if cycle else "The old keyboard and its space are gone")
    t.settle(30)


def keyboard_top(t):
    """Where Android's keyboard starts, in window points."""
    t.geometry()
    return t.windows()[0]["bounds"][3]


def immediate(t, board, program):
    t.say("Letters arrive at once, without Space")
    start = len(program.received)
    said = ""
    for letter in "hello":
        board.tap(letter)
        said += letter
        t.wait(lambda: program.received[start:] == said, f"{said} has arrived")
    board.tap(" ")
    program.got("hello ", "Space does not send the word again", start)

    t.say("Backspace in a word")
    start = len(program.received)
    board.tap("hel⌫l")
    program.got("hel\x7fl", "One letter deleted and typed again", start)

    t.say("A Korean word, its last letter corrected, and a shifted ㅆ")
    board.tap(" ")
    board.korean()
    start = len(program.received)
    # A lone ㄱ can still join 한 on a 10-key layout: its vowel starts the next syllable.
    board.tap("ㅎㅏㄴㄱㅡ")
    t.wait(lambda: program.received[start:] == "한", "한 is sent when the next syllable starts; 그 waits")
    t.shot("composing")
    board.tap("ㄹ⌫ㄹ ")
    program.got("한글 ", "Every syllable once", start)
    start = len(program.received)
    board.tap("⇧")
    board.look()
    double = board.has("쌍시옷", "ㅆ")
    t.need(double, f"Shift shows ㅆ ({', '.join(board.keys)})")
    t.tap(double)
    board.look()
    board.tap("ㅏ ")
    program.got("싸 ", "Shift and ㅆ", start)
    board.english()

    t.say("Ctrl on the strip with c, u and d, then x and a space")
    start = len(program.received)
    for letter in "cud":
        key(t, "ctrl")
        board.tap(letter)
    board.tap("x ")
    program.got("\x03\x15\x04x ", "Exactly those five bytes", start)
