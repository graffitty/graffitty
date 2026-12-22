"""`gft agent run agy` wakes on graph.watch, against a fake AGY and Graffitty server."""
import json
import os
from pathlib import Path
import pty
import queue
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

BIN = Path(os.environ.get("GRAFFITTY_TEST_CLI", Path(__file__).resolve().parents[2] / "dist/bin/gft")).resolve()
CONVERSATION = "ec33ebf9-0cba-4100-8142-c61503f6c587"
EXIT_CODE = 5  # Distinct, so a launcher failure cannot pass as the client's exit.

# Four roles: `server start`, the ACP server that creates the conversation, the
# visible client, and the hidden client that delivers one prompt.
FAKE_AGY = r'''
import json, os, subprocess, sys, time
from pathlib import Path
args = sys.argv[1:]
if args[-2:] == ["server", "start"]:
    sys.exit(0)
profile = Path(next(a for a in args if a.startswith("--gemini_dir=")).split("=", 1)[1])
conversation = os.environ["FAKE_CONVERSATION"]
logs = profile / "antigravity-cli/brain" / conversation / ".system_generated/logs"
def record(role, **fields):
    with open(os.environ["FAKE_CALLS"], "a") as calls:
        calls.write(json.dumps({"role": role, "pid": os.getpid(), **fields}) + "\n")
def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
if args[-1] == "acp":
    record("acp", args=args)
    def send(**message):
        print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)
    for line in iter(sys.stdin.readline, ""):
        request = json.loads(line)
        record("request", request=request)
        if request["method"] == "initialize":
            send(id=request["id"], result={"protocolVersion": 1, "agentCapabilities": {}})
        elif request["method"] == "session/new":
            # ACP agents may send notifications before a reply.
            send(method="session/update", params={"sessionId": conversation, "update": {
                "sessionUpdate": "available_commands_update", "availableCommands": []}})
            send(id=request["id"], result={"sessionId": conversation})
    record("acp-eof")
    sys.exit(0)
if "--log-file" in args:
    calls = [json.loads(line) for line in open(os.environ["FAKE_CALLS"])]
    record("client", args=args, acp_alive=any(alive(c["pid"]) for c in calls if c["role"] == "acp"))
    # Never create the logs directory here: AGY does so only on the first turn.
    with open(args[args.index("--log-file") + 1], "a") as log:
        log.write(f"I1222 10:00:00 1 conversation_manager.go:1639] Streaming conversation {conversation}\n")
        log.flush()
        sys.stdin.readline()
    sys.exit(int(os.environ["FAKE_EXIT"]))
prompt = args[args.index("--prompt-interactive") + 1]
with open(os.environ["FAKE_SENDS"], "a") as sends:
    sends.write(json.dumps({"pid": os.getpid(), "prompt": prompt,
        "conversation": args[args.index("--conversation") + 1],
        "pane": os.environ.get("GRAFFITTY_PANE")}) + "\n")
def hook(event, reason="NO_TOOL_CALL"):
    subprocess.run([os.environ["FAKE_GFT"], "internal", "agy-hook"], check=True, stdout=subprocess.DEVNULL,
        text=True, input=json.dumps({"hookEventName": event, "conversationId": conversation,
            "lastUserInput": prompt, "transcriptPath": str(logs / "transcript_full.jsonl"),
            "fullyIdle": True, "terminationReason": reason, "error": ""}))
# A delayed cancellation from the previous turn arrives before admission.
hook("Stop", "USER_CANCELED")
time.sleep(0.3)
hook("PreInvocation")
time.sleep(0.3)
(logs / "transcript.jsonl").write_text("".join(json.dumps(step) + "\n" for step in (
    {"step_index": 0, "type": "USER_INPUT", "content": prompt},
    {"step_index": 1, "type": "PLANNER_RESPONSE", "content": "fake reply"})))
hook("Stop")
time.sleep(20)  # The launcher closes this client.
'''


