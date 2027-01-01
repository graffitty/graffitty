"""One PowerShell version, checked the same way by its own case."""
import json
import subprocess
import sys

from _windows import STILL, VERSIONS, another, cell, check_conpty, program, quote, server, shows
from harness import GFT, ROOT


def setup(shell):
    return {"client": STILL, "shell": None, "server_config": server(shell)}


def version(t, shell):
    """The shell answers, and is the version and program asked for."""
    t.type("Write-Output ('VERSION=' + $PSVersionTable.PSVersion.ToString())", enter=True)
    shows(t, "VERSION=" + VERSIONS[shell], f"{shell} answers with version {VERSIONS[shell]}x")
    t.type("Write-Output ('PROGRAM=' + (Split-Path -Leaf (Get-Process -Id $PID).Path) + ' ' + $PID)", enter=True)
    shows(t, f"PROGRAM={shell} {t.pid(t.state()['pane'])}", "The pane's process is that program")


def interrupts(t, pane, pid):
    t.type("clear", enter=True)
    t.wait(lambda: "INTERRUPT" not in t.text(pane), "The terminal is clear", quiet=True)
    # Ctrl+C between two commands does nothing, so the command says when it runs.
    t.type("Write-Output ('SLEEP' + 'ING'); Start-Sleep -Seconds 60; Write-Output ('SLEPT' + 'ENOUGH')", enter=True)
    shows(t, "SLEEPING", "A long command runs", pane)
    t.keys("ctrl+c")
    # Windows drops what is typed in the instant after Ctrl+C, so wait for the prompt.
    t.wait(lambda: t.text(pane).rstrip().endswith(">"), "Ctrl+C stops it")
    t.type("Write-Output ('AFTER=' + 'INTERRUPT')", enter=True)
    shows(t, "AFTER=INTERRUPT", "The next command runs", pane)
    t.check("SLEPTENOUGH" not in t.text(pane), "The rest of the command does not run")
    t.check(t.pid(pane) == pid, "The shell is the same process")


def play(t, shell):
    pane = t.state()["pane"]
    pid = t.pid(pane)
    t.say("Check the shell's version and ConPTY")
    version(t, shell)
    check_conpty(t)

    t.say("Enter a folder with Korean, spaces and symbols in its name")
    folder = t.home / "한글 space % #"
    (folder / "inside").mkdir(parents=True)
    (folder / "before.txt").write_text("kept text\n")
    t.type("clear", enter=True)
    t.type(f"Set-Location -LiteralPath {quote(folder)}", enter=True)
    t.type("Write-Output ('CWD=' + (Get-Location).Path)", enter=True)
    shows(t, f"CWD={folder}", "PowerShell is in exactly that folder")
    t.wait(lambda: folder.name in t.state()["metadata"][str(pane)]["title"], "The pane's title follows")
    t.type("Write-Output ('UNICODE=' + '한글 Ω 😀')", enter=True)
    shows(t, "UNICODE=한글 Ω 😀", "Korean, Greek and an emoji come back unchanged")
    t.shot("unicode")

    t.say("Run a script block and a command typed over several lines")
    t.type("& { Write-Output ('BLOCK=' + 'OK') }", enter=True)
    shows(t, "BLOCK=OK", "Literal braces run a script block")
    t.type("Write-Output (\n'MULTILINE=' +\n'EDITX")
    t.keys("backspace")
    t.type("ED')", enter=True)
    shows(t, "MULTILINE=EDITED", "Several lines and Backspace give the exact output")
    t.check(t.text(pane, scrollback=True).count("MULTILINE=EDITED") == 1, "The command runs once")

    t.say("Colour replies must not end up in a program's prompt")
    script = t.home / "palette-query.json"
    script.write_text(json.dumps({"think_ms": 0, "char_ms": 0, "response": "UNMATCHED_PROMPT",
                                  "turns": [{"prompt": "palette probe", "response": "MOCK_QUERY_REPLY_OK"}]}))
    t.type(f"& $env:GRAFFITTY_BIN dev node-mock claude --config {quote(script)}", enter=True)
    shows(t, "? for shortcuts", "The mock agent starts")
    t.type("palette probe", enter=True)
    shows(t, "MOCK_QUERY_REPLY_OK", "It reads exactly the typed prompt")
    t.keys("ctrl+c")
    t.wait(lambda: t.text(pane).rstrip().endswith(">"), "Ctrl+C ends it")
    t.type("Write-Output ('MOCK=' + 'EXITED')", enter=True)
    shows(t, "MOCK=EXITED", "The shell is back")

    t.say("Interrupt a long command")
    interrupts(t, pane, pid)

    t.say("Copy a selection with Ctrl+Shift+C")
    t.type("clear", enter=True)
    t.wait(lambda: "AFTER" not in t.text(pane), "The terminal is clear", quiet=True)
    t.type("Write-Output ('COPY' + 'MARK')", enter=True)
    shows(t, "COPYMARK", "The marker is there")
    t.settle()
    row = next(i for i, line in enumerate(t.text(pane).splitlines()) if line.startswith("COPYMARK"))
    t.ask("clipboard", text="(nothing copied)")
    t.drag(cell(t, pane, .1, row + .5), cell(t, pane, 7.9, row + .5))
    t.keys("ctrl+shift+c")
    t.wait(lambda: t.ask("clipboard")["text"] == "COPYMARK", "Exactly the selected text is copied")
    t.keys("escape")
    interrupts(t, pane, pid)

    filetree(t, pane, folder)

    t.say("Run the agent hooks through this shell")
    test = {"powershell.exe": "test_windows_powershell_51_hooks", "pwsh.exe": "test_powershell_7_hooks"}[shell]
    done = subprocess.run([sys.executable, str(ROOT / "tests/platform/windows/test_windows_hooks.py"), f"WindowsHooks.{test}", "-v"],
                          env={**t.env, "GRAFFITTY_TEST_CLI": str(GFT)}, capture_output=True, text=True, errors="replace", timeout=120)
    (t.folder / "hooks.log").write_text(done.stdout + done.stderr)
    t.check(done.returncode == 0 and "ok" in done.stderr, "The hook test for this shell passes")

    t.say("Start again without shell integration")
    with another(t, "plain", client=STILL, shell=None, server_config=server(shell, False)) as plain:
        version(plain, shell)
        interrupts(plain, plain.state()["pane"], plain.pid(plain.state()["pane"]))


