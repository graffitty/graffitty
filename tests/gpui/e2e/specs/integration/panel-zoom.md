# Zoom panels, the status line and mod overlays

Use a disposable home. Register one small mod as a docked panel, a top bar, a
panel with `after = "status-line"` at the bottom, and a panel with
`place = "none"`. It needs a button that opens itself with `openOverlay`.
"Bigger", "smaller" and "reset" below are the font size keys.

## Status line

1. Point at the status line and press bigger. Its contents and its bar grow, the
   terminals give up that height, and no other panel changes.
2. Hold bigger, then smaller. It stops at 3 times and at half its size.
3. Press reset. The bar and the terminals return to where they were.
4. Check the `after = "status-line"` panel is the row below the line.

## Panels, bars and overlays

1. The side panel starts folded to its rail. Zoom it there, then double-click its
   edge: it opens to its configured `size`.
2. Point at its title and press bigger, then reset. Only that panel zooms.
3. Fold the panel. Its title still grows and returns.
4. Repeat over the bar, whose length stays the same.
5. Open the dialog and press bigger, then reset. The card grows and returns, and
   the terminal gets no key.

## Windows of their own

1. Open the same mod with `openOverlay` as a `window`, and float the
   `place = "none"` panel. Point at each and press bigger, then reset, once while
   the workspace has the keys and once while that window has them.

## Restart

1. Zoom the status line, then close it with an `OpenPanel` menu item named
   `status-line`. Restart the app: it is still closed.
2. Open it with the same item. It has its zoomed size.
3. With touch controls on, float a panel inside the window. The keys zoom it over
   its title and over its content. Touch controls use Android's shortcuts: Ctrl+=
   and Ctrl+0.
4. Click, then tap, the panel where it covers the status line's prefix switch.
   The panel gets both presses, and the prefix stays off.
