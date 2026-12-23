"""An agent that needs you shows in Agents and plays one sound, without the
microphone permission. The list opens by command, floats, moves and resizes by
finger, and a tap on a row goes to the agent. The agents are fakes.

Not covered: that a person can hear the sound. The emulator has no audio device,
so the case reads Android's own list of players instead."""
import re
import time

from _agents import Graph, agent, agent_row, section, tell
from _dock import carry, panel, place, widen
from _touch import Finger, command, new_tab, python, released
from phone import PACKAGE, shell

TIMEOUT = 400
OSC = r"""import sys, time
from pathlib import Path
say = lambda state: (sys.stdout.write('\x1b]7501;state=' + state + ':app=pi\x07'), sys.stdout.flush())
say('working')
print('OSC_READY', flush=True)
while not Path('GO').exists(): time.sleep(.05)
say('blocked')
time.sleep(300)
"""


def players():
    """The app's sound outputs: all it ever made, and those still open."""
    uid = re.search(r"\buid[:=](\d+)", shell("pm", "list", "packages", "-U", PACKAGE))[1]
    text = shell("dumpsys", "audio")
    made = {n for n in re.findall(rf"new player piid:(\d+) uid/pid:{uid}/", text) if f"piid:{n} event:started" in text}
    return made, set(re.findall(rf"AudioPlaybackConfiguration piid:(\d+) .*?u/pid:{uid}/", text))


def microphone():
    return "android.permission.RECORD_AUDIO: granted=true" in shell("dumpsys", "package", PACKAGE)


def play(t):
    first, home = t.state()["pane"], t.state()["tab"]
    graph = Graph(t)
    t.check(not microphone(), "The app has no microphone permission")

    def sounds(count, message):
        t.wait(lambda: len(players()[0] - before) == count, message, 15)
        t.wait(lambda: not players()[1], "Its output closes afterwards", 15)

    t.say("A fake agent starts, and another tab is in front")
    tell(graph, first, "SessionStart", "attention")
    t.wait(lambda: agent(t, first), "The app has the agent")
    new_tab(t)

    t.say("Open Agents from the command line")
    number = panel(t, "agents")
    t.action("Agents")
    t.wait(lambda: place(t, "agents") is None, "The list starts closed", quiet=True)
    t.keys("ctrl+a")
    t.type(":Agents")
    t.wait(lambda: t.state()["command"]["open"] and t.state()["command"]["rows"][0]["label"] == "Agents", "The command line finds Agents")
    x, y, w, h = t.find("command-line-input").visible
    width, height = t.state()["size"]
    t.check(x >= 0 and x + w <= width and y + h <= height, "The command line fits the screen")
    t.shot("command")
    t.keys("enter")
    t.wait(lambda: place(t, "agents"), "The command opens the list")
    t.settle(30)
    t.check(place(t, "agents")[0] == "docked", "It opens docked")

    t.say("Float it, move it and resize it")
    widen(t, 150)
    edge = t.find("dock-sidebar-edge-0").bounds[0]
    carry(t, "agents", ((edge + width) / 2 + 10, 130))  # Clear of the sidebar, however narrow the phone is.
    t.need(place(t, "agents")[0] == "floating", "A drag of its title takes it out of the dock")
    widen(t, -300)
    x, y, w, h = place(t, "agents")[1:]  # It reaches the lower edge: shorten it first.
    Finger(t, (x + w / 2, min(y + h, height - 6))).by(0, 260 - h).lift()
    t.settle(30)
    x, y, w, h = place(t, "agents")[1:]
    Finger(t, (x, y + h / 2)).by(w - 200, 0).lift()
    t.settle(30)
    start = place(t, "agents")
    carry(t, "agents", (width / 2, start[2] + 60))
    moved = place(t, "agents")
    t.check(abs(moved[1] - start[1]) + abs(moved[2] - start[2]) > 20 and abs(moved[3] - start[3]) < 2, "A finger on its title moves it")
    x, y, w, h = moved[1:]
    Finger(t, (x + w + 2, y + h + 2)).by(-40, -80).lift()
    t.settle(30)
    small = place(t, "agents")
    t.check(small[3] < w - 20 and small[4] < h - 40, f"Its corner makes it narrower and shorter ({small[3]:.0f}x{small[4]:.0f})")
    Finger(t, (small[1] + small[3] + 2, small[2] + small[4] + 2)).by(15, 20).lift()
    t.settle(30)
    large = place(t, "agents")
    t.check(large[3] > small[3] + 5 and large[4] > small[4] + 10, "And wider and taller")
    t.shot("floating")

    t.say("Tap the agent")
    x, y, w, h = agent_row(t, first)
    t.tap((x + w * .4, y + h / 2))
    t.wait(lambda: t.state()["pane"] == first and t.state()["tab"] == home, "Its tab and terminal open")
    t.check(place(t, "agents")[0] == "floating" and t.has(f"inline-title-{number}"), "The list stays open")
    t.type("x")
    t.wait(lambda: "x" in t.text(first), "Typing goes to the terminal: the list is not in the way")
    t.keys("backspace")

    t.say("The agent needs you")
    new_tab(t)
    before = players()[0]
    tell(graph, first, "UserPromptSubmit", "attention")
    t.wait(lambda: "Working" in section(t), "The list shows it working")
    tell(graph, first, "PermissionRequest", "attention")
    t.wait(lambda: "Needs you" in section(t), "The list shows that it needs you")
    sounds(1, "Android plays one sound")
    t.shot("needs-you")
    for _ in range(6):
        t.type(":", enter=True)  # Output, and with it news from the server.
        t.action("PaneStatus")  # Draws the lists again.
        time.sleep(.3)
    time.sleep(1)
    t.check(len(players()[0] - before) == 1, "Further updates do not repeat it")

    t.say("Sounds off")
    command(t, "AgentSounds")
    tell(graph, first, "UserPromptSubmit", "attention")
    t.wait(lambda: "Working" in section(t), "It works again", quiet=True)
    tell(graph, first, "PermissionRequest", "attention")
    t.wait(lambda: "Needs you" in section(t), "It needs you again", quiet=True)
    time.sleep(2)
    t.check(len(players()[0] - before) == 1, "Nothing plays")
    command(t, "AgentSounds")

    t.say("A program without a hook reports by escape code")
    new_tab(t)
    plain = t.state()["pane"]
    graph.rpc(plain, "graph.list")  # Learns the shell's access while the shell has the keyboard.
    python(t, OSC.replace("'GO'", repr(str(t.home / "go"))), "OSC_READY")
    t.wait(lambda: agent(t, plain), "The list has it")
    new_tab(t)
    (t.home / "go").touch()
    sounds(2, "It plays one sound when it needs you")
    nodes = graph.ask(plain, "graph.list")["nodes"]
    node = next(n for n in (nodes.values() if isinstance(nodes, dict) else nodes) if f"t{plain}" in (n.get("pane"), n.get("id")))
    t.check(node["provider"] == "shell", f"The server still calls it a shell ({node['provider']})")
    t.shot("both")
    t.check(not microphone(), "The app still has no microphone permission")
    t.check(PACKAGE in t.focused(), "No permission question came up")
    released(t, first)