class FakeServer:
    """One request per connection, except graph.watch, which stays open."""

    def __init__(self, path):
        self.changed = threading.Condition()
        self.requests, self.events, self.watches = [], [], []
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.bind(str(path))
        self.socket.listen(16)
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                peer = self.socket.accept()[0]
            except OSError:
                return
            threading.Thread(target=self.serve, args=(peer,), daemon=True).start()

    def serve(self, peer):
        try:
            with peer, peer.makefile("rw") as stream:
                line = stream.readline()
                if not line:
                    return
                request = json.loads(line)

                def send(value):
                    stream.write(json.dumps({"version": 1, **value}) + "\n")
                    stream.flush()

                if request["method"] != "graph.watch":
                    send({"id": request["id"], "result": self.reply(request)})
                    return
                notifications = queue.Queue()
                send({"id": request["id"], "result": {"watching": True}})
                with self.changed:
                    self.watches.append(notifications)
                    self.changed.notify_all()
                while True:
                    try:
                        method = notifications.get(timeout=5)
                    except queue.Empty:
                        method = "graph.keepalive"
                    if method is None:
                        return
                    send({"method": method, "params": {}})
        except OSError:
            pass  # The launcher disconnected.

    def reply(self, request):
        method, params = request["method"], request["params"]
        with self.changed:
            self.requests.append((time.monotonic(), method, params))
            result = {}
            if method in ("agent.event", "agent.heartbeat"):
                result = {"transport": "inbox"}
            elif method == "graph.inbox":
                result = {"events": list(self.events)}
            elif method == "agent.delivery":
                result = {"ready": any(e["event_id"] == params["event_id"] for e in self.events)}
            elif method == "graph.ack":
                self.events = [e for e in self.events if e["event_id"] != params["event_id"]]
            # Like the real server, the launcher's own reports notify it too.
            if method in ("agent.event", "graph.ack"):
                self.notify()
            self.changed.notify_all()
            return result

    def notify(self):
        for watch in self.watches:
            watch.put("graph.changed")

    def push(self, event):
        with self.changed:
            self.events.append(event)
            self.notify()
            return time.monotonic()

    def calls(self, method, since=0.0, **fields):
        with self.changed:
            return [(at, p) for at, m, p in self.requests
                    if m == method and at >= since and all(p.get(k) == v for k, v in fields.items())]

    def wait(self, what, ready, timeout=8):
        with self.changed:
            if not self.changed.wait_for(ready, timeout):
                raise AssertionError(f"Timed out waiting for {what}; saw {[r[1:] for r in self.requests]}")

    def close(self):
        self.socket.close()
        with self.changed:
            for watch in self.watches:
                watch.put(None)


