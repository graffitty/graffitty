# Font styles, weights and fallback

The case sets fonts as JSON in the Fonts dialog and uses fonts of macOS; Windows is not
covered. Compare rows by their height in each picture and leave out the moving cursor.

A missing font is BLOCKED. An unchanged picture is never a pass for a variable font.

Compare each explicit bold, italic and bold-italic capture against the regular-file control. Only the corresponding ANSI style row should change; the regular row must remain pixel-identical. Inspect the two variable-weight captures against the font's actual wght axis. Review the feature-toggle ligature row, designated Omega symbol-map row, different Hangul fallback ordering, and colored emoji. Glyphs must be recognizable, contained in their cells and free of replacement boxes. A state field alone does not establish that the selected font or variation was drawn.

Verify custom 14×24 cells through the live PTY's ioctl dimensions and exact Unicode copy. Inspect the selected half-height METRIC_BOTTOM_Ω row; it must remain the actual bottom row, not copy the preceding UPPER row. The magenta Kitty image must occupy the projected four-by-two custom cells, not the old font metrics. All operations retain the original shell process and pane until the explicit narrow-pane rejection test.

Invalid style paths, feature tags, surrogate symbol ranges and out-of-range metrics must preserve the working font and actual grid. Also reject a valid column multiplier that cannot fit the server's minimum grid into the existing narrow pane. This does not cover native display scaling or physical input delivery.

Open the actual basic Settings form and apply it without changing its fields; advanced style paths, fallback order, feature tags, symbol maps and metrics must survive. Then open Advanced fonts, inspect its percentage controls and complete JSON editor, replace its JSON with malformed input and press Apply. The dialog must remain open with a readable error while the working font and live shell stay unchanged. Look at `advanced` and `broken-json` as well as the letters.
