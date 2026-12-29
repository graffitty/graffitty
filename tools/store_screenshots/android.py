"""Drive the Graffitty test app on an Android phone or tablet.

`Android` is the E2E `Phone` (`tests/gpui/e2e/phone.py`): real fingers, and an app
of its own (`com.graffitty.client.e2e`) beside the installed Graffitty. Everything
it changes on the device is put back, and the test app is removed."""
from functools import partial
import os
import subprocess
import time
from urllib.parse import urlparse

from PIL import Image, ImageDraw, ImageFont

from harness import ROOT, Test
from phone import ADB, DEVICE, FOLDER, IMAGE, PACKAGE, SDK, Phone, adb, boot, java_home, shell

# Marks that a person or another test may have switched on: none belongs in a picture.
# The last one is the floating accessibility button; its service keeps running.
MARKS = [("system", "show_touches"), ("system", "pointer_location"), ("secure", "accessibility_button_targets")]


def status_bar(picture, height):
    """The picture with a plain status bar: the time, Wi-Fi and a full battery.
    The device's own shows its owner's icons, and not every maker has Android's
    demo mode."""
    scale, white = 4, (240, 242, 248)
    bar = Image.new("RGB", (picture.width * scale, height * scale), picture.getpixel((picture.width // 2, 2))[:3])
    draw, h = ImageDraw.Draw(bar), height * scale
    unit, middle = h * .4, h * .56
    font = ImageFont.truetype(str(ROOT / "frontends/gpui/fonts/OpenSansSemiBold.ttf"), round(unit * 1.08))
    side = max(h * .5, bar.width * .035)
    draw.text((side, middle), "9:41", font=font, fill=white, anchor="lm")
    right = bar.width - side
    draw.rounded_rectangle((right - unit * .52, middle - unit * .42, right, middle + unit * .5), unit * .1, fill=white)
    draw.rectangle((right - unit * .37, middle - unit * .54, right - unit * .15, middle - unit * .4), fill=white)
    x, y = right - unit * 1.35, middle + unit * .46
    draw.pieslice((x - unit, y - unit, x + unit, y + unit), 225, 315, fill=white)
    picture.paste(bar.resize((picture.width, height), Image.Resampling.LANCZOS), (0, 0))
    return picture


def emulator(screen, density=420):
    """Give the private emulator of this port a screen of this size, for a store
    that asks for a shape no device at hand has. It starts again when the size changes."""
    ini = FOLDER / f"avd/{DEVICE}.avd/config.ini"
    if not ini.is_file():  # As `phone.boot` makes it.
        (FOLDER / "avd").mkdir(parents=True, exist_ok=True)
        subprocess.run([str(SDK / "cmdline-tools/latest/bin/avdmanager"), "create", "avd", "-n", DEVICE, "-k", IMAGE, "-d", "pixel_7"],
                       env={**os.environ, "ANDROID_AVD_HOME": str(FOLDER / "avd"), "JAVA_HOME": java_home()}, input=b"no\n", check=True, capture_output=True)
    wanted = {"hw.lcd.width": screen[0], "hw.lcd.height": screen[1], "hw.lcd.density": density, "skin.name": f"{screen[0]}x{screen[1]}",
              "skin.path": "_no_skin", "hw.initialOrientation": "portrait"}
    lines = dict(line.split("=", 1) for line in ini.read_text().splitlines() if "=" in line)
    lines = {key.strip(): value.strip() for key, value in lines.items()}
    if all(lines.get(key) == str(value) for key, value in wanted.items()):
        return
    listed = subprocess.run([ADB[0], "devices"], capture_output=True, text=True).stdout
    if f"{ADB[2]}\tdevice" in listed:
        adb("emu", "kill", check=False)
        while f"{ADB[2]}\t" in subprocess.run([ADB[0], "devices"], capture_output=True, text=True).stdout:
            time.sleep(.5)
        time.sleep(3)  # It still writes its disk.
    ini.write_text("".join(f"{key}={value}\n" for key, value in {**lines, **wanted}.items()))


def settle():
    """Wait until the home screen stays in front: Android restarts an app that
    opens while the emulator still applies its first configuration."""
    calm, deadline = 0, time.monotonic() + 120
    while calm < 5:
        if time.monotonic() > deadline:
            raise RuntimeError("The emulator's home screen did not settle")
        calm = calm + 1 if "Launcher" in shell("dumpsys", "window", check=False).partition("mCurrentFocus=")[2][:200] else 0
        time.sleep(1)


class Android(Phone):
    def __init__(self, *args, sideways=False, screen=None, **kwargs):
        super().__init__(*args, connect=False, video=False, **kwargs)
        self.sideways, self.marks, self.reached, self.size = sideways, None, [], screen

    def __enter__(self):
        if self.size:
            emulator(self.size)
            boot()
            settle()
        self.marks = [shell("settings", "get", *where).strip() for where in MARKS]
        try:
            for where, value in zip(MARKS, (0, 0, "")):
                shell("settings", "put", *where, value)
            super().__enter__()
            if self.sideways and not self.size:  # An emulator has its final shape already.
                self.rotate(self.across())
            return self
        except BaseException:
            self.put_back()
            raise

    def picture(self):
        self.geometry()
        whole = super().picture()
        return status_bar(whole, round(self.insets[1])) if self.insets[1] else whole

    def app_picture(self):
        """The picture without the bar below the app: a tablet's shows its owner's apps."""
        whole = self.picture()
        return whole.crop((0, 0, whole.width, whole.height - round(self.insets[3])))

    def menu(self, title):
        """Typed straight into the app: over Wi-Fi the prefix ends before `adb` types."""
        self.type = partial(Test.type, self)
        try:
            super().menu(title)
        finally:
            del self.type

    def across(self):
        """The turn that puts this device on its side; a tablet may be made for that."""
        x, y, width, height = self.windows()[0]["bounds"]
        return 0 if width > height else 1

    def reach(self, url):
        """The device reaches this port of the Mac over its cable."""
        port = urlparse(url).port
        adb("reverse", f"tcp:{port}", f"tcp:{port}")
        self.reached.append(port)

    def leave(self):
        """Back to the server list, as Android's Back."""
        self.action("Servers")

    def bistro(self):
        """Show the Bistro world, sent to the app's own files."""
        pack = self.bistro_pack()
        worlds = "files/data/worlds/bevy"
        self.say("Send the Bistro world to the device")
        send = subprocess.Popen(["tar", "-C", str(pack.parent), "--exclude", "._*", "-s", f"/^{pack.name}/bistro/", "-cf", "-", pack.name],
                                stdout=subprocess.PIPE, env={"COPYFILE_DISABLE": "1", "PATH": "/usr/bin:/bin"})
        # `adb exec-in` loses the stream on some phones; `adb shell` also returns tar's result.
        subprocess.run([*ADB, "shell", f"run-as {PACKAGE} sh -c 'mkdir -p {worlds} && tar -xf - -C {worlds}'"],
                       stdin=send.stdout, check=True, timeout=900)
        want = {file.name: file.stat().st_size for file in pack.iterdir() if not file.name.startswith("._")}
        listing = shell("run-as", PACKAGE, "sh", "-c", f"stat -c '%n %s' {worlds}/bistro/*", check=False)
        rows = dict(line.rsplit("/", 1)[-1].rsplit(" ", 1) for line in listing.splitlines() if "/" in line)
        self.need(send.wait() == 0 and rows == {name: str(size) for name, size in want.items()},
                  f"The world is on the device{'' if rows else ': ' + listing.strip()[:200]}")
        self.show_bistro()

    def put_back(self):
        for port in self.reached:
            adb("reverse", "--remove", f"tcp:{port}", check=False)
        if self.marks is None:
            return
        for where, value in zip(MARKS, self.marks):
            shell("settings", *(["delete", *where] if value == "null" else ["put", *where, value]))
        self.marks = None

    def close(self):
        try:
            super().close()
        finally:
            self.put_back()
            adb("uninstall", PACKAGE, check=False)
            (FOLDER / f"{DEVICE}.installed").unlink(missing_ok=True)
