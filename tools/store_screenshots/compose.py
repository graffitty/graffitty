#!/usr/bin/env -S uv run
# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow>=11"]
# ///
"""Put each screenshot in a device frame, on a background, under its caption.

    uv run tools/store_screenshots/compose.py [DEVICE…]
    uv run tools/store_screenshots/compose.py --youtube   # Only the YouTube banners.

Reads pictures/raw/ and captions.toml, writes
pictures/store/DEVICE/. See README.md."""
import sys
import tomllib

from PIL import Image, ImageDraw, ImageFilter, ImageFont

from capture import HERE, PICTURES, ROOT, devices

FONT = ROOT / "frontends/gpui/fonts/OpenSansSemiBold.ttf"
KOREAN = HERE / "fonts/Pretendard-SemiBold.otf"  # In DVC: Open Sans has no Korean.
LOGO = ROOT / "frontends/gpui/icons/graffitty-logo.webp"
BASE = (13, 16, 28)
ORDER = ["computers", "terminals", "terminal", "agents", "graph", "world"]


def background(size, glow):
    """Two soft lights on a dark ground."""
    small = Image.new("RGB", (size[0] // 8, size[1] // 8), BASE)
    w, h = small.size
    reach = max(w, h)
    for color, (x, y) in zip(glow, ((.12, .08), (.95, .8))):
        light = Image.new("L", small.size)
        r = reach * .3
        ImageDraw.Draw(light).ellipse((x * w - r, y * h - r, x * w + r, y * h + r), fill=175)
        light = light.filter(ImageFilter.GaussianBlur(reach * .15))
        small.paste(Image.new("RGB", small.size, color), (0, 0), light)
    return small.resize(size, Image.Resampling.BICUBIC)


def rounded(size, radius):
    big = Image.new("L", (size[0] * 2, size[1] * 2))
    ImageDraw.Draw(big).rounded_rectangle((0, 0, big.width - 1, big.height - 1), radius * 2, fill=255)
    return big.resize(size, Image.Resampling.LANCZOS)


ANDROID_CORNER = .05  # Of the phone's width: Android phones are squarer than an iPhone.


def framed(screen, width, corner=.125, edge=.028):
    """The picture `width` wide in a plain frame that is no maker's design."""
    height = round(screen.height * width / screen.width)
    short = min(width, height)
    upright = height > width
    radius, bezel = round(short * (corner if upright else .035)), round(short * (edge if upright else .022))
    screen = screen.resize((width, height), Image.Resampling.LANCZOS)
    size = (width + 2 * bezel, height + 2 * bezel)
    body = Image.new("RGBA", size)
    body.paste((92, 98, 116), (0, 0), rounded(size, radius + bezel))
    edge = max(2, bezel // 7)
    inner = (size[0] - 2 * edge, size[1] - 2 * edge)
    body.paste((6, 7, 10), (edge, edge), rounded(inner, radius + bezel - edge))
    body.paste(screen, (bezel, bezel), rounded(screen.size, radius))
    return body


def drop(canvas, device, at):
    """The device and its shadow."""
    blur = max(12, canvas.width // 45)
    shadow = Image.new("L", canvas.size)
    shadow.paste(device.getchannel("A").point(lambda a: a * 150 // 255), (at[0], at[1] + blur // 2))
    canvas.paste((0, 0, 0), (0, 0), shadow.filter(ImageFilter.GaussianBlur(blur)))
    canvas.paste(device, at, device)


def fit(text, size, width, file=FONT):
    """The font at `size`, or smaller when the text would be too wide."""
    while (font := ImageFont.truetype(str(file), size)).getlength(text) > width:
        size -= 2
    return font


def wrap(text, size, width):
    """One line, or two of about the same length when one would be small."""
    if fit(text, size, width).size > size * .8:
        return [text]
    words = text.split()
    cuts = [(" ".join(words[:i]), " ".join(words[i:])) for i in range(1, len(words))]
    return list(min(cuts, key=lambda pair: max(map(len, pair)))) if cuts else [text]


def picture(screen, caption, size, corner=.125, edge=.028):
    """One store picture of exactly `size`."""
    canvas, draw_width = background(size, caption["glow"]), size[0] * .88
    draw = ImageDraw.Draw(canvas)
    upright = size[1] > size[0]
    big, small = (round(size[0] * .083), round(size[0] * .043)) if upright else (round(size[1] * .062), round(size[1] * .031))
    y = round(size[1] * (.036 if upright else .042))
    lines = wrap(caption["title"], big, draw_width)
    font = min((fit(line, big, draw_width) for line in lines), key=lambda f: f.size)
    for line in lines:
        draw.text((size[0] / 2, y), line, font=font, fill="white", anchor="ma")
        y += round(font.size * 1.22)
    if caption["text"]:
        y += round(small * .3)
        draw.text((size[0] / 2, y), caption["text"], font=fit(caption["text"], small, draw_width), fill=(205, 212, 230), anchor="ma")
        y += round(small * 1.4)
    top, bottom = y + round(size[1] * .022), round(size[1] * (.975 if upright else .965))
    # The whole screen shows: a store wants to see the app itself.
    width = min(size[0] * .86, (bottom - top) * screen.width / screen.height) / (1.056 if upright else 1.03)
    device = framed(screen, round(width), corner, edge)
    drop(canvas, device, ((size[0] - device.width) // 2, top + max(0, (bottom - top - device.height) // 2)))
    return canvas


def feature(phone, tablet, caption):
    """The wide banner, at four times the 1024 x 500 that Google Play asks for."""
    scale = 4
    canvas = background((1024 * scale, 500 * scale), caption["glow"])
    with Image.open(LOGO) as logo:
        logo = logo.convert("RGBA")
        logo = logo.resize((330 * scale, round(logo.height * 330 * scale / logo.width)), Image.Resampling.LANCZOS)
    canvas.paste(logo, (28 * scale, 130 * scale), logo)
    draw, y = ImageDraw.Draw(canvas), 130 * scale + logo.height + 30 * scale
    for line in wrap(caption["title"], 29 * scale, 330 * scale):
        draw.text((34 * scale, y), line, font=fit(line, 29 * scale, 330 * scale), fill="white")
        y += 38 * scale
    # The phone covers the last column of agents: the side list and the graph stay in view.
    drop(canvas, framed(tablet, 590 * scale), (366 * scale, 44 * scale))
    drop(canvas, framed(phone, 176 * scale, ANDROID_CORNER), (832 * scale, 100 * scale))
    return canvas


def youtube(phone, tablet, captions):
    """YouTube's channel banners, 2560 x 1440. A phone shows only the middle 1546 x 423, a
    computer the middle 2560 x 423, a TV all of it: everything but the light is in that middle."""
    with Image.open(LOGO) as logo:
        logo = logo.convert("RGBA")
        logo = logo.resize((600, round(logo.height * 600 / logo.width)), Image.Resampling.LANCZOS)
    for language, file in (("ko", KOREAN), ("en", FONT)):
        caption = captions[f"youtube-{language}"]
        canvas = background((2560, 1440), caption["glow"])
        lines = caption["title"].split("\n")
        font = min((fit(line, 42, 590, file) for line in lines), key=lambda f: f.size)
        step = round(font.size * 1.22)
        y = 562 - (len(lines) - 1) * step // 2  # Logo and text stay in the middle with a second line.
        canvas.paste(logo, (560, y), logo)
        for number, line in enumerate(lines):
            ImageDraw.Draw(canvas).text((566, y + logo.height + 22 + number * step), line, font=font, fill="white")
        drop(canvas, framed(tablet, 610), (1270, 532))
        drop(canvas, framed(phone, 144, ANDROID_CORNER), (1848, 600))
        target = PICTURES / f"store/youtube-banner-{language}.png"
        canvas.save(target, optimize=True)
        print(target.relative_to(ROOT))


def plain(known, sideways, scene):
    """The picture as taken on the last plain phone, or tablet, of config.toml: the one main() puts in a banner."""
    for name in reversed(known):
        file = PICTURES / "raw" / name / f"{scene}.png"
        if known[name].get("sideways", False) == sideways and "scenes" not in known[name] and file.is_file():
            with Image.open(file) as file:
                return file.convert("RGB")
    sys.exit(f"pictures/raw has no {scene} picture for the YouTube banners")


def main():
    captions = tomllib.loads((HERE / "captions.toml").read_text())
    known = devices()
    if sys.argv[1:] == ["--youtube"]:  # From pictures/raw: no other file in pictures/store is deleted or written.
        return youtube(plain(known, False, "terminal"), plain(known, True, "world"), captions)
    chosen = sys.argv[1:] or [name for name in known if (PICTURES / "raw" / name).is_dir()]
    if missing := set(chosen) - set(known):
        sys.exit(f"config.toml has no device named {', '.join(sorted(missing))}")
    screens = {}
    for name in chosen:
        for old in (*(PICTURES / "store" / name).glob("*.png"), *(PICTURES / "store" / f"{name}-large").glob("*.png")):
            old.unlink()
    for name in chosen:
        # The open screen of a folding phone goes into the set of its outer screen.
        folder = PICTURES / "store" / known[name].get("set", name)
        folder.mkdir(parents=True, exist_ok=True)
        for old in (folder.glob(f"*-{scene}.png") for scene in known[name].get("scenes", ())):
            for file in old:
                file.unlink()
        first = len(list(folder.glob("*.png"))) + 1
        for number, scene in enumerate((s for s in ORDER if (PICTURES / "raw" / name / f"{s}.png").is_file()), first):
            with Image.open(PICTURES / "raw" / name / f"{scene}.png") as file:
                screen = file.convert("RGB")
            if "scenes" not in known[name]:  # The banner shows a plain phone and a tablet.
                screens[known[name].get("sideways", False), scene] = screen
            target = folder / f"{number}-{scene}.png"
            shape = known[name].get("frame", (ANDROID_CORNER if known[name]["kind"] == "android" else .125, .028))
            sizes = [(target, known[name]["store"])]
            if large := known[name].get("large"):
                sizes.append((PICTURES / "store" / f"{name}-large" / target.name, large))
            for target, size in sizes:
                target.parent.mkdir(exist_ok=True)
                picture(screen, captions[scene], tuple(size), *shape).save(target, optimize=True)
                print(target.relative_to(ROOT))
    # Google Play takes wide pictures among a phone's upright ones. Apple does not mix devices.
    phones = [name for name in chosen if known[name]["kind"] == "android" and not known[name].get("sideways") and "scenes" not in known[name]]
    if wide := screens.get((True, "world")):
        for name in phones:
            folder = PICTURES / "store" / name
            target = folder / f"{len(list(folder.glob('*.png'))) + 1}-large.png"
            picture(wide, captions["large"], (2560, 1440)).save(target, optimize=True)
            print(target.relative_to(ROOT))
    phone, tablet = screens.get((False, "terminal")), screens.get((True, "world"))
    if phone and tablet:
        banner = feature(phone, tablet, captions["feature"])
        for target, size in (("play-feature-graphic", (1024, 500)), ("banner-large", banner.size)):  # Play takes no other size.
            target = PICTURES / f"store/{target}.png"
            banner.resize(size, Image.Resampling.LANCZOS).save(target, optimize=True)
            print(target.relative_to(ROOT))
        youtube(phone, tablet, captions)


if __name__ == "__main__":
    main()
