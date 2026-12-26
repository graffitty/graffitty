# Set up Antigravity

**The standard `agy` command can’t receive Graffitty messages on its own.**
Use `gft agent run agy` to connect the interactive client to the shared
`agy` server and link the conversation to your Graffitty pane. The alias
lets you keep typing `agy`.

## 1. Install the hooks once

```sh
gft integrate agent agy --apply
gft integrate agent agy --status
```

`--status` verifies the installation.

If the `agy` server is already running, finish active turns, close its clients
and run `gft agent run agy server stop` so the next start loads the hooks.

## 2. Set up the `agy` alias

Add the alias to your shell profile or replace your existing `agy` alias.

=== "Zsh / Bash"

    `~/.zshrc` (Zsh) or `~/.bashrc` (Bash)

    ```sh
    alias agy='gft agent run agy'
    ```

=== "Fish"

    `~/.config/fish/config.fish`

    ```fish
    alias agy 'gft agent run agy'
    ```

=== "PowerShell"

    Add this function to `$PROFILE`.

    ```powershell
    function agy {
        if ($MyInvocation.ExpectingInput) {
            $input | & gft.exe agent run agy @args
        } else {
            & gft.exe agent run agy @args
        }
    }
    ```

In a new Graffitty pane, run `agy`. If ACP can create an empty conversation,
the graph ports appear before your first prompt.

To resume with graph delivery, use `agy -- --continue`. The first `--`
tells Graffitty to pass the remaining options to the connected client.
Without the alias, use `gft agent run agy -- --continue`.

Outside Graffitty, the alias runs `agy` directly.

[Checkpoints](../everyday-use/checkpoints.md) save the conversation and profile
of each pane, with or without the alias. Restoring resumes the conversation; other
options, such as `--model`, are not saved.

??? info "What `gft agent run agy` does (technical details)"

    1. Starts the shared server with `agy server start` if needed.
    2. For a fresh conversation, briefly runs `agy acp` and requests an empty conversation with `session/new`. It closes ACP as soon as it gets the ID. This lets you send the first prompt through the graph. If ACP is unavailable, the ports appear once the interactive client starts a conversation.
    3. Opens the usual interactive client with `agy --server --conversation <ID> --log-file <temporary-file>`. Each pane has its own temporary log. The launcher watches for `Streaming conversation <ID>` to register the right conversation with Graffitty, even when you switch conversations.
    4. Subscribes to `graph.watch` and checks the pane’s inbox on changes. It delivers one message at a time while the client is idle. A lock in the conversation’s log directory prevents two panes from delivering to the same conversation.
    5. Uses the hooks to report turn starts and relay replies. On normal exit, the launcher removes the temporary log and leaves the shared server running.

## Use another profile { #custom-profile }

Use the same `--home` path for the hooks and the alias.

```sh
gft integrate agent agy --home "$HOME/.gemini-work" --apply
alias agy='gft agent run agy --home "$HOME/.gemini-work"'
```

## Remove the integration

```sh
gft integrate agent agy --remove --apply
```

Remove the alias or function from your shell profile.
