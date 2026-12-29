# Configuration

## Which file should I use?

| File | Where it lives | What it controls |
| --- | --- | --- |
| [`server.toml`](server-configuration.md) | On the computer running the session | Defaults shared by connected clients, including the shell, environment variables and scrollback limit for new terminals |
| [`client.toml`](#configuration-files) | On each device running Graffitty | Your choices for that device, including worlds, typing effects, shortcuts and touch controls |
| [`remembered.toml`](#what-graffitty-saves-automatically) | In each device’s state directory | Choices Graffitty saves automatically, including panel sizes, window positions, the selected tab and per-world settings |

For example, a phone and a laptop can use different worlds while connected to
the same terminal. The shell runs on the session host. Each device draws its
own view and remembers its own layout.

**To keep a setting fixed**, put it in `client.toml`. **To remember the last
menu choice**, leave that setting out. Graffitty reads built-in defaults,
then `remembered.toml`, then `client.toml`, then any explicit `--config` files.
The last value for each key wins. [Layering and reload](#layering-and-reload)
explains when changes take effect.

The server saves [session checkpoints](../everyday-use/checkpoints.md)
separately. Saved connections live in `remote-connections.json`.

## Find a setting

| Change | Guide |
| --- | --- |
| Colors, cursor, selection, typing effects | [Terminal appearance](configuration-appearance.md) |
| Linux title bar | [Window decorations](../everyday-use/multi-window.md#window-corners-and-decorations) |
| Desktop display scaling and the UI scale override | [Desktop UI scale](configuration-workspace.md#desktop-ui-scale) |
| Tiling, worlds, pane padding, transitions | [Workspace appearance](configuration-workspace.md) |
| Shortcuts, prefix, command palette, menus | [Keyboard and menus](configuration-keyboard.md) |
| On-screen keys and buttons | [Touch controls](../everyday-use/touch-controls.md) |
| File browsing and a custom editor | [Filetree](../everyday-use/filetree.md) |
| Microphone transcription | [Dictation](../everyday-use/dictation.md) |
| Shell, fonts, server defaults | [Server settings](server-configuration.md) |
| Browser logins | [Chromium profiles](chromium-profiles.md) |
| Neovim and tmux pane navigation | [Navigation setup](nvim-tmux-navigator.md) |
| JavaScript panels | [Mods](../developers/automation-and-extensions/mods.md) |

## Configuration files

- **Desktop:** `~/.config/graffitty/client.toml`.
- **Android:** `client.toml` in the app's private `config` directory.
- **Override:** `XDG_CONFIG_HOME` changes the configuration directory.
- **Server settings:** shells, fonts, dictation, navigation, and the filetree command belong in `server.toml` on the session host.

Validate before restarting:

```sh
gft-gui --check-config
```

## What Graffitty saves automatically

Graffitty leaves your `client.toml` and `server.toml` untouched when you save settings.
The [terminal effects upgrade](#upgrading-terminal-effects) is the one-time exception for client files.

On desktop, Graffitty writes UI choices to `~/.local/state/graffitty/remembered.toml`.
Mobile uses `remembered.toml` in the app’s private state directory.

| Section | Saved choices |
| --- | --- |
| `language`, `[main_view]` | Interface language and Main View sizing |
| `[server.remote]` | Host sharing switch, listen address and port beside the server connection file |
| `[docks]` | Panel order, sizes, visibility and floating positions across windows |
| `[windows.<display-id>-<server-hash>]` | Window bounds relative to the display, workspace, selected tab and window-specific panel layout |
| `[effects]`, `[effects.terminal]`, `[touch]`, `[worlds.<id>]` | Effect choices, scroll gesture and per-world settings |

Explicit settings in your TOML files take precedence at startup. [Remote sharing](../remote-access/connection-settings.md) stays off if either file disables it. Use `--no-config` to skip reading and
writing remembered client choices and layouts.

### Upgrading terminal effects

Through January 21, 2027, open Graffitty once on each device to move
`[terminal.effects]` to `[effects.terminal]` in the client settings and
remembered choices it loads. Include any extra `--config` files you use.
If both sections exist, the new value wins for each individual setting.
Read-only files work in memory during the upgrade period. Update their
source before January 22. A server restart alone cannot update other devices.

## Layering and reload

| Priority, lowest first | Source |
| --- | --- |
| 1 | Built-in defaults |
| 2 | Remembered settings from `remembered.toml`, unless `--no-config` |
| 3 | Automatic `client.toml`, unless `--no-config` |
| 4 | Explicit `--config=PATH.toml` files, in command order |

Later values win. Tables merge by key; arrays replace earlier arrays.
For example, a later `[world] runtime_dirs` list replaces the earlier list.
`--no-config` still allows explicit files. Worlds may override appearance.

| Change | Apply it |
| --- | --- |
| Client file | Validate, detach sessions to keep, then close the detached window and relaunch |
| Server file | [Save a checkpoint and restart the server](server-configuration.md#reload-server-configuration) |
| Fonts dialog | Immediate; no restart |

**Kill Session** ends the selected session and its programs.

## Interface language

- Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Language**, or set `language = "ko"` at the top of `client.toml`.
- `"auto"` uses the device's system language.
- Each client keeps its choice when switching servers.

## Notifications

- **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Notifications Panel:** open notification history.
- Hover a notification to pause dismissal. If resizing hides it, the timer restarts when it returns.
- Drag or swipe a notification to the right to dismiss it. Clearing history fades out visible cards and drops waiting notices.
- Changing the interface language also updates Graffitty notices in history. Page titles and error details stay as received.
- History keeps the last 1,000 notices until cleared or the app exits.

## Desktop file locations

| Kind | Default | Override base |
| --- | --- | --- |
| `config` | `~/.config/graffitty` | `XDG_CONFIG_HOME` |
| `data` | `~/.local/share/graffitty` | `XDG_DATA_HOME` |
| `cache` | `~/.cache/graffitty` | `XDG_CACHE_HOME` |
| `state` | `~/.local/state/graffitty` | `XDG_STATE_HOME` |

**Server log:** `state/server.log` holds today's lines. Each earlier day moves
to `server-YYYY-MM-DD.log` and is deleted after 14 days.

If a local connection times out during authentication, the server may still
own live sessions. Graffitty stops that connection attempt without replaying
it. Leave `server.lock` in place. Check `state/server.log` and try
`gft session list` before attempting recovery.

## Paths in client.toml

File paths (fonts, sounds, mods, worlds, `[world] runtime_dirs`, and
`SwitchWorld` menu items) may start with `~/` or with one of the kinds above:

```toml
[world]
path = "%(data)/worlds/bistro"
```

`%(config)`, `%(data)`, `%(cache)` and `%(state)` are the directories in the
table, including their overrides.

Relative font, mod, world folder and `runtime_dirs` paths resolve beside the
file that sets them. A bare `--config=client.toml` counts as a file in the
folder Graffitty was started from. Sound paths and world ids are used as written.
