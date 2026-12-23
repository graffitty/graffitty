Fill the terminal with scrollback. Scroll slowly using the trackpad and reverse direction: the scrollbar must follow the fractional content position, without whole-row jumps or a 100 ms polling delay. Move the scrollbar thumb: the terminal must preserve the fractional position supplied by the scrollbar. At the live bottom, the fractional remainder must be zero.

The case checks both ways: the trackpad moves the scrollbar, and dragging the thumb moves the terminal by parts of a row.
