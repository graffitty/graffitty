# Workspace windows

Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Multi-Monitor**, enable **Multi-Monitor**, choose the number of windows, and click **Apply**. Each window shows its own view of a tab.

## Give each monitor its own Main View

In **Multi-Monitor**, each tab has numbered subtabs. For example, two windows can show 5₁ and 5₂, each with its own panes, pan and zoom.

Choose **New Tab** in either window. The terminal opens there, and the other windows show matching empty subtabs. Switching tabs in one window switches the others to the same number. Reordering a tab moves all its subtabs together.

| To | Do this |
| --- | --- |
| Add or remove windows | Change **Number of Windows** in **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Multi-Monitor** and click **Apply**. The total includes the original window. Closing a window updates the count. When only one window remains, Multi-Monitor turns off automatically. Several windows can share a display. |
| Choose a subtab | Right-click a tab label or press and hold it on a touchscreen. If another window shows the subtab you choose, the two windows swap views. |
| Move panes between views | Drag a pane by its header onto the other window, even if its subtab is empty. The pane follows the pointer there. With tiling on, the blue outline shows where it will land. Release to type in the moved pane. To reach another tab, hover over its label first. Press **Esc** to cancel. |
| Dock a panel on another monitor | Drag the panel by its header to an edge of the destination window. |
| Leave Multi-Monitor | Clear **Multi-Monitor** in the dialog and click **Apply**. You can still open populated subtabs from the tab menu. |

New monitor windows start centered at 80% of the usable display. They start
without docked panels. A shared panel command goes to the window holding
that panel, or to the primary window. Turning Multi-Monitor off and back on
in the same session restores the subtab assignments.

An empty subtab keeps its own pan and zoom. Its number works on the command
line. Tap its selected label to toggle the command prefix, or hold it to
choose another subtab.

In Multi-Monitor, drop a pane between tabs in another window to give it a
new tab. Releasing it on the desktop cancels the move. Hold **Shift** when
starting the drag to give the pane its own window.

On desktop, drag a settings dialog by its title to see the workspace behind it.

## Open, move or close a window

Launch Graffitty again to open another window. To give a tab its own window, drag it outside the tab strip or choose **Move Tab to New Window** from its context menu. To move it into an existing window, drop it on that window’s tab strip.

Closing a window detaches it and leaves its programs running. When closing the last window, choose **Detach** to keep the session running. **Kill Server** ends every session on the local server and is available when connected to it directly. [Session controls](sessions.md)

## Window corners and decorations

On macOS, drag the empty part of the tab strip to bring the window forward
and move it. Hold **Command** while dragging to leave it in the background.

On Linux, use the empty part of the tab strip to move or maximize the window. To use your desktop’s title bar, set this in `client.toml` and reopen Graffitty.

```toml
[window]
decorations = "system"
```
