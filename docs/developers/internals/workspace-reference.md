# Workspace implementation

Use [Tabs and panes](../../everyday-use/workspaces.md) for controls or [Command line](../../everyday-use/cli.md)
for everyday commands. This page covers layout, identity, and state ownership.

## Frontend boundaries

Keep portable behavior in Rust so every frontend can reuse it.

| Owner | Responsibility |
| --- | --- |
| `workspace-core` | Workspace state, layout operations, graph rules and status strip placement |
| `scene-core` | Camera motion, pane transforms, stacking, hit testing and graph geometry |
| `terminal-core` | Terminal cells, cursor boundaries and text run grouping |
| `workspace-renderer` | Projecting pane rectangles into the viewport, visibility, title fitting and cache eviction |
| Frontend adapters | Font measurement, input events, native controls, GPU resources and drawing |

Pass logical coordinates and plain data into the shared crates. Supply font
measurements through a callback. Keep engine handles in the adapter, including
when a generic cache holds them. Camera motion changes placement and visibility.
Reuse a cached label while its content, font and logical width stay the same.

### Terminal text runs

Keep a cursor cell separate from its neighbors even when the cursor blinks off.
Use `terminal-core::text_runs` for this rule. Adapters also split runs at font,
decoration and effect boundaries. A retained row can reuse its text across
camera changes while the terminal frame, fonts and decorations stay unchanged.
Recompute screen positions and blink visibility when drawing.

### Pane transforms and picking

1. Keep the resting rectangle for layout, physics and wire routing.
2. Advance `scene-core::pane_zoom::PaneZoom` once per animation tick. Use
   its current pose for drawing and its landing rectangle for camera framing.
   Apply the final identity pose when a pane leaves the animation.
3. Supply visible panes in sibling order to `scene-core::pane_frame::PaneFrame`.
   Apply pixel snapping once when sampling the controls. Reuse the stack and
   inverse transforms across camera moves and terminal updates. Refresh them
   when membership, order, size or the sheet transform changes.
   Higher z values come forward. Equal values keep their sibling order.
4. Map the pointer back to the sheet before picking. A status strip follows
   the displayed pane and hides when a higher pane covers its header anchor.
   Use the navigation scale to decide when the compact header appears.

Run `cargo test -p graffitty-scene-core -p graffitty-workspace-renderer -p graffitty-terminal-core` for
portable rules.

## Window and pane geometry

Layout changes affect grids; view-only operations do not.

| Area | Rule |
| --- | --- |
| Display scaling | Logical UI size; backing-pixel terminal composition |
| Main View | New tabs tile within the last chosen Main View size |
| Stashes | Stay outside Main and do not participate in tiling |
| Chromium viewport | Follows its content area; native visible windows keep their own bounds |
| Terminal grid | Changes with content-area size or font settings |

A fitting window publishes its visible tab and focused pane to that session’s server.
Input sizes only the tab the window shows in Main, whatever pane other windows
focus. Other tabs keep their areas. Overview keeps the tab’s current area.
While the owner shows that tab and had input there (key, click, scroll, touch)
within the last 3 seconds, other windows cannot take it, so two people on two
devices do not resize each other back and forth. A window shows its own size
before the server confirms its claim, but resizes terminals only once it owns
the tab. The server checks again when a queued
edit arrives.

Only input takes a tab from another window: a key, click, touch or tab switch.
Attaching, reconnecting, window resizing, rotation and the soft keyboard refit
only tabs the window already owns or nobody owns. An idle device never resizes
the tab you are working in. A tab switch claims on the transition's first
frame, and the transition waits for the new size.

The `main_view` message carries the wire tab ID and pane address. An empty pane
marks an overview, and a null tab clears the presentation when the workspace
is hidden. The owner repeats it with `active: true` at most once a second
while it has input; that starts the 3-second hold. Disconnecting or switching
sessions clears the report.

After each `workspace_edit` (a claim included), the server sends that client
`{"type":"layout_applied","edit":<request>,"revision":<revision>}` on the same
ordered stream. It follows the edit's reply and the resized scene of every
subscribed terminal the edit resized, so its arrival means the client already
has the reflowed workspace. An edit that resizes nothing gets it at once; a
refused edit gets none.

