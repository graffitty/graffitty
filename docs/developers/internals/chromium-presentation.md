# Chromium presentation mode

Hide the browser controls inside the current Chromium pane. To fill Main View
for slides, expand the tile first. The window, split tree, docked panels and
camera stay in place.

## Interaction

1. Choose the four-corner icon from the Chromium toolbar’s three-dot menu.
   Hide the pane title, tabs and address bar. Keep the page and zoom.
2. On desktop, let the pointer rest at the top center of the pane to reveal
   the exit pill. On touch, drag down from the top edge. The pill floats
   above the page and disappears after a delay.
3. Activate the pill or hold unmodified Esc for 1.5 seconds. A short Esc
   still works in the page. Android Back keeps its normal behavior.

[Chromium’s exclusive access manager](https://github.com/chromium/chromium/blob/main/chrome/browser/ui/exclusive_access/exclusive_access_manager.cc)
starts the hold timer on key down, ignores repeats while the timer is running
and cancels on key up. Cancel a pending hold when the pane loses focus too.

## Acceptance checks

- Enter and exit in a split, an expanded tile and a single pane. Verify the
  same page, slide, focus and layout. Check that sibling terminals keep their
  sizes and that the browser viewport and pointer coordinates agree.
- Check page clicks near all four edges and after a dock resize. Showing or
  hiding the exit pill must leave the viewport size unchanged.
- Check that a short Esc reaches the page, repeated key events leave the
  original deadline intact and switching panes cancels a pending hold.
- Check that a swipe over the page still scrolls and a drag from the top
  reveals the pill without clicking the page underneath.
