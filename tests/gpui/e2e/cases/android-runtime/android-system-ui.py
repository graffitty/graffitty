"""Android around the app: copy and paste with another app, Back, a link opened in
Chrome, split screen, the lock screen, and airplane mode.
Not covered: a VPN app such as Tailscale, and display cutouts, which the emulator has not."""
import re
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlsplit

from _phone import INFO, KEYBOARD, PACKAGE, Gboard, adb, back, choose, leave, reachable, screen_texts, shell
from _touch import calm, cell, clipboard, grid, key, main_view, released, uncovered

from _tty import Tty

EMULATOR_ONLY = "it locks the phone, cuts its network and opens Contacts and Chrome"
SETUP = {"connect": False}
TIMEOUT = 480
CONTACTS = "com.google.android.contacts"
CHROME = "com.android.chrome"
NOTE = "English 한글 😀\nsecond line é"


def play(t):
    # The emulator's own name for this Mac: unlike adb's tunnel, airplane mode cuts it.
    t.sign_in(url=f"ws://10.0.2.2:{urlsplit(t.remote()['url']).port}")
    # After unlocking on its side, Android offers to turn the screen, with a button of
    # its own right over the app's keyboard button.
    shell("settings", "put", "secure", "show_rotation_suggestions", "0")
    try:
        around(t)
    finally:
        shell("settings", "delete", "secure", "show_rotation_suggestions", check=False)
        shell("cmd", "connectivity", "airplane-mode", "disable", check=False)
        for app in (CONTACTS, CHROME, "com.android.settings"):
            shell("am", "force-stop", app, check=False)


def around(t):
    pane = t.state()["pane"]
    program = Tty(t)

    t.say("Copy in another app, paste in the terminal")
    contact(t, NOTE)
    t.key("CTRL_LEFT", "C")
    shell("am", "force-stop", CONTACTS)
    back(t)
    board = Gboard(t).open()
    start = len(program.received)
    key(t, "paste")
    t.soon(lambda: "é" in program.received[start:], "The key strip's paste sends text", 5)
    program.write("")
    t.check(program.received[start:].replace("\r", "\n") == NOTE, f"The program gets every character ({program.received[start:]!r})")
    board.close()

    t.say("Copy in the terminal, paste in the other app")
    program.write("\x1b[2J\x1b[Hcopied_한글_😀_é here", "here")
    uncovered(t)
    at = cell(t, pane, 3, 0)
    for _ in range(2):
        t.tap(at)
        time.sleep(.06)
    t.wait(lambda: t.has("touch-selection-copy"), "A double tap selects")
    t.settle(30)
    t.tap("touch-selection-copy")
    t.wait(lambda: "copied" in clipboard(t), "The pill copies", quiet=True)
    contact(t, "old")
    t.key("CTRL_LEFT", "V")
    t.wait(lambda: "copied_한글_😀_é" in screen_texts(), "The other app gets the whole word")
    t.shot("pasted")
    shell("am", "force-stop", CONTACTS)
    back(t)

    t.say("Back closes one layer at a time")
    choose(t, INFO)
    t.wait(lambda: t.has("about-text"), "The dialog opens")
    t.key("BACK")
    t.wait(lambda: not t.has("about-text"), "Back closes it")
    t.check(PACKAGE in t.focused() and t.state()["pane"] == pane and not t.has("home-start"), "The workspace stays")
    t.settle(30)
    size = grid(t)
    board.open()
    t.key("BACK")
    t.wait(lambda: not t.keyboard() and grid(t) == size, "Back closes the keyboard")
    t.check(PACKAGE in t.focused() and not t.has("home-start"), "The workspace stays")

    link(t, program, pane)
    beside(t, program, board, size)

    t.say("Lock and unlock with the keyboard open, upright and on its side")
    for turn in (0, 1):
        t.rotate(turn)
        t.settle(30)
        board.open()
        t.key("SLEEP")
        t.wait(lambda: "mWakefulness=Awake" not in shell("dumpsys", "power"), "The screen locks", quiet=True)
        time.sleep(1)
        t.key("WAKEUP")
        shell("wm", "dismiss-keyguard")
        t.wait(lambda: PACKAGE in t.focused(), "The screen unlocks", quiet=True)
        t.wait(lambda: not t.keyboard() and not t.has("touch-keys"), "The keyboard is gone after unlocking")
        t.settle(30)
        clear(t)
        t.shot(f"unlocked-{turn}")
        types(t, program, board, "ab")
    t.rotate(0)
    t.settle(30)

    t.say("Airplane mode, and back")
    shell("cmd", "connectivity", "airplane-mode", "enable")
    time.sleep(20)  # Longer than the app waits for a silent server.
    shell("cmd", "connectivity", "airplane-mode", "disable")
    start = len(program.received)

    def answers():
        t.type("y")
        time.sleep(1)
        return "y" in program.received[start:]
    t.wait(answers, "The app connects again by itself, and typing arrives", 90)
    t.check(t.pid(pane) == program.pid, "The session is the same")
    t.shot("online")
    program.finish()
    calm(t)
    released(t, pane)