Cmd+B and sidebar folding offer the final area on the first frame. Flat 2D
holds the captured image for this edit’s reply for up to 100 ms. A live
world starts moving immediately. Each tile shows its terminal’s new content
as soon as it is ready, even during the slide. A quiet shell shows its
reflow right away. A full-screen program keeps its last frame through
cursor changes, a clear or an unfinished synchronized redraw. This wait
ends at most 300 ms after landing. Edge
backgrounds fill temporary gaps while letters stay at normal scale.

Each edge moves linearly between 20 ms positions. Hiding or folding
moves 1, 2, 4, 8 points and so on. Showing or unfolding moves a quarter of
the remaining distance rounded down, at least one point, and finishes the
last three points in one step. Reversing starts at the last painted edges.

A fit (Cmd+Enter, Fit to Main View, double-click)
that lands on Main View with a new area for this window does the same: it
claims on its first frame, holds until that claim's `layout_applied`, then
animates the camera over the reflowed workspace. The camera starts with the
focused pane's top-left where the held frame showed it, at the same scale;
the held frame follows it at one scale and fades out, so glyphs never stretch. The
shared form lives in
`crates/protocol/src/layout.rs`.

A pane dragged over another window, or outside every window, is drawn there by
the window it comes from (`frontends/gpui/src/pane_carry.rs`). It uses the
workspace's own graph, header, status strip and Chromium code at the other
window's projection. Carried panes take no pointer input. The source window
leaves them out, with their wires, links, strips and outline
(`Desktop::carried_out`), and keeps their Chromium streams running. The other
window redraws when the source window changes. At the drop the floating preview keeps
each pane's last content until the new window draws it.

Clients never get a half-drawn frame from a program that uses synchronized
output (DEC mode 2026, e.g. Claude Code). While a block is open, the server
sends a terminal's scene only up to the revision before the block; the block
then arrives as one transaction. After 1 s (Ghostty's limit) the server ends
the block itself. A resize ends it too, so the reflowed scene and
`layout_applied` are never held. The owner VT, checkpoints and text reads stay
live. Code: `SyncHold` in `apps/server/src/session.rs`.

Focusing, raising, moving, or renaming a pane does not resize its terminal.
Camera zoom changes the preview. World switches preserve shells, panes, and focus.

## Tiling and dragging

Splits preserve the source mode: a tiled pane splits its branch; a floating pane
gets a floating neighbor. A stashed pane's neighbor stays outside Main.
Divider proportions belong to the tab.

| Drag | Result |
| --- | --- |
| Shared border or gap | Resize adjacent tiled branches |
| Shared corner | Resize both dividers |
| Pane over a tiled edge | Preview a split; commit on release |
| Pane outside Main | Stash without closing |
| Pane over another tab | Hover to open it, then drop into its content |

Escape restores the pre-drag position. Cross-tab merges preview their layout.
Edge dragging scrolls without zooming.

### Floating physics

Floating physics moves contacted neighbors while keeping the newly placed pane
fixed. Main tiles stay fixed; stashes stay outside. Physics never resizes terminals.

## Client state and shared state

| State | Owner |
| --- | --- |
| Pane rectangles, split tree, names, connections | Shared session layout |
| Selected tab, focused pane, pan and zoom | Each device |
| Shells and browser processes | Session server |
| Rendering and camera effects | Client/world |

Reconnecting restores device preferences against the live layout. Closed targets
fall back to available panes. Hidden clients stop rendering while processes continue.

### Concurrent layout edits

Each client keeps its unsent layout changes as per-field operations
(`crates/workspace-core/src/layout_ops.rs`): what the user saw and what they chose.
Every send and retry replays them on the owner's current layout.

- **Applies:** the field still holds what the user saw, already holds their
  value, or holds a value this client already sent (the owner applied an
  in-flight edit before its acknowledgement arrived).
- **Dropped and reported:** someone else changed that field first, or the pane
  was closed, or the result would fail the owner's validation (for example a
  route through a deleted reroute). The user sees the reason; the rest of the
  edit still applies.
- **Latest input wins:** focus, and Main View area a claim sets.
- **Only sent values count as this client's.** A value it only queued (and
  coalesced away) never reached the owner, so an owner holding it got it from
  someone else: a conflict.
