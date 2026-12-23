import json
import runpy
import socket
import threading
from pathlib import Path
from urllib.parse import urlsplit

from harness import free_port

Graph = runpy.run_path(str(Path(__file__).parents[1] / "agent-graph/_graph.py"))["Graph"]
PORT = free_port()
SETUP = {"client": '[effects]\nprofile = "off"\n',
         "server_config": f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {PORT}\n'}


class Line:
    """A network between a client and the server, which can be cut and restored."""
    def __init__(self):
        self.up, self.links = True, []
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                near, _ = self.listener.accept()
            except OSError:
                return
            if not self.up:
                near.close()
                continue
            far = socket.create_connection(("127.0.0.1", PORT))
            self.links += [near, far]
            for a, b in ((near, far), (far, near)):
                threading.Thread(target=self.copy, args=(a, b), daemon=True).start()

    def copy(self, source, target):
        try:
            while data := source.recv(65536):
                target.sendall(data)
        except OSError:
            pass
        self.close(source, target)

    def close(self, *links):
        for link in links:
            try:
                link.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def cut(self):
        self.up = False
        self.close(*self.links)

    def restore(self):
        self.up = True


def play(t):
    t.labelled_tabs("DESKTOP", "REMOTE")
    first, second = t.order()
    source = t.tab_panes(first)[0]
    mate, target = t.split(source), t.tab_panes(second)[0]
    graph = Graph(t)
    for pane in (source, mate):
        graph.node(pane, name="Remote graph fixture")
    t.need("error" not in graph.connect(source, mate, send=True), "Two panes are connected in the graph")
    t.click(t.find(f"pane-header-{source}").at(.2))
    t.wait(lambda: t.state()["pane"] == source, "The desktop is on its first pane", quiet=True)
    t.settle(30)
    pids = {p: t.pid(p) for p in (source, mate, target)}
    here = lambda: t.check((t.state()["tab"], t.state()["pane"]) == (first, source), "The desktop keeps its tab and pane")
    remote, line = t.remote(), Line()
    url = urlsplit(remote["url"])._replace(netloc=f"127.0.0.1:{line.port}").geturl()

    t.say("A wrong password shows nothing of this server")
    with t.guest("intruder", remote["url"], "not-the-password") as intruder:
        intruder.allow_message("")
        intruder.wait(lambda: intruder.state()["messages"], "The client says that it cannot sign in", 20)
        now = intruder.state()
        t.check("DESKTOP" not in json.dumps(now) and "REMOTE" not in intruder.titles() and len(now["metadata"]) == 1,
                f"It is refused and sees no terminal of the server ({now['messages'][0]['text'][:80]!r})")
    t.allowed.clear()

    with t.guest("client", url, remote["token"]) as a, t.guest("observer", remote["url"], remote["token"]) as b:
        for app in (a, b):
            app.wait(lambda: app.titles()[1:] == ["REMOTE"] and app.state()["ready"], "The client signs in and lists both tabs", 20)
            app.settle(30)
        t.say("The client shows the graph, and picks its own tab")
        a.action("Overview")  # Graph wires show in the overview.
        a.settle(30)
        a.wait(lambda: a.has("graph-diagram"), "The connection is drawn in the client")
        a.shot("first-tab")
        graph.ask(source, "agent.event", {"provider": "adapter", "event": "UserPromptSubmit"})
        for app in (a, b):
            app.select_tab(1)
        t.check(a.state()["pane"] == target and a.pid(target) == pids[target], "It shows the same terminal process")
        here()

        t.say("Type in the client")
        said = "REMOTE_OK 한글 e\u0301 😀"  # The accent is a separate character.
        a.run("printf '\\033[31mREMOTE_\\033[0mOK 한글 e\\314\\201 😀\\n'", target, said)
        b.wait(lambda: said in b.text(target), "The observer shows it too")
        a.settle(30)
        box = a.find(f"terminal-surface-{target}").bounds
        red = sum(r > 150 and g < 110 and bb < 120 for r, g, bb in a.pixels(a.capture(draw=True), box).convert("RGB").getdata())
        t.check(red > 40, "The coloured text is red")
        a.run("echo 입력확인", target, "\n입력확인")
        a.run("printf 'WAIT_%s\\n' READY; sleep 30", target, "WAIT_READY")
        a.keys("ctrl+c")
        a.run("echo KEY-$((40+2))", target, "KEY-42", 5)
        a.shot("typed")

        t.say("Resize the terminal to 65 x 18 from the client")
        a.set_physics(False)
        a.set_tiling(False)
        a.settle(30)
        size = lambda app: tuple(app.state()["panes"][str(target)][k] for k in ("columns", "rows"))
        columns, rows = size(a)
        box, whole = a.find(f"terminal-surface-{target}").bounds, a.find(f"pane-{target}").bounds
        corner = whole[0] + whole[2] - 1, whole[1] + whole[3] - 1
        a.drag(corner, (corner[0] - box[2] + 65.4 * box[2] / columns, corner[1] - box[3] + 18.4 * box[3] / rows), seconds=.8)
        a.soon(lambda: size(a) == (65, 18), "The client's terminal is 65 x 18", 5)
        b.soon(lambda: size(b) == (65, 18), "So is the observer's", 5)
        b.run("stty size", target, "18 65")
        here()

        def texts(app):
            try:
                return [app.text(target)]
            except RuntimeError as error:
                if "has no terminal" not in str(error):
                    raise
                return []

        t.say("Cut the client's connection, and use the terminal meanwhile")
        line.cut()
        b.run("echo WHILE_$((40+2))_DETACHED", target, "WHILE_42_DETACHED")
        t.check("WHILE_42" not in a.text(target), "The client is cut off")
        a.shot("offline")
        line.restore()
        # While it signs in again, it has no terminals for a moment.
        a.wait(lambda: any("WHILE_42_DETACHED" in text for text in texts(a)), "It catches up when it is back", 40)
        t.check(a.state()["tab"] == second and a.state()["pane"] == target, "It is still on its own tab")
        a.run("echo BACK-$((40+2))", target, "BACK-42")
        a.shot("back")
        here()
    t.allowed.clear()
    t.settle(30)
    here()
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Every shell is the same as before")
    t.select_tab(1)
    t.soon(lambda: size(t) == (65, 18), "The desktop shows the terminal at that size", 5)
    t.check("WHILE_42_DETACHED" in t.text(target, scrollback=True), "The desktop has the output as well")
