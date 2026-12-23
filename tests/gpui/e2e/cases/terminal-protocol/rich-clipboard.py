"""Programs move text, a picture and private data through the clipboard with
OSC 5522. Ported from a Windows replay: Windows and its clipboard are not
covered. macOS has no primary selection either."""
import base64
import random
import struct
import zlib

from _osc import Tty, answer, clipboard, config, consent, encoded

SETUP = {"client": config("allow")}


def packet(metadata, value=None):
    return f"\x1b]5522;{metadata}" + ("" if value is None else ";" + value) + "\x1b\\"


def reply(data, types):
    result = packet("type=read:status=OK")
    for mime in types:
        for offset in range(0, len(data[mime]), 4096):
            result += packet("type=read:status=DATA:mime=" + encoded(mime), encoded(data[mime][offset:offset + 4096]))
    return result + packet("type=read:status=DONE")


def picture():
    """A PNG of noise, over 128 KiB, so that it takes many messages."""
    rng = random.Random(4729)
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\0" + rng.randbytes(256 * 4) for _ in range(256))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 256, 256, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def play(t):
    tty = Tty(t)
    text = "Unicode café 🏰 한글"
    data = {"text/plain": text.encode(), "image/png": picture(), "application/x-graffitty-binary": b"\0\1\xff\0\0"}
    ask_text = packet("type=read", encoded("text/plain"))

    def exactly(expected, message, since, seconds=3.):
        # Not Tty.got: the picture's bytes would fill the log.
        got = lambda: tty.received[since:]
        t.soon(lambda: len(got()) >= len(expected), f"{message}: {len(expected)} bytes come", seconds)
        tty.write("")
        same = got() == expected
        t.check(same, "They are exactly the expected ones" + ("" if same else f" (received {len(got())}: {got()[:300]!r})"))

    t.say("Write three kinds of data and an alias; list them; read them back")
    output = packet("type=write")
    for mime, value in data.items():
        body = encoded(value)
        for offset in range(0, len(body), 4096):
            output += packet("type=wdata:mime=" + encoded(mime), body[offset:offset + 4096])
    output += packet("type=walias:mime=" + encoded("image/png"), encoded("application/x-graffitty-png")) + packet("type=wdata")
    data["application/x-graffitty-png"] = data["image/png"]
    names = sorted(data)
    since = len(tty.received)
    tty.write(output)
    exactly(packet("type=write:status=DONE"), "The write is confirmed", since, 15.)
    t.check(clipboard(t) == text, "Other apps see the text")
    since = len(tty.received)
    tty.write(packet("type=read", encoded(".")))
    t.wait(lambda: tty.received[since:].endswith(packet("type=read:status=DONE")), "The list comes", quiet=True)
    listing = tty.received[since:]
    found = base64.b64decode(listing.split(encoded(".") + ";")[1].split("\x1b")[0]).decode().split()
    # macOS itself offers the picture in one more format.
    t.check(sorted(set(found) - {"image/tiff"}) == names and len(found) == len(set(found)), f"The list names all four ({found})")
    t.check(listing == reply({".": " ".join(found).encode()}, ["."]), "The list has the exact form")
    since = len(tty.received)
    tty.write(packet("type=read", encoded(" ".join(names))))
    exactly(reply(data, names), "All four come back", since, 15.)

    t.say("Reads off, then writes off")
    t.relaunch(client=config("deny"))
    since = len(tty.received)
    tty.write(ask_text)
    tty.got(packet("type=read:status=EPERM"), "A read is refused", since)
    t.relaunch(client=config("ask", write=False))
    since = len(tty.received)
    tty.write(packet("type=write"))
    tty.got(packet("type=write:status=EPERM"), "A write is refused", since)

    t.say("Ask each time")
    t.relaunch(client=config("ask"))
    t.ask("clipboard", text=text)  # The test app's own clipboard ended with it.
    since = len(tty.received)
    tty.write(ask_text)
    consent(t, "consent")
    answer(t, "clipboard-deny")
    tty.got(packet("type=read:status=EPERM"), "Deny refuses the read", since)
    since = len(tty.received)
    tty.write(ask_text)
    consent(t, "consent-again")
    answer(t, "clipboard-allow")
    tty.got(reply(data, ["text/plain"]), "Allow once sends the text", since)
    since = len(tty.received)
    tty.write(ask_text)
    consent(t, "consent-third")
    t.relaunch(client=config("ask"))
    t.settle()
    t.check(not t.has("clipboard-consent"), "After a restart of the app the open question is gone")
    tty.got("", "It sent no data", since)

    t.say("The primary selection, which macOS lacks")
    tty.write(packet("type=read:loc=primary", encoded("text/plain")) + packet("type=write:loc=primary"))
    tty.got(packet("type=read:status=ENOSYS") + packet("type=write:status=ENOSYS"), "Both say that it is not supported", since)
    tty.finish()
