# Notify the graph when Antigravity finishes a turn

Run this in its own pane, naming the Antigravity pane to watch:

```sh
uv run node.py t12
```

Connect **Antigravity watcher t12 / done → your coordinator's input**. Each
time Antigravity in `t12` goes from `working` to `idle` (its own OSC 7501
report), the node sends one text message with the pane and a completion ID:

```text
Antigravity finished in t12 (working → idle). ID: t12@2026-12-17T09:30:00.123+00:00
```

<details>
<summary>What counts, and what never does</summary>

- Sends only `working` directly followed by `idle` or `done`.
- Never sends at startup, even if the pane is already idle.
- Never sends twice for one turn: the ID is the history time of that `idle`.
- Never sends for `blocked` / `error` (waiting on you), a cleared status,
  Antigravity exiting, another program taking the pane, or the pane closing.
  A closed pane stops the node with exit code 1.
- Reads only `graph.list` (`program_status` and `status_history`). No screen
  text, escape capture, transcripts or credentials.

The host has no push API for program status, so the node polls every 5 s
(`--interval N`, minimum 1). `status_history` catches a turn that starts and
ends between two polls. If the host keeps no history, the node compares the
live state between polls and the ID ends in `@live`.

`done` is solid: the node sends on its own whenever the condition holds.

</details>
