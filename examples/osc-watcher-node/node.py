"""Emit `done` once each time Antigravity in pane tN finishes a turn.

Reads only `graph.list`: the pane's OSC 7501 `program_status` and its
`status_history`. No screen text, escape capture or transcripts.
"""
import argparse
import asyncio
from datetime import datetime
import re
import sys

from graffitty_graph_protocol import GraphError, Manifest, Output, OutputPort, Session

APPS = {"antigravity", "agy"}  # `agy` is the reported alias for antigravity.
FINISHED = {"idle", "done"}  # OSC 7501 words; both show as `idle` in history.


def _time(value):
    try:
        return datetime.fromisoformat(value)
    except (TypeError, ValueError):
        return None


class Tracker:
    """Turn graph.list snapshots of one pane into completion IDs.

    A completion is `working` followed directly by `idle`/`done`. Anything
    else in between (waiting, error, cleared, offline, another app) disarms
    it. The first snapshot is a baseline and never completes.
    """

    def __init__(self, pane: str):
        self.pane = pane
        self.started = False
        self.armed = False
        self.cursor = None  # Newest status_history time already read.

    def observe(self, node: dict | None) -> list[str]:
        if node is None:
            self.armed = False
            return []
        program = node.get("program_status")
        ours = isinstance(program, dict) and str(program.get("app", "")).strip() in APPS
        state = program.get("state") if ours else None
        history = node.get("status_history")
        if not self.started:
            self.started = True
            self.armed = state == "working"
            self.cursor = self._newest(history)
            return []
        if isinstance(history, list):
            return self._replay(history, ours)
        # No history kept: compare live words between polls.
        if state == "working":
            self.armed = True
        elif state in FINISHED and self.armed:
            self.armed = False
            return [f"{self.pane}@live"]
        else:
            self.armed = False
        return []

    def _newest(self, history):
        times = [_time(e.get("at")) for e in history or [] if isinstance(e, dict)]
        return max((t for t in times if t is not None), default=None)

    def _replay(self, history, ours):
        done = []
        for entry in history:
            at = _time(entry.get("at")) if isinstance(entry, dict) else None
            if at is None or (self.cursor is not None and at <= self.cursor):
                continue
            self.cursor = at
            status = entry.get("status")
            if status == "busy":
                self.armed = True
            elif status == "idle" and self.armed:
                self.armed = False
                done.append(f"{self.pane}@{entry['at']}")
            else:
                self.armed = False
        if not ours:
            # The pane no longer runs Antigravity; history no longer speaks for it.
            self.armed = False
            return []
        return done


def find(snapshot: dict, pane: str) -> dict | None:
    return next((n for n in snapshot.get("nodes", []) if isinstance(n, dict) and n.get("node") == pane), None)


def message(completion: str) -> str:
    return f"Antigravity finished in {completion.split('@', 1)[0]} (working → idle). ID: {completion}"


async def watch(node, pane: str, interval: float):
    tracker = Tracker(pane)
    while True:
        try:
            snapshot = await node.call("graph.list", {})
        except (GraphError, OSError, TimeoutError, ValueError) as error:
            print(f"graph.list failed, retrying: {error}", file=sys.stderr, flush=True)
        else:
            target = find(snapshot, pane)
            if target is None:
                # A closed pane is not a completion. Stop quietly.
                print(f"{pane} is gone; stopping without a completion", file=sys.stderr, flush=True)
                return 1
            for completion in tracker.observe(target):
                await node.emit(Output(port="done", text=message(completion)))
                print(f"sent done: {completion}", flush=True)
        try:
            await node.heartbeat()
        except (OSError, TimeoutError) as error:
            # A restarting server drops the link; Session reconnects on the next call.
            # GraphError (a semantic refusal) stays visible and stops the node.
            print(f"heartbeat failed, retrying: {error}", file=sys.stderr, flush=True)
        await asyncio.sleep(interval)


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("pane", help="pane to watch, e.g. t12")
    parser.add_argument("--interval", type=float, default=5.0, help="seconds between polls (default 5)")
    args = parser.parse_args(argv)
    if not re.fullmatch(r"t[0-9]+", args.pane):
        parser.error("pane must look like t12")
    if args.interval < 1:
        parser.error("interval must be at least 1 second")
    return args


async def main(argv=None):
    args = arguments(sys.argv[1:] if argv is None else argv)
    async with Session() as node:
        await node.register(Manifest(name=f"Antigravity watcher {args.pane}", inputs=[],
                                     outputs=[OutputPort(id="done", line_style="solid")]))
        print(f"watching {args.pane} every {args.interval:g}s", flush=True)
        return await watch(node, args.pane, args.interval)


if __name__ == "__main__":
    try:
        sys.exit(asyncio.run(main()))
    except KeyboardInterrupt:
        pass
