# Remote panes in one space

**Proposal. Nothing on this page is implemented.** Today a window shows one
server, and a space holds panes from that server only.

Goal: put a terminal or Chromium pane from another computer into a space, next
to local panes, and wire agents across computers.

## Terms

| Term | Meaning |
| --- | --- |
| Home server | The server that owns the space: its layout and its graph. |
| Owner | The server that runs a pane's program. |
| Remote pane | A pane whose owner is not the home server. |
| Viewer | Any Graffitty app showing the space: desktop, phone or another computer. |

## What the user does

1. **Drag a server into the space.** Drag **This Computer** or another server
   from the Sessions panel. The compact Sessions view supports the same drag.
2. **Drop creates a terminal.** It runs on the dragged server.
   - Dropped on empty space, it gets the size of a new terminal in Main View.
   - Dropped in Main View, it splits the pane under it, as tiling a dragged
     pane does.
3. **The CLI does the same.** `gft pane run --server <alias>` starts the pane on
   that server and shows it in the caller's space.
4. **Chromium follows its terminal.** Chromium opened from a remote terminal
   runs on that terminal's owner.
5. **A split stays on the same server, in the same folder.** Splitting a remote
   terminal starts the new one on that terminal's owner, in the working
   directory the split pane is in. Every split entry point that keeps the
   folder for a local pane does the same for a remote one.
6. **The status strip names the server.** Its first line shows the server icon
   and alias on a remote pane. It never shows the word "remote". A pane owned
   by the home server shows neither, on every viewer, a phone included.

## Two intents, kept apart

A remote server can be used in two ways. Every entry point must make clear
which one it does.

| | Work in the remote session | Bring a remote terminal here |
| --- | --- | --- |
| Pane is shown in | The remote server's session | The current session, or the home server's session named with `-t` |
| Layout and wires owned by | The remote server | The home server |
| Sessions panel | Click the server or one of its sessions | Drag the server into the space |
| CLI | `gft pane run -t <alias>/<session>` | `gft pane run --server <alias>`, with an optional `-t <session>` |
| Status | Exists today by switching servers | This proposal |

- **`-t` says where the pane lives.** It keeps the meaning it has on other
  commands: act on that server's own session.
- **`--server` says where the program runs.** The pane lives in the caller's
  current session unless `-t` names another session of the home server:
  `gft pane run --server build-box -t work`.
- **`--server` with a `-t` on another server is rejected.** `-t <alias>/…`
  already puts the pane in that server's own session.
- **The Sessions panel labels the drop.** While dragging, the space shows
  "New terminal on `<alias>`". A click never creates a remote pane here.
