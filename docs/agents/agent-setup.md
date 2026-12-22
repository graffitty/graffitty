# Set up a coding agent

## Connect the agent to Graffitty

Install the integration once so your agent can send and receive messages
in Graffitty. Sign in to the agent’s CLI first.

For other agents, replace `claude` with `codex`, `agy` (`antigravity`),
`opencode` or `pi`.

```sh
gft integrate agent claude
gft integrate agent claude --apply
gft integrate agent claude --status
```

Open the agent in a Graffitty terminal.

- **Antigravity** also needs the [agy shell alias](antigravity.md#2-set-up-the-agy-alias) to connect to the shared server.
- **Pi** can load the changes with `/reload`.
- **OpenCode** requires version 2.0.32 or later. Restart its clients and server.

## Use another profile

For any agent, add `--home` with the absolute path to its configuration
directory. Use the same path for preview, installation, status and removal.

```sh
gft integrate agent claude --home "$HOME/.claude-work" --apply
gft integrate agent claude --home "$HOME/.claude-work" --status
```

Launch the agent with that profile too. For example, set `CLAUDE_CONFIG_DIR`
for Claude or use [an alias for that profile](antigravity.md#custom-profile) for Antigravity.

## Fix hook exit code 127

If Codex or Claude reports exit code 127, the agent may have a shorter
`PATH` than your terminal. Run the setup commands above for that account,
then reopen the agent. In Codex, use `/hooks` to review any pending changes.

On macOS and Linux, Graffitty hooks try the executable in `GRAFFITTY_BIN`,
then `gft` on `PATH`, then `~/.local/bin/gft`. If none is available, the
hook exits quietly. The `--status` check verifies the configuration on disk.
An already running agent may still have the previous commands in memory.

## See which agents need you

- Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Agents Panel** to see agents across connected computers and sessions.
- Check **Needs you** and **Done** for work requiring attention.

See [Agents and sounds](agents.md) for grouping and notification preferences.

## Give an agent workspace controls

Ask it to run `gft skill graph` to read the built-in guide for opening panes,
running programs, and connecting agents. For browser tasks, use `gft skill chromium`.
See [CLI skill guides](../everyday-use/cli.md#give-an-agent-workspace-instructions).

## Let agents work together

[Connect agents](connect-agents.md) to share a conversation or deliver a message
when another agent finishes.

## Remove the integration

```sh
gft integrate agent claude --remove --apply
```