@unittest.skipUnless(os.name == "posix", "PTY and Unix socket fixture")
class AgyWatch(unittest.TestCase):
    def test_notification_delivers_once_without_idle_polling(self):
        with tempfile.TemporaryDirectory(prefix="gft-agy-", dir="/tmp") as directory:
            root = Path(directory).resolve()
            profile, sends, errors = root / "profile", root / "sends", root / "stderr"
            calls = root / "calls"
            profile.mkdir()
            agy = root / "agy"
            agy.write_text(f"#!{sys.executable}\n{FAKE_AGY}")
            agy.chmod(0o700)
            env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("GRAFFITTY_", "TERMCTL_", "TMUX", "AGY_", "XDG_"))}
            env.update(HOME=directory, PATH=f"{root}{os.pathsep}{env['PATH']}",
                       GRAFFITTY_PANE="t1", GRAFFITTY_SOCKET=str(root / "api.sock"), GRAFFITTY_TOKEN="test",
                       FAKE_GFT=str(BIN), FAKE_SENDS=str(sends), FAKE_CALLS=str(calls),
                       FAKE_CONVERSATION=CONVERSATION,
                       FAKE_EXIT=str(EXIT_CODE))
            subprocess.check_output([BIN, "integrate", "agent", "agy", "--home", profile, "--apply"], env=env)

            server = FakeServer(root / "api.sock")
            self.addCleanup(server.close)
            master, slave = pty.openpty()
            self.addCleanup(os.close, master)
            self.addCleanup(os.close, slave)
            with errors.open("wb") as stderr:
                launcher = subprocess.Popen([BIN, "agent", "run", "agy", "--home", profile], cwd=root, env=env,
                                            stdin=slave, stdout=slave, stderr=stderr, start_new_session=True)
            try:
                server.wait("registration", lambda: server.calls("agent.event", event="SessionStart"))
                self.check_fresh_launch(calls, root, profile)
                self.check(server, launcher, master, profile, sends)
            finally:
                if launcher.poll() is None:
                    os.killpg(launcher.pid, signal.SIGKILL)
                    launcher.wait()
            self.assertEqual(errors.read_text(), "")

    def check_fresh_launch(self, calls, root, profile):
        """ACP creates an empty conversation and closes before the client opens it."""
        calls = [json.loads(line) for line in calls.read_text().splitlines()]
        self.assertEqual([c["role"] for c in calls], ["acp", "request", "request", "acp-eof", "client"])
        acp, initialize, new, _, client = calls
        self.assertEqual(acp["args"], [f"--gemini_dir={profile}", "acp"])
        initialize, new = initialize["request"], new["request"]
        self.assertEqual((initialize["jsonrpc"], initialize["method"], initialize["params"]["protocolVersion"]),
                         ("2.0", "initialize", 1))
        self.assertEqual((new["jsonrpc"], new["method"], new["params"]),
                         ("2.0", "session/new", {"cwd": str(root), "mcpServers": []}))
        self.assertNotEqual(initialize["id"], new["id"])
        self.assertFalse(client["acp_alive"], "ACP must exit before the client starts")
        args = client["args"]
        log = args.index("--log-file")
        del args[log:log + 2]
        self.assertEqual(args[args.index("--conversation") + 1], CONVERSATION)
        # The exact set also rules out a prompt.
        self.assertEqual(sorted(args), sorted([f"--gemini_dir={profile}", "--conversation", CONVERSATION, "--server"]))
        # Neither fake role creates this directory.
        self.assertTrue((profile / "antigravity-cli/brain" / CONVERSATION / ".system_generated/logs").is_dir())

    def check(self, server, launcher, master, profile, sends):
        start = server.calls("agent.event", event="SessionStart")[0][1]
        self.assertEqual((start["provider"], start["session_id"], start["transport"]),
                         ("antigravity", CONVERSATION, "inbox"))
        server.wait("graph.watch", lambda: server.watches)
        server.wait("the first inbox read", lambda: server.calls("graph.inbox"))

        # Idle: heartbeats and a rare safety read are fine, polling is not.
        time.sleep(1)
        idle = time.monotonic()
        time.sleep(3)
        self.assertLessEqual(len(server.calls("graph.inbox", idle)), 2, "idle inbox polling")
        self.assertLessEqual(len(server.calls("agent.heartbeat", idle)), 2, "idle heartbeat flood")
        self.assertEqual(len(server.watches), 1, "the subscription must stay open")

        sent = server.push({"event_id": "event-1", "run_id": "run-1", "source": "t2", "target": "t1",
                            "type": "message", "text": "private 'hello' $HOME"})
        server.wait("an inbox read", lambda: server.calls("graph.inbox", sent), timeout=1)
        server.wait("the acknowledgement", lambda: server.calls("graph.ack"))
        server.wait("the completed turn", lambda: server.calls("agent.event", event="Stop"))
        self.assertEqual([p for _, p in server.calls("graph.ack")],
                         [{"event_id": "event-1", "status": "received in conversation"}])
        stop = server.calls("agent.event", event="Stop")[0][1]
        self.assertEqual((stop["outcome"], stop["text"]), ("completed", "fake reply"))

        # A further wake with nothing queued must not deliver again.
        with server.changed:
            server.notify()
        time.sleep(1)
        delivered = [json.loads(line) for line in sends.read_text().splitlines()]
        self.assertEqual(len(delivered), 1)
        self.assertEqual((delivered[0]["conversation"], delivered[0]["pane"]), (CONVERSATION, None))
        self.assertTrue(delivered[0]["prompt"].startswith(
            "[Graffitty message from t2; event event-1; run run-1]\nprivate 'hello' $HOME\n"))
        with self.assertRaises(ProcessLookupError, msg="the hidden client must be closed"):
            os.kill(delivered[0]["pid"], 0)
        self.assertIsNone(launcher.poll())

        # A closed watch must wake the fallback and resync on subscription.
        disconnected = time.monotonic()
        server.watches[0].put(None)
        server.wait("fallback inbox reads", lambda: len(server.calls("graph.inbox", disconnected)) >= 2,
                    timeout=2)
        server.wait("a replacement subscription", lambda: len(server.watches) == 2, timeout=3)
        server.wait("registration check", lambda: server.calls("agent.heartbeat", disconnected))
        time.sleep(0.2)
        with server.changed:
            changed = time.monotonic()
            server.watches[-1].put("graph.changed")
        server.wait("an inbox read after reconnect", lambda: server.calls("graph.inbox", changed), timeout=1)
        self.assertEqual(len(server.calls("graph.ack")), 1)

        os.write(master, b"exit\n")
        self.assertEqual(launcher.wait(5), EXIT_CODE)
        self.assertEqual(len(server.calls("agent.event", event="SessionEnd")), 1)
        logs = profile / "antigravity-cli/brain" / CONVERSATION / ".system_generated/logs"
        self.assertEqual([p.name for p in logs.glob(".graffitty-*") if p.name != ".graffitty-lock"], [])


if __name__ == "__main__":
    unittest.main()
