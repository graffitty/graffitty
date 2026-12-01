# Workspace windows

## Extend one workspace across monitors

1. On the display you want to use as the main view, choose **View → Monitor Extension**. Graffitty opens one window on each additional display.
2. Drag the numbered displays into place. **Snap monitor edges** joins nearby edges. Turn it off to leave a gap. The white bar marks the main view.
3. Choose a display number beside each open side panel to move it there. Reopen **Monitor Extension** to adjust the arrangement later.
4. Pan, zoom, or type on either display. The windows share the active session, tab, and focused pane. The main window keeps the tab strip.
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
