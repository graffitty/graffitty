# Saved servers

Manage connections after [setting up remote access](index.md).

On iPhone and iPad, tap **‹** immediately to the left of the tab strip’s **⌄** menu to return to the server list. Your sessions keep running.

Press Tab to move between a server and its action menu. Enter or Space opens
the focused item. Use the arrow keys to move through available actions and
Escape to return to the menu button. Opening a session menu on another server
keeps your current session in front.

## Remember an SSH host

On desktop, connect once with `gft remote connect user@computer` to save the SSH destination after login and show its session in the current window. You can also add or edit `ssh://user@computer` in **Sessions (<img class="menu-icon" src="../images/menu/panels-top-left.svg" alt="" width="18" height="18">) → Servers…**. A bare hostname uses WebSocket on port 7183.

If that server has its own password (`gft server --set-password`), `gft remote connect` asks for it in the terminal. If you chose **Remember password on this device**, Graffitty uses the saved one.

An SSH entry keeps the destination and selected session across tunnel restarts. A direct WebSocket address for the same computer has a separate entry. Clicking it opens a fresh tunnel; key-based SSH connections open in the current app. Expand **Connection log** below the SSH server status to read live SSH output. Scroll over a long log with the trackpad or mouse wheel to read earlier lines inside the card. Collapse the log to return to the compact card.

From **Sessions (<img class="menu-icon" src="../images/menu/panels-top-left.svg" alt="" width="18" height="18">) → Servers…**, click **Connect** to open a saved SSH server in the background. If OpenSSH needs input, **Servers** opens and focuses the answer field so you can type immediately.

If OpenSSH asks for an account password, a key passphrase, or confirmation of a host key, the prompt appears inside that server’s card, above the connection log. Standard SSH prompts use the app language. Hostnames, fingerprints, and custom challenges from the server appear as supplied. The password field is masked. Press **Enter** or click **↵** to submit, or click **×** to cancel.

Local sessions stay under **This Computer**. Remote sessions appear under their server name, with an `ssh://` address on SSH server cards. Disconnect keeps the profile and live programs. Remove forgets the profile without stopping remote work.

## Stop remote work deliberately

When a remote shell exits and its session ends, the window shows another available session on that server. If you opened the remote from a local workspace and its last session ends, the window returns to that local workspace.

Closing a client closes its tunnel and leaves remote programs running. To end one session, use **Kill Session**. A private server exits after its last session ends; a server with explicitly enabled remote access stays available for later connections.

On the remote computer, `gft server stop` stops an empty server. It refuses if sessions are still running. Use `gft server stop --kill-sessions` only when you intend to end all of that server's programs. An SSH-started private server that never receives a session exits after five idle minutes.

## Several computers at once

Use **Sessions (<img class="menu-icon" src="../images/menu/panels-top-left.svg" alt="" width="18" height="18">) → Servers…** to manage saved computers.

| Action | Result |
| --- | --- |
| Connect | Use the current desktop window. The server it showed stays connected. Select **This Computer** or another server in the Sessions panel to go back to it without signing in again. |
| Open in new window | Keep it beside the current workspace |
| Disconnect | End the connection to this server only. Keep the saved server and its running sessions |
| Remove | Forget the bookmark and saved password; does not stop the server |

- Switching servers restores each view's selected session, tab, pane, and camera.
- Temporary network loss leaves the workspace visible with offline status while retrying.
- Input typed offline is discarded, not replayed later.
- On Android, startup opens the server you watched last as soon as it connects. If it is offline or still connecting after 3 seconds, the next recent server that is connected opens instead; the rest keep connecting in the background. Disconnect removes a server from this list.
- **Detach** keeps programs running. **Kill Session** ends the selected session and its programs.

### Target a remote pane from the CLI

Saved servers have a stable CLI alias. Change it in **Server alias (CLI, optional)**.
With alias `build`:

```sh
gft pane list -t build/
gft terminal send-text -t 'build/t12' --text 'hello'
```

Use the pane IDs returned by `gft pane list`. The target needs no network port.