- One operation per field: repeated changes keep the latest value and the
  first base.
- The tile tree is one field: a divider drag conflicts with any owner change to
  the tiling (a split elsewhere included) and is dropped and reported.
- **A held gesture keeps its starting point.** While a pane drag or resize, a
  divider drag, a tile move or a graph edit is held, owner updates show
  around its preview, and the release is compared with what the gesture
  edits (that pane's rect, the tiles, the graph) as it was when it began.
  Every other field, the rest of that pane included, follows the owner's
  latest layout. A divider whose tiles name a pane the owner closed ends
  the drag and says so.

## Starting directories

Use the first available directory:

1. Explicit per-create directory, including checkpoint restore.
2. Source pane's current directory.
3. Original GUI launch directory.
4. Home directory.

`gft-gui --cwd /path/to/project` sets the launch directory. The server checks
its own filesystem; remote directories belong to the remote server.

## CLI pane and tab targets

| Target | Meaning |
| --- | --- |
| `t12` | Stable pane ID |
| `@7` | Stable tab ID |
| `:2.1` | First pane of the second tab in the caller's window |
| `@7.1` | First pane of stable tab `@7` |

On a fresh server, session IDs start at `$1` and pane IDs start at `t1`.
Stable tab and pane IDs survive moves. Positional targets start at 1 and change with layout.
Main panes come first in reading order; stashed and hidden panes follow in stored
order. Camera movement and physics do not renumber them.

`list-panes` returns stable and positional targets. Graph permissions and browser
ownership still apply after resolution. `GRAFFITTY_PANE` is the terminal address (for example, `t1`).
Chromium panes use an independent sequence starting at `c1`.
`GRAFFITTY_SURFACE_ID` is an internal integer. Agent-created terminals
receive the next terminal address and record their creator in `spawned_by`.
Letter suffixes such as `t1a` are reserved.

## CLI

```sh
gft tiling layout h_tiles
gft tiling split vertical
gft tiling new-window
gft tiling focus up
gft tiling balance-sizes
gft tiling status
```

| Operation | Answered by | Meaning |
| --- | --- | --- |
| `status` | Server | The tab's shared layout: mode, split tree, focused pane, pane rectangles |
| `layout` | Server | Change the tab's root mode/orientation; multiple choices toggle |
| `split` | Server | Choose the next insertion direction; does not create a pane |
| `new-window` | Server | Open a pane beside the focused one. The window that `focus` would use moves its keyboard there |
| `move` | Server | Reinsert the focused tile beside a geometric neighbor |
| `join-with` | Server | Group the focused tile and neighbor with opposite orientation |
| `balance-sizes` | Server | Reset nested sibling proportions |
| `expand-pane-to-main-view` | Server | Toggle expansion of the focused tile while preserving the split tree. Selecting another pane clears expansion |
| `focus` | Window | Focus a geometric tiled neighbor in this window |
| `view` | Window | Show Main View or Overview in this window |

**Window operations** change one window's view. They need:

- a Graffitty window showing the session (otherwise `frontend_unavailable`)
- the caller's tab active in that window (otherwise `inactive_tab`)

<details><summary>Which window answers when several show the session</summary>

1. The window that last typed into the calling terminal.
2. The window that last typed anywhere in the session.
3. A window showing the caller's tab.
4. The first window opened.

Text from `gft pane send` and other CLI typing is no window's input.

</details>

Hidden and stashed panes are excluded. Directions return `no_neighbor` at an edge.

This AeroSpace-inspired subset has no move-out, accordion, or monitor commands.
Use `gft pane select` to include floating panes.


## Terminal PID lookup

```sh
gft pane pid
gft pane pid t12
gft pane pid :2.1 --details
gft pane pid @7 --details
```

`terminal.pid` returns `result.terminals` with addresses and `root_pid`.
Details add sampled process identities, memory, and monitor status.
Chromium targets are omitted or rejected.

This reuses monitor snapshots without starting monitoring. PIDs can exit or be
reused; revalidate before acting. Arguments, environments, and credentials are
not returned. See [Resource monitor API](resource-monitor-api.md).
