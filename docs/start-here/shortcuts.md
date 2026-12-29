# Keyboard shortcuts

The **prefix** is **Ctrl+A**.
Press and release it, then press the next key. **Escape** cancels.
You can also click the selected tab or the prefix indicator in the status line.
Split shortcuts use the characters shown; type them using your keyboard layout.

### Tabs

| After the prefix, press… | To… |
| --- | --- |
| **C** | Create a tab |
| **N** / **P** | Switch to the next / previous tab |

### Sessions

| After the prefix, press… | To… |
| --- | --- |
| **Shift+C** | Create a session |

### Panes

| After the prefix, press… | To… |
| --- | --- |
| **H**, **J**, **K**, **L** or arrow keys | Focus a neighboring pane |
| `\` | Split right |
| **-** | Split below |
| **&#124;** | Create a pane to the left |
| `_` | Create a pane above |
| **V** | Search tabs and panes |
| **Tab** | Toggle the filetree |
| **Backspace** | Open and focus the filetree |
| **R** | Settle typing effects |
| **E** | Balance tiled splits, or resize a floating pane to Main View |

On macOS and iOS, **Cmd+Ctrl+H/J/K/L** also focuses the pane to the left, below, above
or right, without the prefix.

Press the prefix twice to send that key to the terminal program.
Programs that request key releases receive both the press and release.
Text fields keep their normal Select All shortcut.

In **Show All Tabs**, type to search or enter `-` to find empty Main Views.
Hover a match to read its full title. Click or drag in the query to edit it.
Drag the scrollbar to move through results and press **Enter** to open the
highlighted row. On desktop, click outside or resize the window to dismiss the list.

## View and selection

The fit shortcuts move the camera. To give a terminal more rows and columns
at the same font size, [expand its tile](../everyday-use/workspaces.md#expand-a-tile)
with the diagonal arrows in the title bar.

| Action | macOS | Other desktop platforms |
| --- | --- | --- |
| Toggle fit to the focused pane | **Cmd+Enter** | **Ctrl+Shift+Enter** |
| Toggle fit to Main View | **Cmd+Option+Enter** | **Ctrl+Shift+Alt+Enter** |
| Toggle side panels and status bar | **Cmd+B** | **Ctrl+Shift+B** |
| Focus the next / previous agent in the Agents panel | **Cmd+]** / **Cmd+[** | **Ctrl+Shift+]** / **Ctrl+Shift+[** |
| Switch to the next / previous session | **Cmd+Option+]** / **Cmd+Option+[** | **Ctrl+Shift+Alt+]** / **Ctrl+Shift+Alt+[** |
| Make the panel or status line under the pointer larger / smaller / normal size | **Cmd+Plus** / **Cmd+Minus** / **Cmd+0** | **Ctrl+Plus** / **Ctrl+Minus** / **Ctrl+0** |
| Quick Select | **Ctrl+Shift+Space** | **Ctrl+Shift+Space** |
| Pan with a two-finger trackpad drag | Hold **Cmd** | Hold **Ctrl** |

[Quick Select](../everyday-use/quick-select.md) labels paths, URLs and other text so you can copy
them with the keyboard.

To change these controls, see [key bindings](../customize/configuration-keyboard.md#change-a-shortcut)
and [prefix settings](../customize/configuration-keyboard.md#change-the-workspace-prefix).
