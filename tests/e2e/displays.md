# Workspace navigation across displays

## DI-06 — Switch Graffitty subtabs on Android/DeX

Connect to a session containing two populated subtabs with distinct long titles.
Press and hold a tab and select the other subtab by its full title. Check its
panes, pan and pinch, switch back, and verify both cameras. With a mouse on
DeX, right-click the same tab to repeat the selection and hover for the full
title. Open an empty slot, verify its Main View and tab bar, then hold its label to open the subtab menu. Dismiss the menu, tap the selected
empty label twice to arm and cancel the prefix, and return to a populated slot.

## Android 15 and later — System bars and keyboard

Open the server list and a workspace with status and navigation bars visible.
Check that the first tab and bottom controls are fully visible and respond at
their painted positions. Rotate, fold and unfold, then show and hide the IME.
Check that the bottom row follows the keyboard without a second navigation
bar gap. Repeat with gesture navigation and with three buttons.

## Desktop — Independent views on two displays

1. With two displays connected, open View and the command palette. Verify
   Multi-Monitor is available. Neither Displays nor Monitor Extension appears.
2. Open two Multi-Monitor windows and give each a different subtab. Fit a pane
   in each Main View. Moving or resizing one window must leave the other
   camera and dock geometry unchanged.
3. Drag a pane and a panel between the windows. Verify each drop lands under
   the pointer. Close one window and confirm the remaining view still works.
4. With two displays connected, open a remote session and use Multi-Monitor
   to create a second window. Check its actual display and type into its
   terminal. Close the peer and verify the original session stays open.
5. In Agents, select a pane in another window's subtab. The other window
   should activate and give the pane keyboard focus. The initiating window
   should keep its current tab and pane.
6. With distinct local subtabs previously closed on the primary and secondary
   displays, switch a secondary-display window in place to a remote server and
   return home. Verify it restores the secondary display's saved subtab rather
   than the primary display's.

## Desktop — Session choices during delayed tab transfers

1. Delay the transfer reply while moving one of two tabs from A to C.
   Select B and then A. Release the reply while the return to A is pending.
   Verify the window stays on A and the moved tab appears in C.
2. Repeat from a preview of C, selecting B then C before the reply. Drop
   onto C and then repeat with New Session. Verify B's selected tab stays
   unchanged and the window returns to C in both cases.
3. Move the last tab from A to another window's tab strip. Request a switch
   to B or create a session before the reply. Deliver the reply both before
   and after A's close event in separate runs. Verify the original window
   remains open and shows the requested session.

## DI-07 — Chromium text in a Main View split

1. Open a responsive page beside a terminal. At 100% in a narrow split,
   check for a desktop layout (1280 CSS pixels wide within page size limits).
2. Open the three-dot menu. Tap Zoom + twice. Check for 125% and a
   1024 CSS pixel viewport. Tap − and then the percentage to restore 100%.
3. Change Resolution. Check that the requested stream height changes while
   the CSS viewport and zoom stay fixed. Tap the value to return to Auto.
4. Turn on Fit to Pane. At 100% compare the page’s inner width to the
   logical pane width excluding insets. Move the divider, show and hide
   the keyboard and tap a link near the edge.
5. Move the pane out of Main View and back. Verify that its settings stay
   with it, a second pane stays unchanged and disabling Fit restores desktop
   layout. Repeat on desktop and a narrow portrait device.

### Camera zoom and off-screen streams

1. Put a portrait Chromium page beside a terminal. Leave Resolution on Auto
   and page zoom at 100%. Record the pane rectangle and CSS viewport.
2. Pinch the workspace camera into the page until its projected height
   exceeds 1440 physical pixels. On a 2160-capable connection, check for
   higher decoder dimensions on a tall page with sufficient source pixels.
   The pane rectangle and CSS viewport must stay unchanged.
3. Pan a second page off screen or leave under 24 points visible for
   more than 500 ms. Check for a paused stream. Bring 32 points back
   into view and check that frames resume. Zoom back out and verify the
   stream steps down once the camera settles.
