"""Where terminal rows are in a picture, for the cases that watch them move.
Everything is in linear light, as the eye adds it up."""
import statistics

LINEAR = [n / 255 / 12.92 if n < 11 else ((n / 255 + .055) / 1.055) ** 2.4 for n in range(256)]


def found(picture):
    """Each text row's vertical centre, in device pixels, and its light."""
    band = picture.crop((int(picture.width * .30), 0, int(picture.width * .38), picture.height))
    width, data = band.width, band.tobytes()
    lines = [sum(LINEAR[n] for n in data[y * width:(y + 1) * width]) / width for y in range(band.height)]
    ground = statistics.median(lines)
    rows, row = [], []
    for y, light in enumerate([*lines, 0]):
        if light > ground + .002:
            row.append((y + .5, light - ground))
        elif row:
            ink = sum(n for _, n in row)
            rows.append((sum(y * n for y, n in row) / ink, ink))
            row = []
    usual = statistics.median(ink for _, ink in rows) if rows else 0
    return [(y, ink) for y, ink in rows if .6 * usual < ink < 1.6 * usual]


def centres(picture):
    return [y for y, _ in found(picture)]


def lights(picture):
    return [ink for _, ink in found(picture)]


def bends(rows):
    """How far each row is from halfway between its neighbours."""
    return [b - (a + c) / 2 for a, b, c in zip(rows, rows[1:], rows[2:])]
