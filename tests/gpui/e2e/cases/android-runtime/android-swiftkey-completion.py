"""Compose 한글 and press Right at once: the shell gets the whole word first, so its
suggestion 한글잘됨 is accepted. Run with Gboard, the emulator's keyboard.
Not covered: SwiftKey itself, which the emulator does not have and which sends its
text in another way. That needs a phone with SwiftKey."""
from _phone import Gboard, add_korean
from _touch import calm, key, released
from harness import Test

# What zsh-autosuggestions does on Right: the typed text grows to the suggestion.
ZSH = """wanted=한글잘됨
accept() { [[ $wanted == $BUFFER* ]] && BUFFER=$wanted; CURSOR=$#BUFFER; print -r -- $BUFFER >> %s }
zle -N accept; bindkey '^[[C' accept; bindkey '^[OC' accept; PS1='zsh> '
"""


def play(t):
    add_korean(t)
    pane = t.state()["pane"]
    got, start = t.home / "buffer", t.home / "zsh"
    start.mkdir()
    (start / ".zshrc").write_text("unsetopt global_rcs\n" + ZSH % got)
    Test.type(t, f"ZDOTDIR={start} LANG=en_US.UTF-8 zsh -d -i", enter=True)
    t.wait(lambda: "zsh>" in t.text(pane), "A zsh with one suggestion is ready", 20)
    board = Gboard(t).open()
    board.korean()
    for count, word in enumerate(("한글", "한", "한글"), 1):
        t.say(f"{word}, then Right while its last syllable is still open")
        board.tap({"한글": "ㅎㅏㄴㄱㅡㄹ", "한": "ㅎㅏㄴ"}[word])
        key(t, "right")
        t.wait(lambda: got.is_file() and len(got.read_text().splitlines()) == count, "The shell gets the key")
        buffer = got.read_text().splitlines()[-1]
        t.check(buffer == "한글잘됨", f"The command line is the whole suggestion ({buffer!r})")
        t.shot(f"accepted-{count}")
        key(t, "ctrl")
        board.english()
        board.tap("u")  # Ctrl+U empties the line.
        t.wait(lambda: "한글" not in t.text(pane).splitlines()[-1], "The line is empty again", quiet=True)
        board.korean()
    board.english()
    board.close()
    t.type("exit", enter=True)
    calm(t)
    released(t, pane)
