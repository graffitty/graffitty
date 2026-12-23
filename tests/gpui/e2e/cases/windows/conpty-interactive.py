"""The ConPTY that Graffitty ships, in both PowerShell versions: colour queries,
the mouse wheel, a picture drawn with `gft terminal icat`, and two real nodes.
Not covered: a physical mouse wheel and keyboard."""
import json
from pathlib import Path
import sys

from PIL import Image

from _windows import STILL, Pipe, cell, check_conpty, quote, server, shows
from harness import address

SETUP = {"client": STILL, "shell": None, "server_config": server("pwsh.exe")}
TIMEOUT = 400
PROBE = Path(__file__).with_name("_conpty_probe.py")


def probe(t, shell, pane):
    t.say(f"Ask for colours and turn the wheel in {shell}")
    result = t.home / f"{shell}-conpty.json"
    ready, finish = Path(f"{result}.ready"), Path(f"{result}.finish")
    inside = f"& {quote(sys.executable)} {quote(PROBE)} {quote(result)}"
    t.type(f"& {shell} -NoLogo -NoProfile -Command {quote(inside)}; Write-Output ('SHELL_DONE=' + '{shell}')", enter=True)
    t.wait(ready.is_file, "The program turns on mouse reports", 30)
    t.settle()
    t.move(t.find(f"terminal-surface-{pane}").at(.5, .55))
    # One notch: more could reach the prompt after the program ends.
    t.scroll(-1, lines=True)
    t.wait(result.is_file, "The program gets its answers", 15)
    told = json.loads(result.read_text("utf-8"))
    (t.folder / result.name).write_text(json.dumps(told, indent=1))
    t.check(told["colors"], "OSC 10 and 11 are answered with colours")
    t.check(told["wheel"], "The wheel arrives as an SGR mouse report")
    finish.write_text("finish")
    shows(t, f"SHELL_DONE={shell}", "It exits back to the first shell")


def picture(t, shell, pane):
    t.say(f"Draw a picture from {shell}")
    colors = [(230, 40, 60), (40, 200, 90), (50, 90, 230)]
    image = Image.new("RGB", (300, 100))
    for i, color in enumerate(colors):
        image.paste(color, (i * 100, 0, i * 100 + 100, 100))
    path = t.home / "bands.png"
    image.save(path)
    t.type("clear", enter=True)
    t.wait(lambda: "SHELL_DONE" not in t.text(pane), "The terminal is clear", quiet=True)
    inside = f"& $env:GRAFFITTY_BIN terminal icat {quote(path)}"
    t.type(f"& {shell} -NoLogo -NoProfile -Command {quote(inside)}; Write-Output ('ICAT=' + $LASTEXITCODE)", enter=True)
    shows(t, "ICAT=0", "icat succeeds")
    t.settle()

    def bands():
        """How much of the terminal has each band's colour."""
        shot = t.pixels(t.capture(draw=True), t.find(f"terminal-surface-{pane}").visible)
        shot = shot.resize((shot.width // 2, shot.height // 2), Image.NEAREST)
        return [sum(max(abs(a - b) for a, b in zip(p, color)) < 14 for p in shot.getdata()) for color in colors]
    t.soon(lambda: min(bands()) > 500, "The terminal shows all three bands of the picture", 8)
    found = bands()
    t.check(max(found) < 1.3 * max(1, min(found)), f"The bands are equally large {found}")
    t.shot(f"icat-{shell.removesuffix('.exe')}")


def play(t):
    pane, pipe = t.state()["pane"], Pipe(t)
    pid = t.pid(pane)
    t.say("Check which ConPTY runs")
    check_conpty(t)
    for shell in ("powershell.exe", "pwsh.exe"):
        probe(t, shell, pane)
        picture(t, shell, pane)
    t.check(t.pid(pane) == pid, "The first shell is the same process")

    t.say("Start a Manual Prompt and a Scheduled Trigger")
    t.type("clear", enter=True)
    receiver = pane
    prompt = t.split(receiver)
    prompt_pid = t.pid(prompt)
    timer = t.split(receiver, "split_down")
    timer_pid = t.pid(timer)
    for node in (receiver, prompt, timer):
        pipe.rpc(node, "graph.list")
    pipe.ask(receiver, "agent.event", {"provider": "adapter", "event": "SessionStart"})
    pipe.ask(receiver, "agent.register", {"name": "Receiver", "inputs": [{"id": "in"}], "outputs": []})
    names = lambda: {n["node"]: n.get("manifest", {}).get("name") for n in pipe.rpc(receiver, "graph.list")["result"]["nodes"] if n.get("manifest")}
    inbox = lambda: [e["text"] for e in pipe.rpc(receiver, "graph.inbox")["result"]["events"]]
    t.type_into(prompt, "& $env:GRAFFITTY_BIN node manual-prompt")
    t.wait(lambda: names().get(address(prompt)) == "Manual Prompt", "Manual Prompt starts", 20)
    t.type_into(timer, "& $env:GRAFFITTY_BIN node scheduled-trigger --every 1s --text TICK")
    t.wait(lambda: names().get(address(timer)) == "Scheduled Trigger", "Scheduled Trigger starts", 20)
    for source in (prompt, timer):
        pipe.ask(source, "graph.connect", {"from": address(source), "to": address(receiver), "from_port": "out", "to_port": "in"})
    t.settle(30)
    t.shot("nodes")

    t.say("Write a prompt of two lines and send it")
    t.click(t.find(f"pane-header-{prompt}").at(.3))
    t.type("first line")
    t.keys("shift+enter")
    t.type("둘째 줄")
    t.wait(lambda: "둘째 줄" in t.text(prompt), "Shift+Enter starts a second line")
    t.check(inbox() == [], "Nothing is sent while editing")
    t.keys("enter")
    t.wait(lambda: inbox() == ["first line\n둘째 줄"], "Enter delivers both lines once")
    t.wait(lambda: "You" in t.text(prompt), "The node shows what it sent")

    t.say("Start the timer, then edit it")
    ticks = lambda: inbox().count("TICK")
    t.header(timer, "expand")  # Its status needs the height.
    t.settle(30)
    t.wait(lambda: "Paused" in t.text(timer), "The timer has room for its status", quiet=True)
    t.check("Paused" in t.text(timer) and ticks() == 0, "The timer waits for Start")
    t.click(t.find(f"pane-header-{timer}").at(.3))
    t.keys("ctrl+enter")
    t.wait(lambda: ticks() >= 2, "Ctrl+Enter starts it, and it fires every second")
    t.check("Armed" in t.text(timer), "It says that it is armed")
    t.type("x")
    t.wait(lambda: "Paused" in t.text(timer), "Editing pauses it at once")
    t.header(timer, "expand")
    t.settle(30)
    count, until = ticks(), t.home / "waited"
    t.type_into(receiver, f"Start-Sleep 3; New-Item {quote(until)}")
    t.wait(until.is_file, "Three seconds pass", 15, quiet=True)
    t.check(ticks() == count, f"Nothing more is sent ({ticks() - count} more)")

    t.say("Close the nodes")
    for node, before in ((prompt, prompt_pid), (timer, timer_pid)):
        t.click(t.find(f"pane-header-{node}").at(.3))
        t.wait(lambda: t.state()["pane"] == node, "The node has the keyboard", quiet=True)
        t.keys("ctrl+c")
        t.wait(lambda: t.text(node).rstrip().endswith(">"), "The node ends and the prompt is back", 15)
        t.type("clear; Write-Output ('SAME=' + $PID)", enter=True)
        shows(t, f"SAME={before}", "Its pane still has the same shell", node)
