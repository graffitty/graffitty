"""Korean, English and emoji from the real keyboard, in the terminal and in a form,
upright and on its side. A program inside the terminal records every byte, so
unfinished letters sent as text would show. Not covered: keyboards of phone makers."""
from _phone import SERVERS, Gboard, add_korean, choose, full_height, reachable, screen_texts, shell
from _touch import calm, grid, inside, main_view, released

from _tty import Tty

TIMEOUT = 400


def play(t):
    add_korean(t)
    pane = t.state()["pane"]
    version = next(line.strip() for line in shell("dumpsys", "package", "com.google.android.inputmethod.latin").splitlines() if "versionName" in line)
    t.say(f"Android {shell('getprop', 'ro.build.version.release').strip()}, Gboard {version.split('=')[1][:12]}")
    size = grid(t)
    program = Tty(t)
    board = Gboard(t).open()
    t.check("InputMethodPicker" not in t.focused() and t.has("touch-keys"), "The keyboard button opens the keyboard, not a chooser")

    t.say("Compose Korean, correct a syllable, then English")
    board.korean()
    board.tap("ㅎㅏㄴㄱㅡㄹ")
    t.shot("composing")
    board.tap("⌫ㄹ ")
    program.got("한글 ", "한글, its last letter typed again, and a space")
    start = len(program.received)
    board.tap("ㅎㅏㄴㄱㅡㄹ⏎")
    program.got("한글\r", "한글 and Enter", start)
    board.english()
    start = len(program.received)
    board.tap("hi ")
    program.got("hi ", "English", start)

    t.say("An emoji")
    start = len(program.received)
    t.tap(board.has(","), hold=1)  # With two languages the emoji key is under the comma.
    face = t.wait(lambda: t.keyboard_keys().get("😀"), "The keyboard shows its emoji")
    t.shot("emoji")
    t.tap(face)
    program.got("😀", "The emoji, once", start)
    board.close()
    full_height(t, size, "Every row returns")

    t.say("On its side")
    t.rotate(1)
    main_view(t)
    wide = grid(t)
    board.open()
    main_view(t)
    keys = t.find("touch-keys").bounds
    t.wait(lambda: grid(t)[1] < wide[1], "The terminal gives up rows for the keyboard")
    t.settle(30)
    x, y, w, h = t.box(pane)
    t.check(t.has(f"pane-header-{pane}") and y >= 0 and y + h <= keys[1] + 1, "Its title and rows are above the key strip")
    t.shot("side")
    board.korean()
    start = len(program.received)
    board.tap("ㄱㅏ ")
    program.got("가 ", "Korean on its side", start)
    board.english()
    board.close()
    full_height(t, wide, "Every row returns")
    t.rotate(0)
    t.settle(30)
    main_view(t)
    t.wait(lambda: grid(t) == size, "Upright again, the terminal has its first size")

    t.say("Compose in the connection form")
    choose(t, SERVERS)
    t.wait(lambda: t.has("add-server"), "The server list opens", quiet=True)
    t.settle_page()
    t.tap("add-server")
    t.wait(lambda: t.has("server-field-0") and t.keyboard(), "The form and the keyboard open", quiet=True)
    t.settle_page()
    t.tap("server-field-0")
    t.settle_page()
    board.look()
    board.korean()
    board.tap("ㅎㅏㄴㄱㅡㄹ⌫ㄹ ")
    t.wait(lambda: any(text.strip() == "한글" for text in screen_texts()), "The field reads 한글")
    t.shot("form")
    board.english()
    reachable(t, "server-save", "server-back")
    t.key("BACK")
    t.wait(lambda: not t.keyboard(), "Back hides only the keyboard")
    t.check(t.has("server-form"), "The form stays")
    t.settle_page()
    t.tap("server-back")
    t.wait(lambda: t.has("home-start"), "The form closes", quiet=True)
    t.settle_page()
    start = len(program.received)
    t.tap("home-start")
    t.wait(lambda: not t.has("home-start"), "The workspace returns", quiet=True)
    t.settle(30)

    t.say("The terminal takes the keyboard again, twice")
    for word in ("ㄴㅏ", "ㄷㅏ"):
        board.open()
        board.korean()
        board.tap(word + " ")
        board.english()
        board.close()
        t.check(pane in t.tab_panes(), "Back leaves the workspace open")
    program.got("나 다 ", "Only the terminal's words", start)
    calm(t)
    released(t, pane)

