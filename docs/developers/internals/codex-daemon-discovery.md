# Automatic Codex discovery

Graffitty identifies the exact Codex thread in a pane before delivering graph messages.
It starts a turn on an idle daemon thread or steers its active turn. Embedded sessions use their native queue.

## How the match works

1. Find the foreground Codex process and its owned task-tool listener.
2. Locate the daemon from the `CODEX_HOME` that process started with, or `~/.codex`
   when it is not set. Where the system hides the environment, as on Windows, use
   the paths of its open SQLite or `log/tui/*.log` files. Log contents stay private.
   Read loaded main thread metadata from the daemon.
3. Require one thread whose task-server origin matches that listener.
4. Recheck the binding and process identity immediately before delivery.

Ambiguous or missing matches fail closed. Titles and the newest transcript are
not sufficient proof of identity.

Embedded sessions use a short-lived stdio app server and the queue database opened by the verified TUI process. The helper only adds, lists, or deletes queued messages. The original TUI dispatches them.

## When incoming delivery is unavailable

- Embedded sessions without a verifiable thread lock or native queue store.
- Remote daemons and incompatible configurations are outside this local path.
- Daemon recovery can restore a conversation without restoring its TUI metadata.

For missing metadata, exit that Codex TUI and run `codex resume <thread-id>` in the
same Graffitty terminal. Restarting Graffitty alone does not repair the binding.

See [protocol and validation](codex-discovery-protocol.md) for source references,
authorization checks, and recorded tests.
