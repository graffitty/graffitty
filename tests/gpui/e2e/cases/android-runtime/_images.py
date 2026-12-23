"""Pictures that programs draw in a terminal (kitty's graphics protocol)."""
import base64
import io
import random
import tempfile
from pathlib import Path

from PIL import Image

MAGENTA, CYAN, YELLOW = (255, 0, 255), (0, 255, 255), (255, 255, 0)
NAMES = {MAGENTA: "magenta", CYAN: "cyan", YELLOW: "yellow"}


def png(color):
    """One colour, and a hidden mark that makes every picture a new one."""
    image, file = Image.new("RGBA", (96, 96), (*color, 255)), io.BytesIO()
    image.putpixel((0, 0), (*random.randbytes(3), 0))
    image.save(file, "PNG")
    return file.getvalue()


def inline(color, number, row):
    """The shell command that sends a picture's bytes through the terminal."""
    return show("f=100", base64.b64encode(png(color)).decode(), number, row)


def from_file(color, number, row):
    """The command that names a file on the server, and that file."""
    # Only a temporary file with this name in it may be deleted after reading.
    file = Path(tempfile.gettempdir()) / f"tty-graphics-protocol-{random.randrange(1 << 30)}.png"
    file.write_bytes(png(color))
    return show("f=100,t=t", base64.b64encode(str(file).encode()).decode(), number, row), file


def show(kind, data, number, row):
    return f"printf '\\033[{row};1H\\033_Ga=T,{kind},i={number},p=1,c=8,r=4,q=2;{data}\\033\\\\\\033[{row + 4};1H\\n'"


def delete(number):
    return f"printf '\\033_Ga=d,d=I,i={number},q=2\\033\\\\'"


def drawn(t, color):
    """How many of the window's pixels have the picture's colour."""
    return sum(all(abs(a - b) < 40 for a, b in zip(p, color)) for p in t.capture(shrink=2).convert("RGB").get_flattened_data())


def sees(t, color, message, seconds=20):
    t.wait(lambda: drawn(t, color) > 400, message, seconds)


def gone(t, color, message, seconds=20):
    t.wait(lambda: drawn(t, color) < 20, message, seconds)
