# Workspace windows

## Give each monitor its own Main View

1. Choose **View → Multi-Monitor**. On tab 5, the original window shows 5₁. The other monitors show 5₂, 5₃, and so on. Each window title shows its window number, including when several subtab windows share a physical screen.
2. Drag a pane by its header and release it at the preview in the destination window. The live pane follows your pointer at its original dimensions. In a tiled Main View, blue shows where the pane will land and green shows the surrounding tiles. Release to apply the layout. Aim inside Main, or zoom out to place it on the surrounding canvas. Press Esc or release on the desktop to return the group to its original position. Move or resize each window using the operating system.
3. Continue working in the destination’s Main View. When you drop a connected group into a tiled Main View, the pane you grabbed takes the tile. Its connected panes keep their sizes and positions relative to that pane. To move a pane to another tab, hold its header over the destination tab label until it opens, then release on the canvas in the desired monitor window.
4. Drag a tab along either strip to reorder the family in every window. Drop a tab header onto another monitor window to swap the two subtab views. Panels start in the original window. Drag a panel by its header to an edge of any monitor window and release when its docking preview appears. Switch tabs to change the tab family across monitors. Moving the last group leaves the original Main View and tab bar open. Drag a group back onto that canvas, or use **+** in either window to open a new tab there.
5. Choose **View → Multi-Monitor** again to leave the mode. Closing one window reduces **Number of Windows** by one. If you close the original window, its dock moves to a surviving view. Use the tab’s context menu to access its other subtabs in the original window. Reopening the mode in the same session window restores their monitor assignments.

Selecting another session on the same server brings every monitor window to that session. Each window keeps its position and assigned subtab.

### Add or switch subtabs

1. Choose **View → Number of Windows** and enter the total, including the original window. Several windows can share one physical monitor.
2. Reducing the count closes extra windows. Their populated subtabs remain available from the tab menu.
3. Right-click the tab label or its ×, or press and hold it on a touchscreen. Release the hold to leave the tab open. Choose a subtab by its number and full title, or choose **Close Tab** (the red trash icon) to close the tab. Hover over a tab to read its full title. This also works on a single monitor and in a remote session.
4. With monitor windows open, choosing a subtab already visible in another window swaps their assignments. An empty window offers the same titled choices.

Each subtab keeps its own Main View, pan position, and zoom level, even while empty. Zoom out to preview and drop a pane anywhere on the visible canvas. Switching tabs restores that subtab’s camera.

## Extend one workspace across monitors

1. Choose **View → Monitor Extension**. Graffitty opens a movable, resizable window on each additional display.
2. Move the windows using their title bars. On macOS, Windows, and X11, moving a window also moves its view across the workspace. On Wayland, set the alignment in the arrangement dialog.
3. To adjust the alignment or leave a gap, drag the numbered rectangles in **Monitor Extension**. The workspace updates as you drag. **Snap monitor edges** aligns nearby edges.
4. Pan, zoom, or type in any window. All windows share the session, tab, and focused pane. Drag a side panel to the window where you want it.
5. Select **Stop extending** or close an extension window to return to one view. Disconnecting a display also ends extension mode. Graffitty remembers your arrangement for the next time you use that display setup.

## Move work between windows

| Action | How |
| --- | --- |
| Put a tab in its own window | Drag it outside the tab strip, or choose **Move Tab to New Window** in its context menu |
| Move a tab into another window | Drop it on that window's tab strip |

- Dragging a window's only tab moves that window.
- Transfers work within one running application.
- Processes and scrollback survive the move.
- Terminals carry their attached browsers with them.
- For pane arrangement, see [tabs and panes](workspaces.md).

## Open another window

Graffitty runs as one app per computer. Launching it again, from the command
line or a shortcut, opens a new window in the app that is already running.

## Close a window

With another Graffitty window open, clicking × detaches without asking: the
window closes and its session keeps running. Closing the last window asks first:

- **Detach:** close the window; its session and programs keep running.
- **Kill Server:** stop the local server and end every session it hosts. Available in windows connected directly to that server.
- **Cancel:** keep the window open.

A private server stops when its final session ends. Detached sessions with live
panes keep it running. A server with remote access enabled stays online without sessions.
See [sessions](sessions.md) for all closing options.

## Appearance and performance

- New detached windows inherit the source window's world.
- Moving into an existing window uses that window's appearance.
- More visible windows require more rendering work and memory, even though they share loaded assets.
- An unfocused window does not lower a focused window's frame limit.

## Window corners and decorations

Linux workspace windows use Graffitty's tab strip as their title bar by default
(`decorations = "client"`). Drag empty space in the strip to move the window,
double-click to maximize or restore, and drag an edge or corner to resize.
GNOME's button layout sets the placement of minimize, maximize and close.

Floating windows round all four corners with a 12-logical-pixel radius scaled
to the display. On X11 this requires a 32-bit window visual with alpha and an
active compositor. On Wayland the presentation surface must support alpha.
Opaque windows have square corners and a one-pixel border. Maximized, fullscreen and
compositor-reported tiled windows fit their available space without resize margins.

To use your desktop's title bar, set this in `client.toml` and reopen the frontend.

```toml
[window]
decorations = "system"
```

Windows 11 chooses the visible corner treatment. Graffitty requests rounded
corners for workspace windows, floating panels and tab drag previews, and
smaller corners for popup windows.
