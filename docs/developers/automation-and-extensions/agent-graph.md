# Agent graph design

Build nodes that exchange messages and session context through explicit connections.

Incoming message headers identify the sending pane and its agent, for example
`t286 (Pi, claude-opus-5.5)`. The optional `source_agent` label records the agent
and its last reported model when the message enters the queue. Unknown models
are omitted. Forwarded sessions do not change the sender. Use `source` for routing.

- **Using agents?** Start with [setup](../../agents/agent-setup.md) and [connecting agents](../../agents/connect-agents.md).
- **Adding automation?** Try the [built-in nodes](../../agents/automation.md).
- **Writing a node?** Use the [Python SDK](graph-python.md) or [Rust SDK](graph-rust.md).

Use the SDK types and CLI help for individual fields and options.

## Pointer priority

Panels and popups receive clicks before the workspace graph. Graph picking checks
window coordinates and the workspace's visible clip before testing projected wires,
so pan, zoom and overview cannot put a wire's hit area above a Sessions panel.
Releasing a wire-inspection click or a new connection over a panel cancels that action.

[Wire gestures](../../agents/connect-agents.md#edit-several-wires-at-once)
take priority over pane controls inside the editable canvas. A macOS
Control-left drag keeps the right button through release. On an output it
moves the connected wires. A stationary Control-click opens the usual menu.

Return wires entering one input spread out before meeting at the socket.
A single return wire enters level, even when a forward wire shares the input,
unless a neighbouring output faces it.
The shared router tries up to 16 lanes per straight run, spaced 18 sheet
units apart. If all are busy, it uses the lane with the least overlap.
Wires leaving the same output can share their initial segment.

## Shared read receipts

Agent unread state belongs to the session server. Graph nodes and session agent
summaries expose optional `attention`: `{event, kind, seen}`, where `event` is a
unique opaque token and `kind` is `completed` or `waiting`.

A frontend that displays the pane sends `agent.seen` with `{target, event}` through
authenticated server control. The target is the server's pane ID, so the receipt
can finish after the frontend switches sessions. The server marks only the matching current event as seen and publishes
the receipt to every client. Duplicate or superseded receipts have no effect.
Read receipts do not change the agent's working, waiting or idle status.
Graph nodes and session catalog entries carry the same `activity_revision`. One
sequence per server epoch orders activity across pane ID reuse, workspace moves,
and live owner restarts. Each full `session_list` catalog also carries a server
`revision` that advances when its contents change and survives owner handover.
Catalog and activity revisions share the same sequence. An omitted agent stays
closed unless a later graph update reports it again.
Across windows, the latest catalog for the server epoch determines membership
and the session to open when selecting a background agent.
The client uses the newer revision for the panel and tab marker. A visible window
can read only the event its own session view received. A disconnected window
can retry its displayed event through another connection to the same server.

The client projects a pending receipt immediately and retries until the server
confirms it. The agent panel and tab badges use this same projection; focus and
sound playback remain local. A new attention event replaces the old receipt, so
delayed packets and client clock differences cannot hide a newer result.

If Codex rejects a submission because its queue is full, `gft graph queue`
shows `waiting: Codex queue full`. Graffitty keeps the message at the front
of the receiving pane’s queue and retries after 10 seconds while the wire
remains authorized. An unconfirmed submission may already be in Codex, so
Graffitty does not submit it again.

## Connections are permissions

A connection from A's output to B's input determines what B receives or can read:

| Output | Meaning |
| --- | --- |
| Read | B may read A's session; connecting does not trigger a message. |
| Send | A may choose to send B a message. |
| Turn completed | Automatically notifies B when A completes a turn; also grants Read. |
| Waiting | Automatically notifies B when A needs input or approval. |
| Error | Automatically notifies B of a failure. |

- **Turn completed is not approval.** Check the result before acting on it.
- Waiting and Error do not grant transcript access.
- A recorded Codex quota failure emits Error once, including when a retry starts between discovery polls. The failed turn leaves no unread completion. Reattaching restores the recorded status without replaying old failures.
- For a discovered Codex completion, the wire reads the answer for the completed turn. Local discovery records its byte offset, and daemon discovery identifies it by native turn ID. With Read permission, the queued session reference exposes the byte offset at the end of that completion. When daemon metadata arrives before the rollout record, the owner retries the matching turn up to eight times and delivers completions for that pane in order.
- When a live tab moves to another workspace, pending turn outcomes follow the source pane. A message already queued in Codex follows the receiver with its delivery history. Moving both ends of the wire preserves the submission. Splitting the wire requests cancellation from the original Codex conversation. If Codex has switched threads, the owner keeps the submission ID and retries against the original thread, spacing attempts up to 30 seconds apart. If the original process exits or its PID is reused, the journal records the cancellation as unconfirmed and releases the submission slot. When a delete is already in flight, the journal waits for its reply so a confirmed deletion remains visible even if a queue poll observes process exit first. Delivery still requires an original wire that moved with both endpoints and remains authorized. Replacing the receiving agent cancels its pending outcomes just as it clears queued messages. A custom node that explicitly resumes its inbox keeps both. Re-registering the same Claude conversation preserves its inbox when the hook cannot supply a PID. Returning to the OpenCode home screen closes the selected conversation and clears its unread receipt.
- Local Codex sessions use the rollout’s turn records. A token-count update at 100% usage supplies no turn outcome. An older client that records only a turn start leaves discovery waiting for the next lifecycle record. A plain completion from a client that omitted its failure details is indistinguishable from success.
- An expired Claude login enters Waiting. The terminal report and the authentication hook share one Waiting notification per transition. The failure hook also emits Error.
- An interrupted turn emits neither completion nor failure.
- An idle agent is not necessarily waiting for human input.
- Connections stay within one tab. Moving a connected group carries its connections with it, including paused ones.

A clock stays near the sending port while Graffitty holds a message. A pulse travels the full wire from sender to receiver. Direct Codex delivery triggers this pulse once without a Codex queue marker. A received message awaiting confirmation shows an amber dot. When the receiving conversation confirms delivery, a green checkmark briefly appears at the same spot.

The dot and checkmark stay within 144 screen points of the receiving port. On feedback wires they favor the vertical stretch just before the final curve. When you zoom out, nearby feedback wires stagger their marks along those vertical stretches. Graffitty takes the first spot with 16 points of clearance, moving away from the port only as needed. Click the wire to see its delivery history.

A red × marks a failed or cancelled delivery. It follows the wire that carried the message as you pan or zoom. If you remove that wire before cancellation finishes, the × follows its last visible path when available. Reconnecting the same ports starts a new wire with its own indicators.

### Wire patterns

Patterns describe whether delivery depends on another agent decision:

| Pattern | Meaning | Examples |
| --- | --- | --- |
| Solid | The node emits automatically when its condition holds. | Turn completed, Manual Prompt, routing outputs, Parallel's combined result |
| Dashed | An agent must choose to read or send. | Read, agent-controlled Send |
| Dotted | The connection cannot act now. | Muted or expired connections |

For custom outputs:

- Set `line_style: "solid"` for automatic delivery, even when the condition may be false.
- Use `"dashed"` for an agent decision, or omit it to use the host default.
- Never declare `"dotted"`; the host reserves it for inactive connections.
- Style is a visual hint. It does not change permissions or delivery behavior.
- Use port metadata, not display names, to determine patterns. Drag and reconnect previews follow the same rules. A drag from a combined port (several outputs shown as one dot) has no port yet: it previews a neutral gray solid wire, and the drop asks which output to connect.

## Confirm queue deletions

Capture the source pane, ports, destination, `created_revision` and `pending`
when opening the confirmation. For selected rows, send `event_ids` in
`graph.queue.delete`. For the whole tab, send `all_count` and `all_token`
together. Take the count and token from the same snapshot.

The live connection's `journal.by_edge[edge].delete_scope` provides its
`created_revision`, `pending_token` and `history_token`. Use the token for the
displayed tab only when the revision matches. The server includes omitted rows
and rejects a changed message set even when the count stays the same. Review
the updated list before confirming again.

## CLI and MCP

Inspect the graph before granting access:

```sh
gft graph list
gft graph adjacent
gft graph connect --from t1 --to t2 --send --turn-completed
gft graph read --node t1
```

- `graph take` receives the messages waiting for this terminal and removes them, so Graffitty does not also deliver them. `graph inbox` only looks. See [inbox or take](graph-delivery.md#inbox-or-take).
- `graph read` returns a session-file reference by default, avoiding a full transcript in the model's context.
- Add `--offset 0` to read bounded content; continue from the returned `next_offset`.
- For Claude, use the actual user turns to identify the latest prompt. A fork can contain a `last-prompt` record copied from its parent even when its own turns are missing.
- Removing a connection revokes future graph access. It cannot revoke a file path already disclosed to a local process. **The graph is not an OS sandbox.**

## Launch a connected agent

A server restart preserves connections between surviving holder-backed terminals. A Read connection can resume at its previous byte offset when the same provider process and conversation survive. The server verifies the process creation time before restoring the private transcript path.

New pane shells inherit `CLAUDE_CONFIG_DIR` and clear the launching Claude process's child-session markers. This lets an interactive Claude agent in the pane save its own transcript for Read connections.

To launch a connected agent from an integrated agent pane:

```sh
gft pane run --agent codex --name implementation --wire send,turn-completed,waiting,error
```

- `send`: caller may send to the child.
- `reply`: child may send to the caller.
- `read`: caller may read the child.
- `turn-completed`, `waiting`, `error`: child notifies the caller.
- Wiring waits for the child's ports to register; launch success does not mean the agent is ready.
- Closing the parent closes the child, and any it started, unless launched with `--outlive-parent`.
  Graffitty asks first and shows how many terminals will close.

For a batch that must keep running after you close the launching pane,
pass `--outlive-parent` to each worker and to its watcher.
For example, run `gft pane run --outlive-parent --agent codex --name review`.
Closing a pane still removes its graph connections. Save results outside
the pane if you need them after the receiver closes.

Use `gft graph --help` for commands, and `gft mcp --help` for MCP setup.

See [provider integration, delivery, retries, and node recovery](graph-delivery.md).

### Transcript read activity

A successful `gft graph read --node tN --offset N` that returns text records a
metadata-only `transcript read` entry and pulses the granting Read wire from the
source to the reader. An explicit Read wire takes precedence over an included
Turn completed permission. Lookup-only calls, empty reads, denied reads, and
self-reads do not pulse. Direct filesystem reads are not observable by the graph.
This activity does not enqueue a message, spend a run budget, or mark an agent busy.
