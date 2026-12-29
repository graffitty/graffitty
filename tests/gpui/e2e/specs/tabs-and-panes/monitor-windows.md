# Moving panes between monitor windows

Use two overlapping offscreen windows and capture each separately.

1. Split a terminal and print a red marker in the second pane. Open **Multi-Monitor**. Check that the dialog is opaque through its corners. Enable it and apply.
2. Drag the marked pane past both windows. No floating preview opens. Move into the empty second window. Its output follows the pointer and disappears from the source. Release and check that the pane fills the blue outline and takes focus.
3. Split in the second window. Zoom out in the first window and drag the marked terminal back. Check the same preview, placement and focus. The receiving camera keeps its zoom.
4. Split and close a terminal in each window. Check the visible panes and their layout in both windows. Zoom out in the second window. Open and close a new tab in the first. The second window returns to its previous zoom and position.
5. Use **New Tab** from each window. The terminal opens in that window and its peer follows to the matching empty subtab. Drag the last family to the front. Both windows keep the selected family.

## Monitor controls and cancellation

Edit the count using Select All, Home and Delete before applying two windows.
Retap an empty label twice to arm then cancel the prefix. Drag the marked
pane past both windows. Check that it disappears from the source during
the drag and releasing it restores the unchanged layout.

Hover the pane over another family's label in the receiving strip. Before
release, both windows show that family. Escape restores the original pair.
Drop at the leading gap and check the new first family, with the pane on the
receiver and an empty subtab on the source.

Start the next drag with Shift, release Shift before mouse-up, then release
on the desktop. A new window shows the marked terminal with its output.

Also drop the only pane of a tab into a peer strip gap. Its terminal moves
with its connected group, and the old window follows the matching empty slot.

Before the whole-tab drop, split the pane on the secondary and drag one pane
into the secondary's own strip gap. The secondary displays the pane while
the primary follows its empty subtab.
