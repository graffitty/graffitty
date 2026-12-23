"""Android's own taps, the installed keyboard and Back, in the connection form.
Not covered: keyboards of phone makers."""
from _phone import Gboard, screen_texts

SETUP = {"connect": False}


def play(t):
    t.say("Open the form")
    t.tap("add-server")
    t.wait(lambda: t.has("server-field-0") and t.keyboard(), "The form and Android's keyboard open")
    t.settle_page()
    t.tap("server-field-0")
    t.settle_page()
    board = Gboard(t)
    board.look()
    board.english()

    t.say("Tap a, b and c on the keyboard")
    typed = ""
    for letter in "abc":
        # A sentence may start with a capital here.
        board.tap(letter if board.has(letter) else letter.upper())
        typed += letter
        t.wait(lambda: any(text.lower() == typed for text in screen_texts()), f"The field reads {typed}")
    t.shot("typed")

    t.say("Back hides the keyboard and keeps the form")
    t.key("BACK")
    t.wait(lambda: not t.keyboard(), "Back hides the keyboard")
    t.settle_page()
    t.check(t.has("server-form"), "The form is still open")
    t.shot("kept")
    # A person reads it from the form: tap the field again, select all and copy.
    t.tap("server-field-0")
    t.wait(t.keyboard, "A tap brings the keyboard back")
    t.settle_page()
    t.ask("clipboard", text="-")
    t.key("CTRL_LEFT", "A")
    t.key("CTRL_LEFT", "C")
    t.wait(lambda: t.ask("clipboard")["text"].lower() == "abc", "It still holds exactly abc")
