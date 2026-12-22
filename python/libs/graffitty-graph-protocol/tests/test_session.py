import asyncio

import pytest

from graffitty_graph_protocol import Manifest, Output, Session
from graffitty_graph_protocol.models import InputPort, OutputPort
from test_node import EVENT, Host


def test_explicit_session_lifecycle_and_delivery():
    async def check():
        class SessionHost(Host):
            async def call(self, method, params):
                result = await super().call(method, params)
                return {"status": "queued"} if method == "graph.emit" else result
        host = SessionHost()
        with pytest.raises(RuntimeError, match="application failed"):
            async with Session(host, provider="telegram") as session:
                await session.register(Manifest(inputs=[], outputs=[]))
                events = await session.inbox()
                assert events[0].event_id == EVENT["event_id"]
                await session.emit(Output(port="out", text="hello"), run_id="run", outcome="approved")
                await session.forward(events[0].event_id, Output(port="out", payload=None))
                await session.ack(events[0].event_id)
                await session.event("Stop", dict(text="finished", kind="agent", provider="forged"))
                session._heartbeat_at = 0
                await session.heartbeat()
                await session.heartbeat()
                raise RuntimeError("application failed")
        assert host.calls[0][1]["transport"] == "inbox"
        assert host.calls[-1][1] == dict(kind="custom", provider="telegram", event="SessionEnd")
        assert sum(m == "agent.heartbeat" for m, _ in host.calls) == 1
        assert next(p for m, p in host.calls if m == "graph.emit") == dict(
            output="out", payload=None, text="hello", run_id="run", outcome="approved")
        assert next(p for m, p in host.calls if m == "agent.event" and p["event"] == "Stop")["provider"] == "telegram"
    asyncio.run(check())


def test_registration_failure_closes_session():
    async def check():
        host = Host(fail="agent.register")
        with pytest.raises(RuntimeError):
            async with Session(host) as session:
                await session.register(Manifest(inputs=[], outputs=[]))
        assert host.calls[-1][1]["event"] == "SessionEnd"
    asyncio.run(check())


def test_restorable_node_declares_its_relaunch_and_reports_state(tmp_path, monkeypatch):
    from graffitty_graph_protocol import Node, Restore, restored_state
    async def check():
        host = Host()
        restore = Restore(command=["/usr/bin/python3", "judge.py"], cwd="/work", env={"MODE": "strict"})
        async with Session(host, restore=restore) as session:
            await session.report_state({"cursor": 3})
        start = host.calls[0][1]
        assert start["restore"] == {"command": ["/usr/bin/python3", "judge.py"], "cwd": "/work", "env": {"MODE": "strict"}}
        assert ("agent.checkpoint", {"state": {"cursor": 3}}) in host.calls
        # Without opting in, nothing describes a relaunch.
        plain = Host()
        async with Session(plain):
            pass
        assert "restore" not in plain.calls[0][1]
    asyncio.run(check())
    own = Node("judge", inputs=[], outputs=[], restorable=True).session.restore
    assert own.command[0] and own.cwd and own.to_wire()["command"] == own.command
    assert restored_state() is None
    state = tmp_path / "state.json"
    state.write_text('{"cursor": 3}')
    monkeypatch.setenv("GRAFFITTY_NODE_STATE", str(state))
    assert restored_state() == {"cursor": 3}
    with pytest.raises(ValueError):
        Restore(command=[])


class RestartingHost(Host):
    """Answers heartbeats like the server: `inbox` while it holds the
    SessionStart registration, `null` after a restart drops it."""
    def __init__(self, *, restored=True):
        super().__init__()
        self.registered = False
        self.restored = restored
        self.fail_once = None

    async def call(self, method, params):
        if method == self.fail_once:
            self.fail_once = None
            self.calls.append((method, params))
            raise RuntimeError("Connection removed")
        result = await super().call(method, params)
        if method == "agent.event" and params["event"] == "SessionStart":
            self.registered = True
        if method == "agent.heartbeat":
            return {"ok": True, "transport": "inbox" if self.registered and self.restored else None}
        return result


def test_normal_heartbeats_send_nothing_else():
    async def check():
        host = RestartingHost()
        async with Session(host) as session:
            await session.register(Manifest(name="judge", inputs=[InputPort(id="in")], outputs=[OutputPort(id="out")]))
            for _ in range(3):
                session._heartbeat_at = 0
                await session.heartbeat()
        methods = [m for m, _ in host.calls]
        assert methods == ["agent.event", "agent.register", *["agent.heartbeat"] * 3, "agent.event"]
    asyncio.run(check())


