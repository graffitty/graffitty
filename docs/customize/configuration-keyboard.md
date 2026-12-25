# Keyboard and menus

Edit `client.toml`; see [configuration](configuration.md) for its location.
Use [Keyboard shortcuts](../start-here/shortcuts.md) to look up the defaults.

## Change a shortcut

```toml
[bindings]
NewTab = "CmdOrCtrlShift+T"
SaveCheckpoint = "CmdOrCtrlShift+S"
```

`CmdOrCtrlShift` means **Command** on macOS/iOS and **Ctrl+Shift** elsewhere.
You can also use `Cmd`, `Ctrl`, `Alt`, and `Shift` directly.

An assignment replaces that action's defaults. To keep defaults, omit the action.
Each shortcut can belong to one action.

## Add several shortcuts or release a key

```toml
[bindings]
NewTab = ["CmdOrCtrlShift+T", "Prefix+C"]
Search = []
```

An array assigns several shortcuts. `[]` lets the terminal receive the action's
keys instead. Use names such as `Backslash`, `Minus`, and `Plus` for punctuation.

## Change the workspace prefix

The default is **Ctrl+A**: press it, release it, then press the action key.
For example, **prefix, C** opens a tab and **prefix, V** searches tabs and panes.

```toml
[prefix]
key = "Ctrl+B"
```

**Escape** cancels. Press the prefix twice to send it to the terminal.
The prefix's bare key, digits, `%`, `@`, `$`, and `:` are reserved for navigation
or passthrough.

## Add a menu item

```toml
[[menu.items]]
label = "View::Save checkpoint…"
action = "SaveCheckpoint"
```

`::` creates submenus. A matching label replaces the built-in entry.
Menus display shortcuts from `[bindings]`.

See the [reference](keyboard-reference.md) for action names, per-platform bindings,
conditions, sending text, and menu options. Use the
[workspace command line](../everyday-use/workspace-command-line.md) to run actions without binding a key.

## Leader keys and key tables

Use a leader to start a sequence. In this example, Space then F opens
search. Space then T enters a navigation table where J scrolls down a page.
Escape leaves the table. Choose a leader you can spare during ordinary typing.

```toml
[terminal]
leader = "Space"
sequence_timeout_ms = 800
key_sequences = [
  { keys = ["Leader", "F"], action = "search" },
  { keys = ["Leader", "T"], action = "activate_key_table:nav" },
]

[terminal.key_tables.nav]
one_shot = false
timeout_ms = 2000
bindings = [
  { key = "J", action = "scroll_page_down" },
  { key = "Escape", action = "pop_key_table" },
]

[terminal.modal_key_bindings]
search = [{ key = "Ctrl+J", action = "next" }]
copy_mode = [{ key = "Ctrl+J", action = "down" }]
quick_select = [{ key = "Q", action = "cancel" }]
```

A configured mode uses its own list of bindings. Leave a mode out to keep
its defaults. Use `unbound` to let a printable key reach the mode as text.
