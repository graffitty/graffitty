from _rows import Rows, paint, rest, scroll_to, shows, thumb


def play(t):
    # Few rows, so a tenth of one moves the thumb by several pixels.
    paint(t, 50)
    bottom = rest(t)
    top, end = thumb(t)
    track = t.find("terminal-scroll-bar").bounds[3]
    per_row = (track - (end - top)) / bottom
    t.move("terminal-surface-1")
    scroll_to(t, 8)
    at_8 = thumb(t)[0]

    def follows(row, message):
        t.wait(lambda: abs(thumb(t)[0] - at_8 - (row - 8) * per_row) <= 1, message, 3)

    t.say("Scroll slowly on the trackpad, then reverse")
    t.scroll(1.5, steps=1)
    shows(t, 7.9, "The trackpad moves the terminal by a tenth of a row")
    follows(7.9, "The scrollbar follows the fraction")
    t.scroll(-.75, steps=1)
    shows(t, 7.95, "The terminal reverses without a dead zone")
    follows(7.95, "The scrollbar reverses with it")
    t.scroll(-15 * 3.05)
    shows(t, 11, "Three rows further down")
    follows(11, "The scrollbar follows whole rows too")

    t.say("Drag the thumb by a fraction of a row")
    x, y, width, _ = t.find("terminal-scroll-bar").bounds
    start = y + sum(thumb(t)) / 2
    t.move(x + width / 2, start)
    t.press()
    t.move(x + width / 2, start + 2.375 * per_row)
    shows(t, 13.375, "The terminal keeps the fraction the thumb was dragged to")
    follows(13.375, "The thumb stays under the pointer instead of snapping to a row")
    t.release()
    t.check(abs(rest(t) - 13.375) < .05, "Releasing the thumb does not round the position")

    t.say("Drag to the live bottom")
    t.move(x + width / 2, y + sum(thumb(t)) / 2)
    t.press()
    t.move(x + width / 2, y + track)
    t.release()
    shows(t, bottom, "The thumb reaches the live bottom with no fraction left", .001)
    t.check(abs(thumb(t)[1] - end) <= 1 and Rows(t).position == bottom, "The thumb is back at the end of its track")
