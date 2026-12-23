"""What a viewer of a recording sees above the app: the pointer and clicks,
the keys typed, the current step, and each check as it passes or fails.

Drawn on the captured frames, never in the app, so it cannot affect a test."""
import threading
import time

from PIL import Image, ImageDraw, ImageFont

FONTS = ("/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Helvetica.ttc")
GREEN, RED, BLUE = (26, 115, 51), (153, 31, 31), (89, 178, 255)


def font(size):
    for path in FONTS:
        try:
            return ImageFont.truetype(path, size)
        except OSError:
            continue
    return ImageFont.load_default(size)


class Overlay:
    def __init__(self):
        self.lock = threading.Lock()
        self.panel = 0  # Where the text area starts; a phone's picture is left of it.
        self.pointer, self.pressed, self.step, self.result = None, False, "", None
        self.failure = None  # The first check that failed, with the step it failed in. It stays.
        self.ripples, self.keys, self.toasts = [], [], []
        self.fonts = {size: font(size) for size in (15, 18, 22, 40)}

    def add(self, kind, value, life):
        with self.lock:
            getattr(self, kind).append((time.monotonic(), life, value))

    def ripple(self, at):
        self.add("ripples", at, .5)

    def key(self, label):
        self.add("keys", label.replace("\n", " ⏎ "), 1.6)

    def toast(self, ok, message):
        if not ok and not self.failure:
            self.failure = f"{self.step or 'Start'} → FAIL: {message}"
        self.add("toasts", (ok, message), 3.)

    def live(self, name, now):
        with self.lock:
            kept = [entry for entry in getattr(self, name) if now - entry[0] < entry[1]]
            setattr(self, name, kept)
        return [((now - start) / life, value) for start, life, value in kept]

    def pill(self, draw, centre, top, text, size, fill, ink=(255, 255, 255, 255)):
        face = self.fonts[size]
        limit = min(1100, 2 * centre - 2 * self.panel - 60) if self.panel else 1100
        while draw.textlength(text, face) > limit and len(text) > 8:
            text = text[:-6] + "…"
        width = draw.textlength(text, face) + 28
        left = centre - width / 2
        draw.rounded_rectangle((left, top, left + width, top + size + 18), 8, fill)
        draw.text((left + 14, top + 8), text, ink, face)

    def draw(self, frame):
        now = time.monotonic()
        layer = Image.new("RGBA", frame.size)
        draw = ImageDraw.Draw(layer)
        width, height = frame.size
        middle = (self.panel + width) / 2
        if self.failure:
            self.pill(draw, middle, 8, self.failure, 18, RED + (245,))
        if self.step:
            self.pill(draw, middle, height - 92, self.step, 18, (13, 15, 20, 200))
        if keys := self.live("keys", now):
            self.pill(draw, middle, height - 48, " ".join(value for _, value in keys).replace("⏎", "[enter]"), 18,
                      (13, 15, 20, 225), (255, 237, 153, 255))
        top = 50
        for age, (ok, message) in self.live("toasts", now)[-9:]:
            alpha = int(230 * min(1, (1 - age) * 6))
            face, text = self.fonts[15], message if len(message) < 96 else message[:93] + "…"
            wide = draw.textlength(text, face) + 46
            left = width - wide - 14
            draw.rounded_rectangle((left, top, left + wide, top + 30), 7, (GREEN if ok else RED) + (alpha,))
            mark = [(12, 15), (17, 21), (26, 9)] if ok else [(12, 9), (24, 21), (18, 15), (24, 9), (12, 21)]
            draw.line([(left + x, top + y) for x, y in mark], (255, 255, 255, alpha), 3)
            draw.text((left + 34, top + 6), text, (255, 255, 255, alpha), face)
            top += 35
        for age, (x, y) in self.live("ripples", now):
            radius = 10 + 24 * age
            draw.ellipse((x - radius, y - radius, x + radius, y + radius), outline=BLUE + (int(255 * (1 - age)),), width=3)
        if self.pointer:
            x, y = self.pointer
            if self.pressed:
                draw.ellipse((x - 16, y - 16, x + 16, y + 16), fill=BLUE + (90,))
            arrow = [(x + a, y + b) for a, b in ((0, 0), (0, 22), (6, 17), (10, 26), (14, 24), (10, 15), (17, 15))]
            draw.polygon(arrow, (255, 255, 255, 255), (0, 0, 0, 255))
        if self.result is not None:
            text, fill = ("PASS", GREEN) if self.result else ("FAIL", RED)
            self.pill(draw, middle, height / 2 - 30, text, 40, fill + (240,))
        frame.paste(layer, (0, 0), layer)
        return frame
