import os

SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.


def play(t):
    alpha = t.state()["pane"]
    pid, home = t.pid(alpha), os.path.realpath(t.home / "home")
    directory = t.home / "home/pane cwd test"
    directory.mkdir()

    def split(from_pane, button="split_right"):
        before = t.tab_panes()
        t.header(from_pane, button)
        t.wait(lambda: len(t.tab_panes()) == len(before) + 1, "A pane opens", quiet=True)
        t.settle()
        return next(p for p in t.tab_panes() if p not in before)

    def pwd(tag, expected):
        path = t.home / f"pwd-{tag}"
        t.type(f"pwd -P > {path}", enter=True)
        t.wait(lambda: path.is_file() and path.read_text().strip(), f"{tag}: the shell answers", quiet=True)
        actual = path.read_text().strip()
        t.check(actual == expected, f"{tag}: the shell is in {os.path.basename(actual)!r}, expected {os.path.basename(expected)!r}")

    t.say("The first shell starts in the startup directory")
    pwd("initial", home)
    t.type(f"cd '{directory}'", enter=True)
    beta = split(alpha)
    t.type("cd /", enter=True)
    t.say("Split unfocused ALPHA: inherit its shell directory")
    split(alpha)
    pwd("origin", os.path.realpath(directory))
    t.say("Split ALPHA after its directory is deleted: use the startup directory")
    directory.rmdir()
    split(alpha, "split_down")
    pwd("fallback", home)
    t.check(t.pid(alpha) == pid, "The original shell survives every split")
    t.check(beta in t.tab_panes(), "The other pane survives")