def filetree(t, pane, folder):
    t.say("Open the file tree from the title bar")
    t.header(pane, "filetree")
    t.wait(lambda: len(t.tab_panes()) == 2, "The tree opens", 20)
    tree = next(p for p in t.tab_panes() if p != pane)
    t.wait(lambda: "before.txt" in t.text(tree) and "inside" in t.text(tree), "It lists the folder's files", 20)
    t.check(folder.name in t.state()["metadata"][str(tree)]["title"], "Its root is the shell's folder")
    t.settle(30)
    t.shot("filetree")

    t.say("Rename a file in the tree")
    t.click(t.find(f"terminal-surface-{tree}").at(.5, .8))
    t.wait(lambda: t.state()["pane"] == tree, "The tree has the keyboard", quiet=True)
    t.type("/before\n")
    t.type("cwafter")
    t.keys("escape")
    t.type(":w\n")
    t.wait(lambda: "after" in t.text(tree), "The tree shows the new name", quiet=True)
    t.settle()
    if not (folder / "after.txt").exists():
        t.type("y")  # Fyler asks before it changes files.
    t.wait((folder / "after.txt").exists, "The file is renamed on disk")
    t.check((folder / "after.txt").read_text() == "kept text\n" and not (folder / "before.txt").exists(), "Its text is unchanged")

    t.say("Open the file in Neovim, and let the tree follow the shell")
    t.type_into(pane, f"& {quote(program(t, 'nvim'))} --clean after.txt")
    shows(t, "kept text", "Neovim shows it", pane)
    t.type(":q", enter=True)
    t.wait(lambda: "kept text" not in t.text(pane), "Neovim closes", quiet=True)
    # It keeps its root inside that folder, so go to one beside it.
    beside = t.home / "옆 folder"
    beside.mkdir()
    (beside / "beside.txt").write_text("beside\n")
    t.type(f"Set-Location -LiteralPath {quote(beside)}", enter=True)
    t.soon(lambda: beside.name in t.state()["metadata"][str(tree)]["title"] and "beside.txt" in t.text(tree), "The tree follows to another folder", 15)
    t.header(pane, "filetree")
    t.wait(lambda: t.tab_panes() == [pane], "The tree closes", 15)
    t.settle(30)
