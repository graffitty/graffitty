# Checkpoints

Save a workspace so you can reopen its layout and resume agent conversations
after a crash. Restoring starts new processes; it cannot recover running memory,
terminal scrollback, or unsaved editor buffers.

## Save and restore

Open **Sessions (<img class="menu-icon" src="../images/menu/panels-top-left.svg" alt="" width="18" height="18">) → Checkpoints…**. Choose **Save** or **Restore** at the top.

- **Save** keeps your sessions in a file on the server you choose.
- **Restore** brings saved sessions back in the background.

1. With several servers connected, choose one.
2. To restore, choose a checkpoint under **Manual** or **Auto**. Each shows its name, age and number of sessions, tabs, panes and agents.
3. Clear the sessions you don't want. All are checked at first; **All sessions** checks or clears them together.
4. To save, type a name if you want one.
5. Select **Save** or **Restore**.

The preview starts with every pane in sight. The blue **Main View** outline marks what
the workspace shows first; panes outside it float around it. Panes, titles, ports and
wires look as they do in the workspace. Each pane shows its agent and folder instead
of its text.
Select a session to see it, or a tab above the map. Drag or scroll to move the map,
and pinch or **Ctrl/Cmd**+scroll to zoom. The corner button shows every pane again.

Drag the divider beside the lists to make them wider or narrower. Double-click it for the usual width.

To rename a checkpoint, choose **Restore**, then right-click it (long-press on a phone) and select
**Rename…**, or select its pencil. **Enter** or a click elsewhere saves the name; **Escape** keeps
the old one. Without a name, the list shows its age.

| Key | Does |
| --- | --- |
| **Up** / **Down** | Move in the list |
| **Space** | Check or clear the session |
| **Left** / **Right** | Switch between Manual and Auto in the checkpoint list |
| **Tab** | Go to the sessions, and back to the name or checkpoint list |
| **F2** | Rename the selected checkpoint |
| **Enter** | Save or restore |
| **Escape** | Close |

A save includes sessions without an open window and records where visible windows are. Sessions with only browser panes are skipped. **Auto** holds automatic saves, including those at agent session starts and ends. If a server disconnects, reconnect before restoring. A remote restore starts shells without relaunching saved agents or nodes.

Restore keeps your current windows and selection unchanged. When it finishes, choose **Open session** in the notification to show the restored session in this window. The **Sessions** panel lists it too. If sessions from the same checkpoint are still open, Graffitty asks whether to open them or restore another copy. Sessions keep their explicit names when available. Unnamed sessions use automatic titles.

For an automatically named session, the checkpoint stores `session_name` as
`null` and records the title in `automatic_name` when available. This label
helps you identify the session in the file. Restore computes the title again
from the restored working directories.

The agent count shows how many Claude, Codex, Antigravity, OpenCode and Pi panes have a saved conversation. A pane with an unresolved conversation opens as a shell.

On mobile, the dialog stacks the lists above the preview and lists only connected servers.

From a Graffitty terminal:

```sh
gft checkpoint save
gft checkpoint list
gft checkpoint restore
```

Name a checkpoint or choose its sessions. Repeat `--session` for each one, by name or ID:

```sh
gft checkpoint save --name "Before the upgrade" --session api --session docs
gft checkpoint restore --preview
gft checkpoint restore --session docs
```

`gft checkpoint list` shows each name. `restore --preview` prints the saved
sessions, tabs and panes and restores nothing. Without `--session`, a save or
restore includes every session. A name has at most 80 characters.

Name a saved checkpoint, or change its name. `--checkpoint` takes a path or a
number from `gft checkpoint list`, where 0 is the newest. An empty name removes it:

```sh
gft checkpoint rename --checkpoint 0 --name "Before the upgrade"
gft checkpoint rename --tag auto --checkpoint 2 --name "Last good layout"
```

The checkpoint keeps its age and its place in the history. A later automatic
save no longer replaces an automatic one you named, but it still leaves the
history once enough newer ones follow.

CLI saves include the same terminal sessions on the selected local server. Restore uses the newest manual checkpoint by default. Run `gft session list` to see the restored sessions. Restore starts the local server if needed and leaves desktop windows alone.

Restore is always something you start; Graffitty never restores by itself.

## Pane IDs stay the same

A restored pane, chromium, or tab keeps the ID it had when it was saved, so
`t7` still names the same pane in commands, scripts, and graph connections.

An ID that a live pane already has is replaced by a new one, for example when
you restore beside the original windows. `gft checkpoint restore` lists those
under `renumbered`. Imported checkpoint files always get new IDs.

## Know what comes back

| Restored | Left behind |
| --- | --- |
| Tabs, pane layout, names, directories, shell | Running process state and scrollback |
| Agent conversation references | Transcript files; keep the originals |
| Graph connections and opted-in node state | Queued and in-flight messages |
| Filetree roots and placement | Expanded folders and unsaved buffers |
| Browser URLs and profile choice | Forms, scroll position, JavaScript state |

Claude, Codex, Antigravity, OpenCode, and Pi can resume saved conversations. OpenCode and Pi
need [agent integration](../agents/agent-setup.md). Unresolved programs reopen as shells.

Antigravity resumes in the same profile, on the shared server if it used one. On
Windows, [start it with Graffitty](../agents/antigravity.md) if it uses another
profile or `--log-file`; otherwise its pane reopens as a shell.

Local history reopens each pane with its saved shell. Through January 12, 2027, checkpoints missing that field use the restoring server’s default shell. Imported checkpoints use the destination’s shell.

Persistent browser profiles keep saved logins. Unavailable profiles fall back to
temporary storage; missing directories fall back to a surviving parent or home.
Missing worlds fall back to the built-in Flat world.

## Automatic saves and older checkpoints

Automatic checkpoints are enabled by default. The server saves about 10
seconds after the workspace changes, when an agent session starts or ends, and
once more when it shuts down. It keeps 20 entries separately from manual saves.

See [Checkpoint settings](checkpoint-settings.md) to change those defaults,
choose older entries, or import a checkpoint file. Imported files reopen saved
commands as shells; only local history may relaunch commands.

## Repeated notifications

Identical messages in the same window share a card while visible or queued.
The number beside the title shows how many times the message arrived.
After dismissal, the next message starts a new card. Uploads and server
storage warnings keep their own progress and retry controls.

## When server storage fills up

Free space on the server shown in the warning, then select **Retry**. If the
warning says **Storage quota exceeded**, free space owned by the server user
or increase that user's quota. The notification names each affected save. You can also find **Retry** in
**View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Notifications Panel** until the server saves successfully. Open terminals can continue showing output and
receiving input while Graffitty's recovery files cannot be written. Programs
inside a terminal can still fail when they need to write their own files.

A newly attached client sees the current warnings for that server. If the
connection drops before the server reports a cause, a **Server disconnected** notification appears in the workspace.
Repeated losses share one card. Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Notifications Panel** for the count
and affected server names. Retrying an offline server leaves the count unchanged. Graffitty detects storage failures during file operations
without checking free space on a timer.

If the device displaying a remote workspace cannot save its view, open
**View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Notifications Panel**. A warning identifies full storage or an exceeded
quota on that device. Free space there and Graffitty retries the pending view
at the next autosave.
