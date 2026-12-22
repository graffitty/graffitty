import asyncio
import importlib.util
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest

PATH = Path(__file__).resolve().parents[4] / "examples/osc-watcher-node/node.py"
spec = importlib.util.spec_from_file_location("osc_watcher_example", PATH)
example = importlib.util.module_from_spec(spec)
spec.loader.exec_module(example)


def at(second):
    return f"2026-12-17T09:00:{second:02d}.000+00:00"


def node(state, *history, app="agy"):
    value = {"node": "t5", "status_history": [{"at": at(s), "status": w} for s, w in history]}
    if state is not None:
        value["program_status"] = {"app": app, "state": state, "msg": "private"}
    return value


def test_baseline_idle_is_not_a_completion():
    tracker = example.Tracker("t5")
    assert tracker.observe(node("idle", (1, "busy"), (2, "idle"))) == []
    assert tracker.observe(node("idle", (1, "busy"), (2, "idle"))) == []


def test_working_then_idle_completes_once():
    tracker = example.Tracker("t5")
    tracker.observe(node("idle", (1, "idle")))
    assert tracker.observe(node("working", (1, "idle"), (3, "busy"))) == []
    assert tracker.observe(node("idle", (1, "idle"), (3, "busy"), (4, "idle"))) == [f"t5@{at(4)}"]
    assert tracker.observe(node("idle", (1, "idle"), (3, "busy"), (4, "idle"))) == []


def test_turn_between_polls_comes_from_history():
    tracker = example.Tracker("t5")
    tracker.observe(node("idle", (1, "idle")))
    got = tracker.observe(node("idle", (1, "idle"), (2, "busy"), (3, "idle"), (4, "busy"), (5, "idle")))
    assert got == [f"t5@{at(3)}", f"t5@{at(5)}"]


def test_baseline_working_completes_on_idle():
    tracker = example.Tracker("t5")
    tracker.observe(node("working", (1, "busy")))
    assert tracker.observe(node("done", (1, "busy"), (2, "idle"))) == [f"t5@{at(2)}"]


@pytest.mark.parametrize("between", ["waiting", "unintegrated", "offline"])
def test_waiting_error_or_cleared_is_not_success(between):
    tracker = example.Tracker("t5")
    tracker.observe(node("working", (1, "busy")))
    assert tracker.observe(node("idle", (1, "busy"), (2, between), (3, "idle"))) == []


def test_exited_or_replaced_program_is_not_success():
    tracker = example.Tracker("t5")
    tracker.observe(node("working", (1, "busy")))
    assert tracker.observe(node(None, (1, "busy"), (2, "idle"))) == []
    tracker = example.Tracker("t5")
    tracker.observe(node("working", (1, "busy")))
    assert tracker.observe(node("idle", (1, "busy"), (2, "idle"), app="cargo")) == []


def test_live_state_without_history():
    tracker = example.Tracker("t5")
    live = lambda state: {"node": "t5", "program_status": {"app": "antigravity", "state": state}}
    assert tracker.observe(live("idle")) == []
    assert tracker.observe(live("working")) == []
    assert tracker.observe(live("blocked")) == []
    assert tracker.observe(live("idle")) == []
    tracker.observe(live("working"))
    assert tracker.observe(live("idle")) == ["t5@live"]
    assert tracker.observe(live("idle")) == []


def test_node_emits_text_only_done_and_stops_when_pane_is_gone(monkeypatch):
    snapshots = iter([
        {"nodes": [node("idle", (1, "idle"))]},
        {"nodes": [node("working", (1, "idle"), (2, "busy"))]},
        {"nodes": [node("idle", (1, "idle"), (2, "busy"), (3, "idle"))]},
        {"nodes": [node("idle", (1, "idle"), (2, "busy"), (3, "idle"))]},
        {"nodes": []},
    ])
    session = SimpleNamespace(register=AsyncMock(), heartbeat=AsyncMock(), emit=AsyncMock(),
                              call=AsyncMock(side_effect=lambda method, params: next(snapshots)))

    class Session:
        async def __aenter__(self):
            return session

        async def __aexit__(self, *args):
            return False

    monkeypatch.setattr(example, "Session", Session)
    monkeypatch.setattr(example.asyncio, "sleep", AsyncMock())
    assert asyncio.run(asyncio.wait_for(example.main(["t5", "--interval", "1"]), timeout=5)) == 1

    assert all(c.args == ("graph.list", {}) for c in session.call.await_args_list)
    manifest = session.register.await_args.args[0]
    assert manifest.inputs == [] and [p.id for p in manifest.outputs] == ["done"]
    assert manifest.outputs[0].line_style == "solid" and manifest.outputs[0].mode == "send"
    assert session.emit.await_count == 1
    output = session.emit.await_args.args[0]
    assert output.port == "done" and output.payload is None and output.content == []
    assert output.text == f"Antigravity finished in t5 (working → idle). ID: t5@{at(3)}"
    assert "private" not in output.text


def _watch(monkeypatch, snapshots, heartbeat):
    session = SimpleNamespace(heartbeat=AsyncMock(side_effect=heartbeat), emit=AsyncMock(),
                              call=AsyncMock(side_effect=lambda method, params: next(snapshots)))
    monkeypatch.setattr(example.asyncio, "sleep", AsyncMock())
    return session, asyncio.run(asyncio.wait_for(example.watch(session, "t5", 1), timeout=5))


@pytest.mark.parametrize("error", [ConnectionResetError("server restarting"), TimeoutError("heartbeat")])
def test_transient_heartbeat_failure_keeps_polling(monkeypatch, capsys, error):
    snapshots = iter([
        {"nodes": [node("working", (1, "busy"))]},
        {"nodes": [node("idle", (1, "busy"), (2, "idle"))]},
        {"nodes": []},
    ])
    session, code = _watch(monkeypatch, snapshots, [error, None])
    assert code == 1 and session.call.await_count == 3
    assert session.emit.await_count == 1, "the next poll still reports the completion"
    assert "heartbeat failed, retrying" in capsys.readouterr().err


def test_semantic_heartbeat_error_stays_visible(monkeypatch):
    snapshots = iter([{"nodes": [node("idle", (1, "idle"))]}])
    with pytest.raises(example.GraphError):
        _watch(monkeypatch, snapshots, example.GraphError("graph.heartbeat", {"code": "unknown_node", "message": "not registered"}))


@pytest.mark.parametrize("argv", [["5"], ["t5", "--interval", "0.1"], ["%5"]])
def test_rejects_bad_arguments(argv):
    with pytest.raises(SystemExit):
        example.arguments(argv)
