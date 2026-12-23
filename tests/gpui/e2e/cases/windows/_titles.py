"""Pane titles with a normal or an administrator's token, in both PowerShell
versions, with shell integration on and off."""
import json

from _windows import STILL, VERSIONS, Pipe, another, quote, server
from private_windows import elevated

COMBINATIONS = [(shell, integration) for shell in VERSIONS for integration in (False, True)]


def setup():
    shell, integration = COMBINATIONS[0]
    return {"client": STILL, "shell": None, "server_config": server(shell, integration)}


def play(t, administrator):
    t.need(elevated() == administrator, f"The case itself runs {'as an administrator' if administrator else 'without administrator rights'}")
    titles(t, *COMBINATIONS[0], administrator)
    for shell, integration in COMBINATIONS[1:]:
        name = shell.removesuffix(".exe") + ("-integration" if integration else "-plain")
        with another(t, name, client=STILL, shell=None, server_config=server(shell, integration)) as other:
            titles(other, shell, integration, administrator)


def titles(t, shell, integration, administrator):
    label = f"{shell} {'with' if integration else 'without'} integration"
    t.say(f"{label}: read the shell's own facts")
    pane, seen = t.state()["pane"], []
    pid, receipt = t.pid(pane), t.home / "shell.json"

    def same(shown, expected, folder):
        if folder:  # A folder title may use either slash, and `~` for the home folder.
            home = str(t.home / "home")
            shown, expected = (v.replace("\\", "/").rstrip("/") for v in (shown.replace("~", home, 1), expected))
        return shown == expected

    def title_is(expected, message, folder=False):
        owner = lambda: t.state()["metadata"][str(pane)]["title"]
        heading = lambda: t.state()["headings"][str(pane)]
        t.soon(lambda: same(owner(), expected, folder), f"{message}: the server says {expected!r}", 15)
        if not same(owner(), expected, folder):
            t.check(False, f"It says {owner()!r}")
        t.soon(lambda: same(heading(), expected, folder), f"{message}: the pane's title bar shows it", 5)
        if not same(heading(), expected, folder):
            t.check(False, f"The title bar shows {heading()!r}")
        t.shot(f"{len(t.shots) + 1}-{message.lower().replace(' ', '-')}")
        seen.append({"step": message, "expected": expected, "server": owner(), "title_bar": heading()})

    # The first title must be right before anything is typed.
    initial = t.state()["metadata"][str(pane)]["title"]
    t.check(initial and "Administrator" not in initial and "관리자" not in initial, f"The first title is not a bare Administrator label ({initial!r})")
    fact = "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)"
    t.type(f"@{{cwd=(Get-Location).Path; version=$PSVersionTable.PSVersion.ToString(); elevated={fact}}} | ConvertTo-Json | Set-Content -Encoding UTF8 '{receipt}.tmp'; "
           f"mv '{receipt}.tmp' '{receipt}'", enter=True)
    t.wait(receipt.is_file, "The shell reports its folder, version and rights", 20)
    facts = json.loads(receipt.read_text("utf-8-sig"))
    t.check(facts["elevated"] == administrator, "It has the expected rights")
    t.check(facts["version"].startswith(VERSIONS[shell]), f"It is the expected version ({facts['version']})")

    t.say(f"{label}: titles from the folder, Windows and OSC 2")
    title_is(facts["cwd"], "Folder", True)
    t.type("[Console]::Title = 'Win32 title Ω'", enter=True)
    title_is("Win32 title Ω", "Console title")
    t.type("[Console]::Write(([char]27).ToString() + ']2;OSC title 한글' + [char]7)", enter=True)
    title_is("OSC title 한글", "OSC title")
    t.say(f"{label}: pin a title, then remove it")
    pipe = Pipe(t)
    pipe.ask(pane, "window.set_title", {"title": "Pinned title"})
    title_is("Pinned title", "Pinned")
    done = t.home / "titled"
    t.type(f"[Console]::Title = 'Underlying title'; New-Item {quote(done)} | Out-Null", enter=True)
    t.wait(done.is_file, "The program sets another title", quiet=True)
    t.settle()
    title_is("Pinned title", "Pin kept")
    pipe.ask(pane, "window.set_title", {"title": ""})
    title_is("Underlying title", "Unpinned")
    t.type("[Console]::Title = ''", enter=True)
    title_is(facts["cwd"], "Cleared", True)
    t.check(t.pid(pane) == pid, "The shell is the same process")
    (t.folder / "titles.json").write_text(json.dumps({"shell": facts, "titles": seen}, ensure_ascii=False, indent=1))

