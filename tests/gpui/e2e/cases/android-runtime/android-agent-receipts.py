"""A phone and a computer on one server agree on whether you have seen that an
agent finished: a look on either clears the mark on both, and a computer that
joins later does not bring it back. The agent is a fake.

The computer is this Mac's app without a window.

Not covered: a receipt that arrives late or is lost with the connection, which the
app's unit tests cover."""
from _agents import Graph, agent, agent_row, dot, section, tell, unread
from _dock import widen
from _touch import new_tab, released

TIMEOUT = 400


def seen(t, pane):
    return (agent(t, pane).get("attention") or {}).get("seen")


def open_list(app):
    """The list starts as a narrow rail without headings: drag it open with the mouse."""
    x, y = app.find("dock-sidebar-edge-0").at(.5, .4)
    app.drag((x, y), (x + 200, y), seconds=.5)
    app.settle(30)


def play(t):
    first, home = t.state()["pane"], t.state()["tab"]
    shell = t.pid(first)
    graph = Graph(t)
    remote, last = t.remote(), None

    def finish():
        """The agent works, then stops; both clients must show it as unread."""
        tell(graph, first, "UserPromptSubmit", "receipts")
        t.wait(lambda: "Working" in section(t), "The phone shows the agent working", quiet=True)
        tell(graph, first, "Stop", "receipts")
        for name, client in (("phone", t), ("computer", pc)):
            t.wait(lambda: seen(client, first) is False, f"The {name} has an unread turn")
            t.wait(lambda: "Done" in section(client) and unread(client, first) and dot(client, home), f"The {name} marks its row and its tab")
        events = [agent(client, first)["attention"]["event"] for client in (t, pc)]
        t.check(events[0] == events[1], "Both mean the same event")
        return events[0]

    def cleared(client, name):
        t.wait(lambda: seen(client, first), f"The {name} knows it was seen", 15)
        # The heading stays while you are in that terminal, so that the row does not jump away.
        t.wait(lambda: not unread(client, first) and not dot(client, home), f"The {name} clears its row and its tab")

    t.say("The agent runs in the first tab, and another is in front")
    tell(graph, first, "SessionStart", "receipts")
    t.wait(lambda: agent(t, first), "The phone has the agent")
    other = new_tab(t)
    elsewhere = t.state()["pane"]
    widen(t, 150)
    with t.guest("computer", remote["url"], remote["token"]) as pc:
        t.wait(lambda: agent(pc, first), "The computer has the agent")
        if pc.state()["tab"] != other:
            pc.select_tab(pc.order().index(other))
        open_list(pc)

        t.say("Seen on the phone")
        event = finish()
        t.shot("unread")
        pc.shot("unread")
        x, y, w, h = agent_row(t, first)
        t.tap((x + w * .4, y + h / 2))
        t.wait(lambda: t.state()["pane"] == first, "A tap on the row opens the agent")
        cleared(t, "phone")
        cleared(pc, "computer")
        t.check(agent(pc, first)["attention"]["event"] == event, "It is that event that was seen")
        t.check(pc.state()["tab"] == other, "The computer stays where it was")
        t.shot("read")

        t.say("Seen on the computer")
        t.tap(t.find(f"tab-{other}").at(.3))
        t.wait(lambda: t.state()["pane"] == elsewhere, "The phone looks away")
        t.wait(lambda: "Done" not in section(t), "The row leaves the finished ones")
        t.settle(30)
        t.check(finish() != event, "The next turn is a new event")
        pc.select_tab(pc.order().index(home))
        cleared(pc, "computer")
        cleared(t, "phone")
        t.check(t.state()["pane"] == elsewhere, "The phone stays in its other terminal")
        last = agent(t, first)["attention"]["event"]
        t.shot("read-elsewhere")

    t.say("A computer that joins later")
    with t.guest("late", remote["url"], remote["token"]) as late:
        t.wait(lambda: agent(late, first), "It has the agent")
        t.check(seen(late, first) and agent(late, first)["attention"]["event"] == last, "It knows at once that the turn was seen")
        open_list(late)
        t.check("Done" not in section(late) and not unread(late, first) and not dot(late, home), "It marks neither the row nor the tab")
        t.check(seen(t, first), "The phone has no new mark either")
        late.shot("late")
    t.check(t.pid(first) == shell, "The first terminal kept its shell")
    released(t, first)
