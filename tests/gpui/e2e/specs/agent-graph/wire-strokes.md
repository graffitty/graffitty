# Edit a wire across pane boundaries

Use a disposable pair of terminals in Overview, with two outputs on the source.
Connect the first output to the other terminal. Use synthetic physical buttons
through the macOS click mapper. Release the modifiers before moving the pointer.

1. Start a Control-left drag inside the terminal. Check the red stroke, cancel
   with Escape, then release. The wire and camera must stay unchanged.
2. Control-click the wire, the pane title and the tab. Each opens its own menu.
3. Control-Option-left drag from the title to pause. Control-Alt-right drag
   from the terminal to resume. Shift-right drag from the title to add a
   reroute. Control-click its menu, dismiss it and undo the reroute once.
4. Cut separately with Control-left, Alt-right and Control-right. Undo each
   with one shortcut. Move the wire between outputs using Control-left and
   Alt-left. Connect both outputs, cut both and restore both with one undo.
5. Plain right and middle drags pan. Return to Main View and check the graph
   overlay is gone and the title still accepts a Control-click.

Inspect the stroke, paused wire, reroute and cut screenshots. This case does
not exercise AppKit delivery or a physical trackpad.
