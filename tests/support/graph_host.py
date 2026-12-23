"""Isolated graph authority behind the agent socket, for node and SDK tests.

    python3 tests/support/graph_host.py DIRECTORY

Runs the Rust `graph_fixture` example with five idle nodes, t1 to t5, and serves
the pane API on DIRECTORY/socket. A request's token is its pane number. Writes
DIRECTORY/ready.json with the endpoint. No terminals, user sessions or models.

Build first: cargo build -p graffitty-workspace-core --example graph_fixture
"""
import json
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
PANES = range(1, 6)


class Graph:
    """One connection to the fixture; requests are answered in order."""

    def __init__(self, directory):
        name = "graph_fixture.exe" if os.name == "nt" else "graph_fixture"
        executable = Path(os.environ.get("GRAFFITTY_GRAPH_FIXTURE") or ROOT / "target/debug/examples" / name)
        if not executable.is_file():
            raise SystemExit(f"Missing {executable}. Run: "
                             "cargo build -p graffitty-workspace-core --example graph_fixture")
        self.process = subprocess.Popen([str(executable), str(directory)])
        ready = Path(directory) / "ready.json"
        deadline = time.monotonic() + 10
        while not ready.exists():
            if self.process.poll() is not None or time.monotonic() > deadline:
                raise SystemExit("The graph fixture did not start")
            time.sleep(.01)
        self.peer = socket.create_connection(("127.0.0.1", json.loads(ready.read_text())["port"]))
        self.stream = self.peer.makefile("rwb")
        self.lock = threading.Lock()

    def call(self, pane, method, params, nodes=None):
        body = json.dumps(dict(id=pane, method=method, params=params, nodes=nodes or {})).encode()
        with self.lock:
            self.stream.write(struct.pack("<I", len(body)) + body)
            self.stream.flush()
            size, = struct.unpack("<I", self.stream.read(4))
            reply = json.loads(self.stream.read(size))
        reply.pop("snapshot")
        return reply


def serve(graph, peer):
    with peer, peer.makefile("rwb") as stream:
        for line in stream:
            request = json.loads(line)
            token = str(request.get("token"))
            if token.isdigit() and int(token) in PANES:
                reply = graph.call(int(token), request["method"], request["params"])
            else:
                reply = {"error": {"message": "invalid fixture token"}}
            stream.write(json.dumps({**reply, "id": request["id"]}).encode() + b"\n")
            stream.flush()


def main():
    directory = Path(sys.argv[1])
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with tempfile.TemporaryDirectory(prefix="graph-fixture-") as private:
        graph = Graph(private)
        try:
            graph.call(1, "graph.list", {}, {f"t{pane}": {"provider": "adapter", "status": "idle",
                                                          "title": f"Worker {pane}"} for pane in PANES})
            for pane in PANES[2:]:
                graph.call(pane, "agent.register", {"inputs": [{"id": "in"}], "outputs": []})
            endpoint = directory / "socket"
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(endpoint))
                listener.listen()
                staged = directory / "ready.tmp"
                staged.write_text(json.dumps({"socket": str(endpoint)}))
                staged.replace(directory / "ready.json")
                while True:
                    peer, _ = listener.accept()
                    threading.Thread(target=serve, args=(graph, peer), daemon=True).start()
        finally:
            graph.process.terminate()
            graph.process.wait(timeout=5)


if __name__ == "__main__":
    main()
