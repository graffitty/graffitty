# Every row while scrolling

Run `mise run gpui:e2e android-runtime/android-row-continuity`.

Fill scrollback with numbered glyph rows. Scroll slowly in both directions across fractional and whole-row boundaries. Every interior row must remain visible; inspect glyphs, not just coloured backgrounds. The case counts painted glyph pixels in each projected row band.
