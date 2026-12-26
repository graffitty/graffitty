"""Connect all signs in to every saved server from one window. The first takes
the window and the others wait behind it, listed in the Sessions panel.

GPUI only: it has no shared scenario.

Not covered: SSH servers and verification codes."""
import runpy
import time
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
Computer, SETUP = stay["Computer"], stay["SETUP"]
add, arrives, choose, first_page, listed, servers_page, shell, workspace = (
    stay[k] for k in ("add", "arrives", "choose", "first_page", "listed", "servers_page", "shell", "workspace"))
LOCAL = stay["LOCAL"]


def play(t):
    computers = []
    try:
        for name in ("Bravo", "Charlie", "Delta"):
            computers.append(Computer(t, name))
        connect(t, *computers)
    finally:
        for computer in computers:
            computer.close()
            computer.server.__exit__(None, None, None)


def desktops(t):
    return [w for w in t.windows() if w["desktop"]]


def disconnect(t, index, computer):
    servers_page(t)
    t.click(f"server-more-{index}")
    t.wait(lambda: t.has("server-disconnect"), "Its menu opens", quiet=True)
    t.click("server-disconnect")
    t.wait(lambda: computer.lines[1] == 0, f"{computer.name} is disconnected", quiet=True)
    if not all(w["desktop"] for w in t.windows()):
        t.keys("escape")
    workspace(t)


def connect(t, *computers):
    here = shell(t)
    t.say("Save three servers, then disconnect them")
    pids = {}
    for index, computer in enumerate(computers):
        add(t, computer, index)
        t.wait(lambda: t.state()["ready"] and shell(t) not in (here, *pids.values()), f"{computer.name} opens", 20)
        pids[computer.url] = shell(t)
    choose(t, LOCAL)
    arrives(t, here, "this computer")
    for index, computer in enumerate(computers):
        disconnect(t, index, computer)

    t.say("Take a panel out into its own window")
    t.action("ResourceMonitor")
    t.wait(lambda: t.has("dock-title-3"), "Resource Monitor opens", quiet=True)
    t.settle()
    t.move(t.find("dock-title-3").at(.3))
    t.press()
    x, y, w, h = t.state()["area"]
    t.move((x + w * .45, y + h * .6), seconds=.8)
    t.settle()
    t.release()
    t.wait(lambda: len(t.windows()) == 2, "It has a window")

    t.say("Connect all")
    servers_page(t)
    t.click("connect-all")
    main = desktops(t)[0]["id"]
    t.wait(lambda: all(c.lines[1] == 1 for c in computers) and len(t.windows()) == 2, "The Servers window closes when all are connected", 20)
    t.window = main
    t.wait(lambda: all(c.lines[1] == 1 for c in computers), "Every server is connected once", 20)
    t.wait(lambda: t.state()["ready"] and shell(t) in pids.values(), "The window shows one of them", 20)
    t.check(len(desktops(t)) == 1, "There is still one window")
    t.check(len(t.windows()) == 2, "The servers behind it bring no panels of their own")
    first = shell(t)
    t.run("echo TYPED-$((40+2))", expect="TYPED-42")
    time.sleep(1)
    t.check(shell(t) == first, "The others do not take the window over")
    t.wait(lambda: all(listed(t, c.url)["sessions"] for c in computers), "The Sessions panel lists every server's session")
    t.shot("connected")
    t.action("ResourceMonitor")
    t.wait(lambda: len(t.windows()) == 1, "The panel closes", quiet=True)

    t.say("Open each one")
    for computer in computers:
        if pids[computer.url] != shell(t):
            choose(t, computer.url)
        arrives(t, pids[computer.url], computer.name)
        t.run(f"echo {computer.name}-$((40+2))", expect=f"{computer.name}-42")
    t.check(all(c.lines[1] == 1 for c in computers), "Nothing signed in twice")

    t.say("Next Session goes through every server")
    seen = [shell(t)]
    for _ in range(3):
        t.action("NextSession")
        t.wait(lambda: t.state()["ready"] and shell(t) != seen[-1], "The next session opens", 15, quiet=True)
        seen.append(shell(t))
    t.check(set(seen) == {here, *pids.values()}, "It reached this computer and all three servers")

    t.say("Connect all from a server keeps that server shown")
    choose(t, computers[0].url)
    arrives(t, pids[computers[0].url], "Bravo")
    disconnect(t, 1, computers[1])
    disconnect(t, 2, computers[2])
    servers_page(t)
    t.click("connect-all")
    workspace(t, "The Servers window closes again")
    t.wait(lambda: all(c.lines[1] == 1 for c in computers), "Every server is connected again", 20)
    time.sleep(1)
    t.check(shell(t) == pids[computers[0].url] and len(desktops(t)) == 1, "The one window still shows Bravo")
    t.run("echo STILL-$((40+2))", expect="STILL-42")
