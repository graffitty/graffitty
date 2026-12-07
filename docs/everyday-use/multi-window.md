# Workspace windows

Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Multi-Monitor**, enable **Multi-Monitor**, choose the number of windows, and click **Apply**. Each window shows its own view of a tab. Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Monitor Extension** to spread one canvas across displays.

## Give each monitor its own Main View

In **Multi-Monitor**, each tab has numbered subtabs. For example, two windows can show 5₁ and 5₂, each with its own panes, pan and zoom.

| To | Do this |
| --- | --- |
| Add or remove windows | Change **Number of Windows** in **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Multi-Monitor** and click **Apply**. The total includes the original window. Closing a window updates the count. When only one window remains, Multi-Monitor turns off automatically. Several windows can share a display. |
| Choose a subtab | Right-click a tab label or press and hold it on a touchscreen. If another window shows the subtab you choose, the two windows swap views. |
| Move panes between views | Drag a pane by its header to the destination canvas. Keyboard focus follows the drag across monitors. Release to type in the moved pane. To reach another tab, hover over its label first. Press **Esc** to cancel. |
| Dock a panel on another monitor | Drag the panel by its header to an edge of the destination window. |
| Leave Multi-Monitor | Clear **Multi-Monitor** in the dialog and click **Apply**. You can still open populated subtabs from the tab menu. |

## Extend one workspace across monitors

Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Monitor Extension**. All windows share the same tab and focused pane. Move the windows to align their views. On Wayland, use the arrangement dialog to align the views.

Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Monitor Extension** again to open the arrangement dialog. Drag the numbered rectangles to adjust the layout, or choose **Stop extending** to return to one view. Closing an extension window also stops extending.

## Open, move or close a window

Launch Graffitty again to open another window. To give a tab its own window, drag it outside the tab strip or choose **Move Tab to New Window** from its context menu. To move it into an existing window, drop it on that window’s tab strip.

Closing a window detaches it and leaves its programs running. When closing the last window, choose **Detach** to keep the session running. **Kill Server** ends every session on the local server and is available when connected to it directly. [Session controls](sessions.md)

## Window corners and decorations

On Linux, use the empty part of the tab strip to move or maximize the window. To use your desktop’s title bar, set this in `client.toml` and reopen Graffitty.

```toml
[window]
decorations = "system"
```