- **A remote pane shown here is not a tile in the owner's sessions.** The owner
  groups it in a lent session, see [On the owner](#on-the-owner).

## One set of flags

The same flag means the same thing on every command.

| Flag | Meaning | Commands |
| --- | --- | --- |
| `-t, --target` | The existing pane or session to act on, or the session a new pane lives in | Every command that names one |
| `--server <alias>` | The server that runs a new pane shown in a session of the home server | Every command that creates a pane |
| `--side <side>[:<pane>]` | Where the new pane sits, as in `right:t3` | Every command that creates a pane |

- **One target grammar:** `tN`, `cN`, `:tab.pane`, `session:tab.pane`, and the
  same forms after `<alias>/`.
- **Commands that create a pane:** `pane run`, `chromium new`, `graph spawn`
  and `3dmodel`. They all gain `-t` and `--server`.
- **Commands missing the short `-t` today:** `pane place`, `pane rename`,
  `tab rename`, and `effects hold`, `list` and `release`. Add it.
- **No `--on`.** `effects hold --on` already means something else.
- **No second spelling** for any of these flags.

## Rules

- **Programs stay on the owner.** The home server never starts a local shell or
  a second browser for a remote pane.
- **The home server stores the layout and every wire.** The owner stores no
  cross-server wire.
- **One format per boundary.** Reuse the terminal scene transaction and the
  Chromium video stream unchanged.
- **A viewer connects to the home server only.** The home server relays remote
  panes, so a phone sees a remote that only the home server can reach.
- **No chains.** An owner exports only panes it runs. The home server rejects a
  remote pane that points at another remote pane or at itself.
- **The owner resolves the working directory.** A split sends the owner the
  pane to split, never a path. The home server does not read, store or check a
  remote folder.
- **Removing a remote pane detaches it.** Closing its program is a separate,
  explicit action.

## How a remote pane is stored

The home server gives each remote pane an ordinary local address such as `t12`.
`workspace_state` and the graph node also carry the owner:

```json
{ "server": "build-box", "hostname": "build-box.example", "pane": "t7" }
```

Every node carries this owner reference, including the home server's own panes.
"Remote" depends on who reads it, so a yes/no flag is not enough.

<details>
<summary>Code that assumes one server today</summary>

- A window owns one connection, and each pane map uses a bare number as its key
  (`frontends/gpui/src/main.rs`).
- The server keeps only subscriptions for the connection's own workspace
  (`apps/server/src/lib.rs`, `subscribe`).
- Pane addresses are `t<n>` and `c<n>` with no owner
  (`crates/protocol/src/pane_id.rs`).
- `graph.connect` requires both ends in the same workspace and tab
  (`apps/server/src/regroup.rs`).
- Mobile has no SSH. A desktop SSH tunnel belongs to its window.

</details>

## Terminal and Chromium transport

| Pane | Home server does | Not built |
| --- | --- | --- |
| Terminal | Subscribes to the owner, keeps a committed replica, and replicates it to each viewer with its own `scene_ack` credit. | A second cell or VT format |
| Chromium | Forwards encoded video with remapped pane and frame IDs. Keeps the header's epoch, sequence, keyframe, size and region. | Decoding, re-encoding, GPU frame sharing across servers |

- Input, paste and resize go viewer → home server → owner.
- A stalled viewer restarts at a keyframe. Other viewers are not affected.
- Each leg picks WebSocket or UDP video on its own.
- **Size works as it does today.** The home server resolves its viewers' size
  claims (`apps/server/src/size_claims.rs`) and sends the owner one size, as
  any client would.
- **A viewer keeps one video link.** Remote Chromium video arrives from the
  home server on the link the viewer already has.

## On the owner

The owner shows the panes it lends, so no shell runs there unseen.

- **One lent session per home server.** The owner's Sessions panel lists
  "Shown on `<home alias>`" while that home server shows at least one of its
  panes. The row goes away with the last pane.
- **Closing works there.** Closing a pane in the lent session ends its program.
  The home server then shows the pane as gone.
- **Its own simple arrangement.** An automatic grid, with no Main View. The
  owner does not know the home server's layout and saves none of its own.
- **Size follows the home server.** The lent session never resizes a pane. It
  scales or letterboxes it.
- **Typing is allowed.** It is the owner's own machine. Two people typing works
  as it does for two devices on one session today.
- **No wires.** The graph belongs to the home server.

## Permissions

- A new remote pane is **view-only** until the owner grants typing.
- Showing a remote pane to further viewers needs the owner's **onward sharing**
  grant.
- The home server checks each viewer's input. The owner checks that the home
  server's link asks only about panes the owner runs.
- Credentials stay outside `workspace_state` and checkpoints.

## Agent graph across servers

The home server enforces Read, Send, mute, expiry and run limits. The owner runs
the hooks and the agent delivery, and reads its own transcripts.

### Messages carry server identity

`Graph::enqueue_at` builds every event: message, turn completed, waiting and
error. Add these fields there:

| Field | Value |
| --- | --- |
| `source`, `target` | Unchanged. The home server's `tN` addresses. |
| `source_server`, `target_server` | Owner reference of each end. |
| `same_host` | `true` when both ends share an owner. Agents read this instead of comparing owner references. |
| `sessions[*].server` | Owner reference of the transcript. |
| `sessions[*].path` | Omitted when the transcript's owner differs from the recipient's. |

The header shows it inside the existing parentheses, so header parsers keep
working:

```text
[Graffitty message from t12 (local; Codex, <model>); event …; run …]
[Graffitty message from t12 (remote: build-box/t7; Codex, <model>); event …; run …]
```

- **Reply address:** always the leading `tN`, for `gft graph send --to` and
  `gft graph read --node`. `build-box/t7` is information only.
- `gft graph list` and `gft graph adjacent` show the same owner reference.
- The agent guide text says a remote peer's files are not on this computer.

### Transcripts are read in place

`graph.read` already returns 512 KiB chunks by offset.

1. The home server checks Read.
2. It forwards the pane and offset to the owner.
3. The owner reads its own transcript and returns the chunk without a path.
4. The home server pulses the Read wire.

Never copy a whole transcript. Never accept a path from another server.

### Reading a remote agent's session

An agent on one computer can read a Claude, Codex or Antigravity session that
lives on another, over the Graffitty link. No SSH is needed.

- **The owner does the parsing.** It knows each provider's session format and
  answers from its own file. The reader needs no parser and no file.
- **A request names panes, never a path or a command.** The owner serves only
  the session of a pane it runs and lends to that home server.
- **Several panes in one request.** The caller lists each pane. There is no
  folder, wildcard or "all sessions" form.
- **A fixed set of read operations.** Nothing else on the owner is reachable.

| Operation | Returns |
| --- | --- |
| Reference | Provider, session ID, title, current length and turn count. Exists today without title and turn count. |
| Chunk | Up to 512 KiB of the raw file from a byte offset. Exists today. |
| Tail | The last `n` turns. |
| Since | Turns added after a cursor, and the next cursor. |
| Turns | The list of turns: index, role, time, byte range and a one-line summary. |
| Turn range | Turns `from` to `to`. |
| Around | One turn plus `before` and `after` turns next to it. |
| Search | Turns whose text matches a phrase or regular expression, each with an excerpt and `context` turns around it. |
| Tool calls | Tool name, arguments and result size of each call, for all turns or a range. |
| Tool result | The output of one tool call, paged. |
| Files | Paths the session read or changed, with the turns that touched each. |

Options that every turn operation accepts:

- **Role:** user, assistant or tool.
- **Kind:** text, reasoning, tool call or tool result.
- **Form:** `digest` (default) gives the text of each turn and one line per
  tool call: its name and its file or description. `full` gives everything.
- **Limit per item:** cut each text to `max_chars`, and say that it was cut.
- **Time and range:** from and to, as times or turn indexes.
- **Order:** oldest first or newest first.

Search also accepts:

- **Several patterns**, all of which must match, so a second pass is not needed.
- **Excerpt width** around the match.
- **Count only**, per pattern.

<details>
<summary>What these operations replace</summary>

Taken from 456 distinct shell commands in which agents read a Claude, Codex or
Antigravity session. They used `graph.read` or opened the file.

| Seen today | Share | Covered by |
| --- | --- | --- |
| Read the size, then the last few tens of KiB, repeated to watch an agent | 92, and 215 repeats | Tail, Since |
| Keep assistant text and one line per tool call | 122 | `digest` form |
| Cut every item to a few hundred characters | 218 | Limit per item |
| Search, then narrow with a second search | 56 | Search with several patterns |
| Newest match first | 91 | Order |
| Read by step or line index | 46 | Turn range, Around |
| Count matches | 34 | Search, count only |
| User prompts only | 26 | Role |
| Read a session on another computer over SSH | 28 | This section |
| List sessions and their titles | 11 | Reference |

Reading many sessions at once (70) is covered by listing the panes. Reading a
whole folder of sessions is left out on purpose.

</details>

Several panes at once:

- **Which operations:** Reference, Tail, Since, Search, Tool calls and Files.
  The others read one pane.
- **Read is checked per pane.** A pane without Read, or on an owner that is
  offline, returns its own error. The other panes still answer.
- **The home server splits the request by owner** and sends each owner only its
  own panes.
- **Answers are grouped by pane,** each with its owner reference. The size cap
  applies to the whole answer, shared evenly.
- **At most 16 panes** in one request.

A reader narrows down in steps: Tail or Search to find the place, Around to
read what led to it, Tool result for one output. Chunk stays for anything the
parsed forms do not cover.

- **One parsed form for all providers.** The parsed operations return the same
  shape for Claude, Codex and Antigravity, as `agent.event` does for hooks.
- **Every answer is bounded.** Each operation has a size cap and pages with an
  offset or index.
- **Read still gates it.** The home server checks the Read wire first and
  pulses it, as for a chunk.

Everything except Reference and Chunk is new work. They also serve local reads, so build them
first as local `graph.read` operations, then forward them.

<details>
<summary>Local path uses to replace first</summary>

These need no remote support and can change on their own.

- `graph.read` opens `transcript_path` on the home server (`apps/server/src/lib.rs`).
- `enqueue_at` calls file metadata on the path and writes it into the event
  (`crates/workspace-core/src/graph.rs`). Pass the owner's checkpoint instead.
- Prompt nodes open the session path directly (`apps/cli/src/prompt_nodes.rs`).
  Page through `graph.read` up to the checkpoint offset.
- Parallel forwards `sessions` unchanged (`apps/cli/src/parallel.rs`).

</details>

### Delivery

- **Owner → home server:** the owner computes the completion text, outcome and
  checkpoint offset, then sends normalized events.
- **Home server → owner:** the home server checks Send and queues. The owner
  delivers to the agent on its own computer.
- **Graph commands inside a remote pane** go to the owner's local socket. The
  owner forwards them to the home server as that pane's `tN`.

## When the owner is offline

| Thing | Behavior |
| --- | --- |
| Pane and wires | Stay in place. The pane dims and shows as offline. |
| `graph.read` | Returns `remote_offline`. |
| `graph.send` | Waits in the home server's queue. Mute and expiry still apply. |
| Reconnect, same owner run | Resubscribe and resume delivery. |
| Reconnect, owner restarted or pane closed | Clear that pane's queue and show the reference as gone. |

The home server's other panes stay usable throughout.

## Checkpoints

- Save the owner reference and the wires. Never save remote scene content.
- Restore a remote pane as offline until its link attaches.
- Never replay queued messages.
- A checkpoint on the home server does not checkpoint the owner's programs.
- Edit the v1 checkpoint schema in place.

## Versions

New servers and apps write only the current form. For one month after the first
release with remote panes, they also accept the earlier form:

| Boundary | Earlier form | Read as |
| --- | --- | --- |
| Handshake | No remote-pane feature name | Normal use continues. Remote-pane actions on that server are refused. |
| Graph event | No `source_server`, `target_server`, `same_host` | Same host |
| Message header | No `local` or `remote:` tag | Local |
| `workspace_state`, graph node, v1 checkpoint | No owner reference | Owned by the home server |

- The refusal names the server and the minimum version it needs.
- The protocol version stays at 1. No version bump, second parser or alias.
- No relay or second protocol for an older server.
- After the month, require the fields and the feature name, and remove the
  fallbacks. The dates live in `AGENTS.md`.

## Order of work

1. Owner reference on graph nodes, session references and `workspace_state`.
2. Replace the local path uses above.
3. Home server link to an owner, then one relayed terminal.
4. Several viewers, reconnect and revocation.
5. Drag from the Sessions panel, `gft pane run --server <alias>`, splitting a
   remote terminal in its folder, and the status strip.
6. Chromium relay, and Chromium opened from a remote terminal.
7. Graph bridge: events, notices and delivery across the link, and the parsed
   session reads.
8. Checkpoints, and an SSH tunnel owned by the home server.

Step 3 is done when one remote terminal survives a viewer disconnect and shows
on two viewers at once.

## Not built

- Raw image snapshots of a pane.
- A client-only overlay the home server does not know about.
- An opaque tunnel through the home server.
- Transcript copies or caches.
- General remote file reads.
