"""`gft mcp`, as an agent in a pane runs it, types in a real terminal and reads it.
It reaches terminals of every session on this server, as the tool says, but
not a Chromium pane of another session, and nothing without a pane's access.

GPUI only: it has no shared scenario."""
import json
import subprocess
import sys
from pathlib import Path

from _graph import Graph

from harness import GFT

sys.path.append(str(Path(__file__).parents[1] / "sessions"))
from _apps import new_session  # noqa: E402

SETUP = {"client": '[effects]\nprofile = "off"\n'}


class Mcp:
    """One MCP connection over standard input and output."""
    def __init__(self, t, env):
        self.t, self.count = t, 0
        self.process = subprocess.Popen([str(GFT), "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def send(self, method, params=None, answered=True):
        self.count += answered
        message = {"jsonrpc": "2.0", "method": method, "params": params or {}, **({"id": self.count} if answered else {})}
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()
        if answered:
            reply = json.loads(self.process.stdout.readline())
            self.t.need(reply["id"] == self.count and "result" in reply, f"MCP answers {method}")
            return reply["result"]

    def call(self, method, **params):
        """The tool's answer, and whether it is an error."""
        done = self.send("tools/call", {"name": "workspace_chromium", "arguments": {"method": method, "params": params}})
        return json.loads(done["content"][0]["text"]), done["isError"]

    def close(self):
        self.process.stdin.close()
        return self.process.wait(10)


def play(t):
    graph, own = Graph(t), t.state()["pane"]
    beside = t.split(own)
    home = t.state()["workspace"]
    new_session(t, "other")
    row = lambda name: next(s for s in t.state()["sessions"] if s["name"] == name)
    t.wait(lambda: any(s["name"] == "other" for s in t.state()["sessions"]), "Another session exists", quiet=True)
    other = row("other")["id"]

    def switch(session):
        panel = next(name for name, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
        t.click(t.button(panel, f"session-shared://local-{session}"))
        t.wait(lambda: t.state()["workspace"] == session and t.state()["ready"], f"The window shows {session}", 15, quiet=True)
        t.settle()

    t.click(t.find(f"pane-header-{own}").at(.2))
    t.pane_env = None  # `new_session` read it from the other pane.
    (t.home / "pane-env").unlink(missing_ok=True)
    t.gft("pane", "list")  # Learns the first pane's access before the switch.
    env = dict(t.pane_env)
    switch(other)
    away = t.state()["pane"]
    page = graph.ask(away, "chromium.create", {"url": "about:blank"})["chromium"]
    switch(home)

    t.say("Start an MCP session with the first pane's access")
    mcp = Mcp(t, env)
    try:
        start = mcp.send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "1"}})
        t.check(start["serverInfo"]["name"] == "graffitty", "It is Graffitty's server")
        mcp.send("notifications/initialized", answered=False)
        t.check([tool["name"] for tool in mcp.send("tools/list")["tools"]] == ["workspace_chromium"], "It lists its tool")
        me, _ = mcp.call("identify")
        t.check(me["result"]["pane"] == f"t{own}", f"It knows its own pane t{own}")

        for pane, where in ((beside, "the pane beside it"), (away, "a terminal of another session")):
            t.say(f"Type in {where} and read it")
            focus = t.state()["pane"]
            _, failed = mcp.call("pane.send", target=f"t{pane}", text=f"echo MCP-{pane}-$((40+2))", enter=True)
            t.check(not failed, "It types")
            t.wait(lambda: f"MCP-{pane}-42" in json.dumps(mcp.call("terminal.get_text", target=f"t{pane}")[0]), "It reads what the shell answered")
            t.check(t.state()["pane"] == focus and t.state()["workspace"] == home, "The window's focus does not move")
        t.wait(lambda: f"MCP-{beside}-42" in t.text(beside), "The window shows it too")

        t.say("What it must refuse")
        for method, params, what in (("chromium.navigate", {"chromium": page, "url": "about:blank#taken"}, "a Chromium pane of another session"),
                                     ("terminal.get_text", {"target": "t99999"}, "a pane that does not exist")):
            answer, failed = mcp.call(method, **params)
            t.check(failed and "error" in answer, f"It refuses {what} ({answer.get('error')})")
        listed = json.dumps(mcp.call("chromium.list")[0])
        t.check(f'"{page}"' not in listed, "It does not list that Chromium pane either")
        t.check(mcp.close() == 0, "It ends when its input ends")
    finally:
        mcp.process.kill()

    stranger = Mcp(t, {**env, "GRAFFITTY_TOKEN": "0" * 64})
    try:
        stranger.send("initialize")
        answer, failed = stranger.call("terminal.get_text", target=f"t{own}")
        t.check(failed, f"Without a pane's access it reads nothing ({answer.get('error')})")
    finally:
        stranger.process.kill()