def contact(t, note):
    """Another app with this text in a field, all of it selected."""
    shell("am", "start", "-W", "-a", "android.intent.action.INSERT", "-t", "vnd.android.cursor.dir/raw_contact", "--es", "notes", note)
    box = t.wait(lambda: screen_texts().get(note), "Another app shows a text field", 20, quiet=True)
    shell("input", "tap", (box[0] + box[2]) // 2, (box[1] + box[3]) // 2)
    time.sleep(1.5)  # Its keyboard opens.
    t.key("CTRL_LEFT", "A")


def link(t, program, pane):
    t.say("Open a link in Android's browser")
    # Setup, only for this private emulator: Chrome skips its welcome pages.
    adb("shell", "echo '_ --disable-fre --no-first-run' > /data/local/tmp/chrome-command-line; am set-debug-app --persistent " + CHROME)
    visits = []

    class Site(BaseHTTPRequestHandler):
        def do_GET(self):
            visits.append((self.path, self.headers["User-Agent"]))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"The linked page")

        def log_message(self, *_):
            pass
    server = HTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_port
    adb("reverse", f"tcp:{port}", f"tcp:{port}")
    try:
        program.write(f"\x1b[2J\x1b[Hhttp://127.0.0.1:{port}/linked?x=1", "linked")
        t.tap(cell(t, pane, 5, 0), hold=.8)
        t.wait(lambda: t.has("link-menu-0"), "Holding a finger on it opens a menu")
        t.settle(30)
        t.shot("link-menu")
        t.tap("link-menu-0")
        t.wait(lambda: CHROME in t.focused(), "Android opens Chrome", 20)
        t.wait(lambda: any(path == "/linked?x=1" and "Android" in agent for path, agent in visits), "Chrome on Android asks for exactly that address", 30)
        t.shot("chrome")
    finally:
        adb("reverse", "--remove", f"tcp:{port}", check=False)
        server.shutdown()
    shell("am", "force-stop", CHROME)
    back(t)


def beside(t, program, board, size):
    t.say("Share the screen with another app")
    task = re.search(rf"taskId=(\d+): {PACKAGE}", shell("am", "stack", "list"))[1]
    shell("am", "start", "-W", "-a", "android.settings.SETTINGS")
    shell("dumpsys", "activity", "service", "SystemUIService", "WMShell", "splitscreen", "moveToSideStage", task, 0)
    t.wait(lambda: t.windows()[0]["bounds"][3] < 500, "The app has the upper half", 15)
    time.sleep(2)  # Android is still sliding the two apps into place.
    shell("input", "tap", 540, 800)
    t.wait(lambda: PACKAGE in t.focused(), "It has Android's focus", quiet=True)
    t.settle(30)
    clear(t)
    t.shot("split-screen")
    t.check(grid(t)[1] < size[1], "The terminal gives up rows")
    start = len(program.received)
    t.type("half")
    program.got("half", "It takes typing there", start)
    shell("dumpsys", "activity", "service", "SystemUIService", "WMShell", "splitscreen", "exitSplitScreen", task)
    t.wait(lambda: t.windows()[0]["bounds"][3] > 700, "It has the whole screen again", 15)
    back(t)
    main_view(t)
    t.wait(lambda: grid(t) == size, "Every row returns")


def clear(t):
    """The controls are inside the window, which is clear of Android's bars."""
    t.geometry()
    names = [KEYBOARD, "new"]
    reachable(t, *names)
    t.check(t.insets[1] + t.insets[0] + t.insets[2] > 0, f"The window leaves room for Android's bars ({[round(n) for n in t.insets]})")


def types(t, program, board, text):
    board.open()
    start = len(program.received)
    board.tap(text)
    program.got(text, "Typing arrives once", start)
    board.close()
