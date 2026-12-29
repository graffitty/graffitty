# Copy, search, and navigate

Press **Ctrl+Shift+F** to search terminal output. Press **Esc** to leave.

## Copy text with the keyboard

1. Press **Ctrl+Shift+X** to open copy mode.
2. Move with the arrow keys.
3. Press **v** to start selecting.
4. Move to the end of the text.
5. Press **y** to copy and leave.

For more motions, see [Copy mode keys](copy-mode.md).

## Change a mouse selection

**Shift+click** (or Shift+drag) resizes the selection instead of starting a new one:

- **Outside it:** it grows to the click, keeping the other end.
- **Inside it:** the end you dragged last moves there, so it shrinks from that side.
- A double-click (word) or triple-click (line) selection grows by whole words or lines.

With no selection, Shift+drag selects, even in programs that use the mouse.

In Messages, About and log viewers, double-click a word and click again
within 400 ms and six points to select the line. Drag on the fourth press
to start a new character selection.

## Find something quickly

| Task | Shortcut |
| --- | --- |
| Search output | **Ctrl+Shift+F** |
| Select a URL, path, or other recognized item | **Ctrl+Shift+Space**; see [Quick Select](quick-select.md) |
| Copy the last completed command's output | **Ctrl+Shift+O** |
| Move between shell prompts | **Shift+Up / Down** |

At a shell prompt, press **Shift+Up** repeatedly to reach the start of
scrollback. **Shift+Down** goes through later prompts and back to live output.
Shell integration supplies the prompt marks and command boundaries. Supported
local shells get it automatically.

Search, copy mode, and Quick Select hold the displayed output still. Your program
keeps running. Leaving the mode shows the new output; press **r** in copy mode
to refresh sooner.

## Open a link

**Ctrl-click** or **Cmd-click** a link to open it. Hover to see its destination.

Right-click a link to copy its address, open it in your device's browser, or
show it in a Graffitty Chromium pane. The Chromium pane runs on the terminal's
server. Remote clients can copy non-web links but cannot open them.

## Integrate a shell or application

See [shell integration and terminal protocols](../developers/automation-and-extensions/terminal-integration.md)
for remote shell setup, clipboard permissions, and application integration.
