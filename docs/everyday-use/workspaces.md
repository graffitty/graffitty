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

New panes tile inside Main View and inherit the source directory. The camera
stays where it is, also when you have zoomed or panned.
Each tab keeps its own tiling and [spacing](../customize/configuration-workspace.md#adjust-pane-spacing).

## Expand a tile

Click or tap the **diagonal arrows** in a terminal or Chromium title bar to
fill Main View. With a mouse, hover over the title to reveal the controls.
If the title bar is compact, zoom in first. The button is disabled for a
single tile and hidden on floating panes.

An expanded terminal fits more rows and columns at the same font size.
Graph connections follow the pane’s edges. As the pane grows, it blurs
the text it covers. The other tiles stay visible and their status strips
stay readable. Clicks inside the expanded pane go to that pane.

Switching sessions preserves the expanded pane. Return to the session to
pick up where you left off.

The **blue inward arrows** stay visible while the pane is expanded.
Click or tap them to restore the split. Hovering reveals the other controls
to the left, so the arrows and Close stay in place.
Using **Split**, **Chromium**, or **Filetree** in the expanded pane’s title
restores the tiled layout first so you can see the new pane.

Selecting another pane also restores it, including from the Agents panel or with
**Prefix** then **H**, **J**, **K**, or **L**.

| Goal | Action | What changes |
| --- | --- | --- |
| Expand or restore the focused tile | `ExpandPaneToMainView` | The pane fills Main View and keeps the original split for later |
| Fit the focused pane on screen | `FitToPane` | The camera moves and zooms. Press again to return |
| Frame Main View | `FitToMainView` | The camera returns to Main View. Press again to restore the previous view |
| Make sibling tiles equal | `BalanceTileSizes` | Each split divides its space evenly |
| Resize a floating pane | `ResizePaneToFitMainView` | The pane takes the size of Main View. On a tile this balances the splits |

Use the [key binding reference](../customize/keyboard-reference.md) to assign a
shortcut. **Prefix** then **E** runs `ResizePaneToFitMainView`.
Finish any pane move or resize first. Graffitty ignores this command while
a gesture or layout update is in progress.

## Present a Chromium page

Open **⋮ → Presentation mode** in the browser toolbar to hide the pane title,
tabs and address bar. The page fills its current pane. To fill Main View,
[expand the tile](#expand-a-tile) first.

- **Mouse** — Hover at the top center of the pane for half a second, then
  click **Exit presentation mode (hold Esc)**.
- **Touch** — Drag down from the top edge of the pane, then tap **Exit
  presentation mode**. The button follows your finger and settles into place
  when you lift it. It hides after three seconds.
- **Keyboard** — Hold **Esc** for 1.5 seconds. A short press still goes to
  the page.

## Keep less-used panes nearby

1. Zoom out to see the Main View border.
2. Drag a pane outside to stash it without closing.
3. Drag its title inside the Main View border and release where the tile preview appears. If the tab was floating, this pane becomes its first tile. Connected panes stay in the overview.

Double-click a title to fit its pane. **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Fit to Main View** returns to Main View. **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Fit to All Panes** zooms out to show every pane of the tab; choose it again to go back.

### Main View and Overview

- Typing in a pane inside Main View brings the window back to Main View after a
  pan, a gesture, or a focus jump, as long as you did not zoom since. One
  keystroke is enough, and the window sizes Main View again. This survives
  switching tabs.
- **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Overview**, a pinch, the wheel, or zooming back by hand stays in
  Overview. The blue border marks Main View. Choose **Fit to Main View** to return.
- When your zoom is close to Main View’s, moving focus to a pane inside it
  with **Cmd+Ctrl+H/J/K/L** on macOS glides back to Main View and hides the
  blue border. At other zoom levels, the view pans only as needed.
- In Overview, this window stops sizing Main View for other devices.
- If the window or its side panels changed while you were away, returning to
  Main View resizes the panes to fit. The panes grow or shrink in one smooth
  motion.

**View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Floating Pane Physics** lets floating panes push neighbors, and tiled panes push floating ones off them.
Tiled panes never move. Disable it to overlap panes manually.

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
| Browser | Chromium button in terminal title bar; each click creates a session. From a terminal outside Main View, it opens to the terminal's right |
| Saved browser logins | [Profiles](../customize/chromium-profiles.md) |
| CPU/memory across panes | View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Resource Monitor Panel |
| Focused pane details | View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Pane Status Panel, or its context menu |
| Hide/restore side panels and status bar (docked panels slide toward their edge) | Cmd+B on macOS/iOS; Ctrl+Shift+B elsewhere |
| Fold a side panel to its compact rail, or widen it again | Double-click the gap between the panel and the terminals |
| Leave programs running | [Sessions](sessions.md) |
| Save a layout for later recreation | [Checkpoints](checkpoints.md) |

In **View**, a checkmark next to a panel means it’s open. Select the same entry again to close it.
**Sessions Panel** also appears in **Sessions**. Both entries control the same panel.
Panels remember their positions when reopened.

To resize one panel's text and controls, point anywhere on it and press the font size keys (Cmd+Plus, Cmd+Minus, Cmd+0 on macOS; Ctrl elsewhere). This also works on folded and floating panels, the status line, and dialogs and windows opened by mods. Each keeps its own size, from half to three times normal, after a restart. With the pointer over a terminal, the same keys change that terminal's font size. View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Toggle Side Panels offers the same toggle.

## CLI

```sh
gft tiling layout h_tiles
gft tiling expand-pane-to-main-view
gft tiling balance-sizes
gft tiling view overview
gft tiling view main
```

Run `gft tiling expand-pane-to-main-view` again to restore the original
split. The command needs at least two tiles in Main View.

`gft pane select --side <side>` includes floating neighbors.
`gft tiling focus left` stays tiled. Use `gft tiling --help` for options.

## Starting directories

`gft-gui --cwd /path/to/project` sets the launch directory.
Splits inherit their source and new tabs inherit the active terminal's directory.
Remote paths belong to the server filesystem.
