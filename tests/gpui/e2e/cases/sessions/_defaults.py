"""The Session Defaults dialog, and what a new shell really got."""
import json

# Ids of the dialog's fields, in the order of `SessionField` (rename.rs).
FIELDS = ("shell", "arguments", "directory", "scrollback", "kitty_storage", "kitty_upload", "environment")
APPLIED = "Defaults applied to future local sessions."


class Defaults:
    """Open it with `with Defaults(t) as dialog:`; it is cancelled at the end."""
    def __init__(self, t):
        self.t = t

    def __enter__(self):
        t = self.t
        t.menu("Session Defaults…")
        t.wait(lambda: t.state()["editor"], "Session Defaults opens", quiet=True)
        t.wait(lambda: t.elements("editor-panel"), "It is painted", quiet=True)
        self.active = "environment"  # It starts there.
        return self

    def __exit__(self, kind, *_):
        if kind is None:
            self.t.click("cancel-rename")
            self.t.wait(lambda: not self.t.state()["editor"], "Session Defaults closes", quiet=True)

    def show(self, name):
        """Scroll until a control is in view."""
        t = self.t
        for _ in range(30):
            panel = t.find("editor-panel").visible
            found = next((e for e in t.elements() if e.name == name), None)  # Those out of view too.
            if found and found.shown and found.visible[3] >= min(found.bounds[3], panel[3]) - 1:
                return found
            t.move((panel[0] + panel[2] / 2, panel[1] + panel[3] / 2))
            above = found and found.bounds[1] < panel[1]
            t.scroll(60 if above else -60)
            t.settle()
        t.need(False, f"{name} can be scrolled into view")

    def value(self, name):
        """What a field holds."""
        t = self.t
        if self.active != name:
            t.click(self.show(f"session-field-{FIELDS.index(name)}"))
            self.active = name
        return t.state()["editor"]["text"]

    def fill(self, **values):
        t = self.t
        for name, text in values.items():
            self.value(name)
            t.keys("cmd+a")
            t.keys("backspace")
            t.type(text)
            t.wait(lambda: t.state()["editor"]["text"] == text, f"{name} holds {text!r}", quiet=True)

    def press(self, name):
        self.t.click(self.show(name))

    def apply(self):
        """Press Apply; returns what the dialog says."""
        t = self.t
        t.click("submit-editor")
        t.wait(lambda: t.state()["editor"]["message"], "The dialog answers", quiet=True)
        return t.state()["editor"]["message"]


def receipt(t, before=""):
    """What a child of the focused shell finds, after `before`."""
    script, out = t.home / "receipt.py", t.home / "receipt.json"
    script.write_text("import json,os,sys\nopen(sys.argv[1],'w').write(json.dumps(dict(cwd=os.getcwd(), parent=os.getppid(), "
                      "size=list(os.get_terminal_size(0)), env=dict(os.environ))) + '\\n')\n")
    out.unlink(missing_ok=True)
    t.type(f'{before}LOGIN=$([[ -o login ]] && echo on || echo off) ZSH=$ZSH_VERSION /usr/bin/python3 "{script}" "{out}"', enter=True)
    t.wait(lambda: out.exists() and out.read_text().endswith("\n"), "The shell answers", quiet=True)
    return json.loads(out.read_text())


def quiet_zsh(t):
    """A startup folder for zsh: the system's own prompt holds the computer's name."""
    folder = t.home / "zsh"
    folder.mkdir(exist_ok=True)
    (folder / ".zshrc").write_text("PS1='$ '\n")
    return folder