def test_lost_registration_replays_identity_manifest_restore_and_state():
    from graffitty_graph_protocol import Restore
    async def check():
        host = RestartingHost()
        restore = Restore(command=["/usr/bin/python3", "judge.py"], cwd="/work")
        manifest = Manifest(name="judge", inputs=[InputPort(id="in")], outputs=[OutputPort(id="out")])
        async with Session(host, provider="telegram", resume_inbox=False, restore=restore) as session:
            await session.register(manifest)
            await session.report_state({"cursor": 3})
            start = host.calls[0][1]
            host.registered = False  # The server restarted.
            mark = len(host.calls)
            session._heartbeat_at = 0
            await session.heartbeat()
            replay = host.calls[mark:]
            # A second heartbeat right away is throttled and replays nothing.
            await session.heartbeat()
            assert len(host.calls) == mark + len(replay)
        assert [m for m, _ in replay] == ["agent.heartbeat", "agent.event", "agent.register",
                                          "agent.checkpoint", "agent.heartbeat"]
        assert replay[1][1] == start
        assert replay[1][1]["provider"] == "telegram" and replay[1][1]["resume_inbox"] is False
        assert replay[1][1]["restore"] == {"command": ["/usr/bin/python3", "judge.py"], "cwd": "/work"}
        assert replay[2][1] == manifest.to_wire()
        assert replay[3][1] == {"state": {"cursor": 3}}
    asyncio.run(check())


def test_lost_registration_without_manifest_or_state_replays_only_session_start():
    async def check():
        host = RestartingHost()
        async with Session(host) as session:
            host.registered = False
            mark = len(host.calls)
            session._heartbeat_at = 0
            await session.heartbeat()
            assert [m for m, _ in host.calls[mark:]] == ["agent.heartbeat", "agent.event", "agent.heartbeat"]
    asyncio.run(check())


def test_unrestored_registration_fails_loudly():
    async def check():
        host = RestartingHost(restored=False)
        with pytest.raises(RuntimeError, match="not restored"):
            async with Session(host) as session:
                session._heartbeat_at = 0
                await session.heartbeat()
        assert host.calls[-1][1]["event"] == "SessionEnd"
    asyncio.run(check())


def test_a_partial_replay_is_retried_after_the_server_answers_inbox_again():
    async def check():
        host = RestartingHost()
        async with Session(host) as session:
            await session.register(Manifest(name="judge", inputs=[InputPort(id="in")], outputs=[OutputPort(id="out")]))
            host.registered = False
            host.fail_once = "agent.register"
            mark = len(host.calls)
            session._heartbeat_at = 0
            with pytest.raises(RuntimeError, match="Connection removed"):
                await session.heartbeat()
            assert [m for m, _ in host.calls[mark:]] == ["agent.heartbeat", "agent.event", "agent.register"]
            # The failure keeps the throttle: no retry until 5 seconds pass.
            mark = len(host.calls)
            await session.heartbeat()
            assert len(host.calls) == mark
            # SessionStart landed, so the server says "inbox", but the manifest
            # is still owed: the whole registration is replayed once more.
            session._heartbeat_at = 0
            await session.heartbeat()
            assert [m for m, _ in host.calls[mark:]] == ["agent.heartbeat", "agent.event", "agent.register",
                                                         "agent.heartbeat"]
            mark = len(host.calls)
            session._heartbeat_at = 0
            await session.heartbeat()
            assert [m for m, _ in host.calls[mark:]] == ["agent.heartbeat"]
    asyncio.run(check())


def test_a_new_session_drops_an_unfinished_replay_and_old_state():
    async def check():
        host = RestartingHost()
        session = Session(host)
        async with session:
            await session.report_state({"cursor": 1})
            host.registered = False
            host.fail_once = "agent.checkpoint"
            session._heartbeat_at = 0
            with pytest.raises(RuntimeError):
                await session.heartbeat()
        async with session:
            mark = len(host.calls)
            session._heartbeat_at = 0
            await session.heartbeat()
            assert [m for m, _ in host.calls[mark:]] == ["agent.heartbeat"]
            host.registered = False
            mark = len(host.calls)
            session._heartbeat_at = 0
            await session.heartbeat()
            assert [m for m, _ in host.calls[mark:]] == ["agent.heartbeat", "agent.event", "agent.heartbeat"]
    asyncio.run(check())


def test_replayed_state_is_copied_when_reported():
    async def check():
        host = RestartingHost()
        async with Session(host) as session:
            state = {"cursor": 3, "seen": ["a"]}
            await session.report_state(state)
            state["cursor"] = 99
            state["seen"].append("b")
            host.registered = False
            mark = len(host.calls)
            session._heartbeat_at = 0
            await session.heartbeat()
            replayed = [p for m, p in host.calls[mark:] if m == "agent.checkpoint"]
            assert replayed == [{"state": {"cursor": 3, "seen": ["a"]}}]
    asyncio.run(check())
