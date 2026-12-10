# Tabs and panes

A tab groups related terminal, browser, and filetree panes.

## Create and arrange panes

| Task | Action |
| --- | --- |
| Move a pane to another tab or session | Drag its header over the destination tab or Sessions row. When it opens, move onto its canvas to see the live pane under the pointer. Release to place it or press Esc to return. |
| Split right/below | Click the split buttons in a terminal title bar |
| Split left/above | Right-click those buttons |
| Resize tiles | Drag a shared border; a shared corner changes both directions |
| Resize floating panes | Drag an edge or corner. On the focused pane, you can grab the blue outline itself. |

New panes tile inside Main and inherit the source directory.
Each tab keeps its own tiling and [spacing](../customize/configuration-workspace.md#adjust-pane-spacing).

## Keep less-used panes nearby

1. Zoom out to see the Main border.
2. Drag a pane outside to stash it without closing.
3. Drag its title inside the Main border and release where the tile preview appears. If the tab was floating, this pane becomes its first tile. Connected panes stay in the overview.

Double-click a title to fit its pane. **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Fit to Main Area** returns to Main. **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Fit to All Panes** zooms out to show every pane of the tab; choose it again to go back.

### Main View and Overview

- Typing in a pane inside Main brings the window back to Main View after a
  pan, a gesture, or a focus jump, as long as you did not zoom since. One
  keystroke is enough, and the window sizes Main again. This survives
  switching tabs.
- **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Overview**, a pinch, the wheel, or zooming back by hand stays in
  Overview until **Fit to Main Area**. The blue Main border shows while you
  are away from Main.
- In Overview, this window stops sizing Main for other devices.
- If the window or its side panels changed while you were away, returning to
  Main resizes the panes to fit. The panes grow or shrink in one smooth
  motion.

**View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Floating Pane Physics** lets floating panes push neighbors; disable it
to overlap them manually.

## Organize tabs

The prefix is **Ctrl+A**, released before the next key.

| Task | Action |
| --- | --- |
| New / next / previous tab | Prefix C / N / P |
| Find tab or pane | Prefix V |
| Reorder tab | Drag along tab bar |
| Move pane to existing tab | Hold title over tab, then drop into its content |
| Give pane a new tab | Drop title on tab bar |
| Move tab to a desktop window | Pull it outside the app |

Connected groups move together, including attached browsers/filetrees.
See [window transfers](multi-window.md).

## Related tools

| Need | Open |
| --- | --- |
| Browser | Chromium button in terminal title bar; each click creates a session. From a terminal outside the Main view, it opens to the terminal's right |
| Saved browser logins | [Profiles](../customize/chromium-profiles.md) |
| CPU/memory across panes | View → Resource Monitor |
| Focused pane details | View → Pane Status, or its context menu |
| Hide/restore side panels and status bar (docked panels slide toward their edge) | Cmd+B on macOS/iOS; Ctrl+Shift+B elsewhere |
| Fold a side panel to its compact rail, or widen it again | Double-click the gap between the panel and the terminals |
| Leave programs running | [Sessions](sessions.md) |
| Save a layout for later recreation | [Checkpoints](checkpoints.md) |

Panel positions return when shown again.

To resize one panel's text and controls, point at it and press the font size keys (Cmd+Plus, Cmd+Minus, Cmd+0 on macOS; Ctrl elsewhere). Each panel keeps its own size, and it is remembered with the panel's position. With the pointer over a terminal, the same keys change that terminal's font size. View → Toggle Side Panels offers the same toggle.

## CLI

```sh
gft tiling layout h_tiles
gft tiling balance-sizes
gft tiling view overview
gft tiling view main
```

`gft pane select -L/-D/-U/-R` includes floating neighbors;
`gft tiling focus left` stays tiled. Use `gft tiling --help` for options.

Layout commands work even when the Graffitty app is closed; the app shows the
result when you open the session. `view` and `focus` need the app showing the
session.

## Starting directories

`gft-gui --cwd /path/to/project` sets the launch directory.
Splits inherit their source and new tabs inherit the active terminal's directory.
Remote paths belong to the server filesystem.
