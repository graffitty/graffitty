"""Registration and delivery for applications that own their event loop."""
import copy
import json
import os
import sys
import time

from pydantic import BaseModel, ConfigDict, Field

from .client import Client
from .models import Event, Manifest, Output


class Restore(BaseModel):
    """Declare how to relaunch this node from a checkpoint.

    Keep secret values out of the command and environment. Store a
    reference such as a credential name in secrets.toml, then resolve
    it again after relaunch.
    """
    model_config = ConfigDict(extra="forbid", frozen=True)
    command: list[str] = Field(min_length=1, max_length=64)
    cwd: str | None = None
    env: dict[str, str] = Field(default_factory=dict, max_length=32)

    @classmethod
    def current_process(cls) -> "Restore":
        """This process's own interpreter, arguments and working directory."""
        return cls(command=[sys.executable, *sys.orig_argv[1:]], cwd=os.getcwd())

    def to_wire(self) -> dict:
        return self.model_dump(exclude_none=True, exclude_defaults=True)


def restored_state():
    """The state this node reported before the checkpoint that relaunched it."""
    path = os.environ.get("GRAFFITTY_NODE_STATE")
    if not path:
        return None
    with open(path, encoding="utf-8") as file:
        return json.load(file)


def _registration_lost(result) -> bool:
    """Only an explicit null transport; an inbox reply is a normal heartbeat."""
    return isinstance(result, dict) and "transport" in result and result["transport"] is None


class Session:
    """Register a graph session with its own event loop.

    Enter with ``async with Session(...)`` and await ``heartbeat()`` while the
    UI runs. Use ``call()`` for graph RPCs such as discovery, connections,
    permission-checked transcript reads, queue inspection, and run budgets.
    """

    def __init__(self, client: Client | None = None, *, provider: str | None = None,
                 resume_inbox: bool = True, restore: Restore | None = None):
        """``restore`` opts in to checkpoint recovery: a restore runs it in this
        node's pane, and ``restored_state()`` returns its last reported state."""
        self._client = client
        self.restore = restore
        self._identity = dict(kind="custom")
        if provider is not None:
            self._identity["provider"] = provider
        self.resume_inbox = resume_inbox
        self._started = False
        self._heartbeat_at = 0.0
        # Replayed when a restarted server no longer holds this registration.
        self._start: dict | None = None
        self._manifest: dict | None = None
        self._state = None
        self._state_reported = False
        # Set by a lost registration; cleared only by a complete replay, so a
        # replay that fails after SessionStart is retried despite "inbox".
        self._replay_pending = False

    async def call(self, method: str, params: dict) -> dict:
        if self._client is None:
            self._client = Client()
        return await self._client.call(method, params)

    async def event(self, event: str, fields: dict | None = None) -> dict:
        """Report metadata or a completed turn (Stop), preserving node identity."""
        params = dict(fields or {})
        params.pop("provider", None)
        return await self.call("agent.event", {**params, **self._identity, "event": event})

    async def __aenter__(self):
        if self._started:
            raise RuntimeError("Session is already running")
        start = dict(pid=os.getpid(), resume_inbox=self.resume_inbox, transport="inbox")
        if self.restore is not None:
            start["restore"] = self.restore.to_wire()
        await self.event("SessionStart", start)
        self._start = start
        self._manifest = None
        self._state, self._state_reported = None, False
        self._replay_pending = False
        self._started = True
        self._heartbeat_at = time.monotonic()
        return self

    async def __aexit__(self, *_):
        try:
            await self.event("SessionEnd")
        except Exception:
            # Preserve an application exception, just like Rust's Drop cleanup.
            pass
        finally:
            self._started = False
            self._start = None

    async def report_state(self, state):
        """Keep ``state``, any JSON up to 64 KiB, for the next relaunch from a
        checkpoint; ``None`` clears it. Never include secret values."""
        # Copy now: a caller mutating its object later must not change what a
        # restarted server receives.
        state = copy.deepcopy(state)
        await self.call("agent.checkpoint", dict(state=state))
        self._state, self._state_reported = state, True

    async def register(self, manifest: Manifest):
        # Revalidate mutable port arrays and metadata before touching the host.
        manifest = Manifest.model_validate(manifest.to_wire())
        await self.call("agent.register", manifest.to_wire())
        self._manifest = manifest.to_wire()

    async def heartbeat(self) -> bool:
        """Keep the registration alive, at most every 5 seconds.

        Return True when the host confirmed it, False when throttled.

        A reply with ``transport: null`` means the server restarted and lost
        this registration. Replay SessionStart (same identity, inbox and
        restore), the manifest and the last reported state, then confirm the
        inbox transport is back. A replay that fails part way is retried at
        the next heartbeat, still at most every 5 seconds."""
        if time.monotonic() - self._heartbeat_at < 5:
            return False
        try:
            result = await self.call("agent.heartbeat", {})
            if self._started and _registration_lost(result):
                self._replay_pending = True
            if self._started and self._replay_pending:
                await self._reregister()
            return True
        finally:
            self._heartbeat_at = time.monotonic()

    async def _reregister(self):
        await self.event("SessionStart", dict(self._start, pid=os.getpid()))
        if self._manifest is not None:
            await self.call("agent.register", self._manifest)
        if self._state_reported:
            await self.call("agent.checkpoint", dict(state=self._state))
        if (await self.call("agent.heartbeat", {})).get("transport") != "inbox":
            raise RuntimeError("Graph registration was not restored")
        self._replay_pending = False

    async def inbox_raw(self) -> list[dict]:
        """Look at pending events. They stay queued until ack or forward."""
        return await self._events("graph.inbox")

    async def inbox(self) -> list[Event]:
        return [Event.model_validate(event) for event in await self.inbox_raw()]

    async def take_raw(self) -> list[dict]:
        """Consume pending events: the host removes them and records them as
        read from the inbox. They cannot be acknowledged or forwarded afterwards."""
        return await self._events("graph.take")

    async def take(self) -> list[Event]:
        return [Event.model_validate(event) for event in await self.take_raw()]

    async def _events(self, method: str) -> list[dict]:
        result = await self.call(method, {})
        if not isinstance(result.get("events"), list):
            raise ValueError("Invalid host inbox response")
        return result["events"]

    async def ack(self, event_id: str, status: str = "delivered"):
        await self.call("graph.ack", dict(event_id=event_id, status=status))

    async def progress(self, event_id: str, status: str, message: str, details=None):
        if status not in ("pending", "failed"):
            raise ValueError("Invalid progress status")
        await self.call("graph.progress", dict(event_id=event_id, status=status, message=message,
                                               details={} if details is None else details))

    async def forward(self, event_id: str, output: Output) -> dict:
        result = await self.call("graph.forward", dict(event_id=event_id, output=output.port,
                                                       content=output.overrides()))
        if result.get("status") != "queued":
            raise RuntimeError("Output was not queued; input retained")
        return result

    async def emit(self, output: Output, *, run_id: str | None = None, outcome: str | None = None) -> dict:
        """Start a message on a Send port, with null payload when it is omitted."""
        params = {"payload": None, **output.overrides(), "output": output.port}
        if run_id is not None:
            params["run_id"] = run_id
        if outcome is not None:
            params["outcome"] = outcome
        result = await self.call("graph.emit", params)
        if result.get("status") != "queued":
            raise RuntimeError("Output was not queued")
        return result
