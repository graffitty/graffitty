import os

from _touch import TOUCH, beside, new_tab, released, split

SETUP = TOUCH


def play(t):
    a, tmp = t.state()["pane"], os.path.realpath("/tmp")

    def pwd(tag, expected, message):
        path = t.home / tag
        t.type(f"pwd -P > {path}.new; mv {path}.new {path}", enter=True)
        t.wait(path.is_file, f"{tag}: the shell answers", quiet=True)
        actual = path.read_text().strip()
        t.check(actual == expected, f"{message} ({actual})")

    t.run("cd /tmp; printf 'CWD_%s\\n' READY", a, "CWD_READY")
    t.say("Tap a split button: the new shell starts in /tmp")
    b = split(t, a, beside(t))
    pwd("inherited", tmp, "The split inherits the original shell's directory")
    t.run("cd /; printf 'OTHER_%s\\n' READY", b, "OTHER_READY")
    t.say("Split the unfocused original while the other pane is in /")
    split(t, a, "split_down")
    pwd("source", tmp, "Splitting an unfocused pane uses that pane's directory")
    t.say("Focus the original, then tap +")
    t.tap(t.find(f"pane-header-{a}").at(.3))
    t.wait(lambda: t.state()["pane"] == a, "Tapping its title focuses the original")
    new_tab(t)
    pwd("tab", tmp, "A new tab inherits the focused shell's directory")
    released(t, a)
