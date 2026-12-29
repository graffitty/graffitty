"""Drive the Android test app on a private emulator that has no window, or on
a connected phone.

`Phone` is a `Test` (`harness.py`) whose app runs on Android. Fingers, keys and
the on-screen keyboard go through Android itself. Names, state and terminal
text come from the app's test connection. It talks to its own emulator, unless
`run.py --adb SERIAL` names a phone; that phone gets its settings back after
each case."""
from contextlib import contextmanager, nullcontext
import json
import os
import re
from pathlib import Path
import shlex
import struct
import subprocess
import threading
import time
from urllib.parse import urlparse

from PIL import Image

from harness import ROOT, Element, Failed, Link, Test

FOLDER = ROOT / "build/gpui-e2e-android"
APK = Path(os.environ.get("GRAFFITTY_E2E_APK") or FOLDER / "graffitty-gpui.apk")
PACKAGE = "com.graffitty.client.e2e"
ACTIVITY = f"{PACKAGE}/com.graffitty.gpui.GraffittyActivity"
PORT = int(os.environ.get("GRAFFITTY_E2E_PHONE") or 5580)  # Each private emulator has its own even port.
SERIAL = os.environ.get("GRAFFITTY_E2E_ADB")  # A connected phone, as `adb devices` lists it.
DEVICE = "connected-phone" if SERIAL else "graffitty-e2e" + ("" if PORT == 5580 else f"-{PORT}")
SDK = Path(os.environ.get("ANDROID_HOME") or Path.home() / "Library/Android/sdk")
IMAGE = "system-images;android-36;google_apis;arm64-v8a"
ADB = [str(SDK / "platform-tools/adb"), "-s", SERIAL or f"emulator-{PORT}"]
SLOWER = 3 if SERIAL else 1  # A phone may answer over a slow wireless link: wait longer.
VIEW = 1000  # The phone's height in a recording.
# Linux input codes, for the touch screen and the USB keyboard.
SYN, KEY, REL, ABS = 0, 1, 2, 3
SET_EVENTS, SET_KEYS, SET_RELATIVE, SET_AXES, SET_PROPERTIES = 100, 101, 102, 103, 110
KEYS = {name: first + i for first, row in (
    (1, "ESC 1 2 3 4 5 6 7 8 9 0 MINUS EQUAL BACKSPACE TAB Q W E R T Y U I O P LEFTBRACE RIGHTBRACE ENTER LEFTCTRL"),
    (30, "A S D F G H J K L SEMICOLON APOSTROPHE GRAVE LEFTSHIFT BACKSLASH Z X C V B N M COMMA DOT SLASH RIGHTSHIFT"),
    (56, "LEFTALT SPACE CAPSLOCK F1 F2 F3 F4 F5 F6 F7 F8 F9 F10"), (87, "F11 F12"),
    (102, "HOME UP PAGEUP LEFT RIGHT END DOWN PAGEDOWN INSERT DELETE"), (125, "LEFTMETA")) for i, name in enumerate(row.split())}
SLOT, X, Y, TOOL, TRACKING, PRESSURE = 0x2F, 0x35, 0x36, 0x37, 0x39, 0x3A
BTN_TOUCH = 0x14A
BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112}


def adb(*args, timeout=60, check=True, **kwargs):
    done = subprocess.run([*ADB, *map(str, args)], capture_output=True, timeout=timeout, **kwargs)
    if check and done.returncode:
        raise RuntimeError(f"adb {' '.join(map(str, args[:3]))}: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


def shell(*args, **kwargs):
    """A command on the emulator, each argument passed as is."""
    return adb("shell", shlex.join(map(str, args)), **kwargs).decode(errors="replace").replace("\r", "")


def java_home():
    for home in (os.environ.get("JAVA_HOME"), "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home"):
        if home and (Path(home) / "bin/java").is_file():
            return home
    raise RuntimeError("Set JAVA_HOME to a JDK")


# What a case may change on a phone. `None` was not set.
SETTINGS = [("system", "accelerometer_rotation"), ("system", "user_rotation"), ("secure", "stylus_handwriting_enabled"),
            ("secure", "default_input_method"), ("secure", "selected_input_method_subtype")]
GBOARD = "com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME"


def keep_settings():
    """Remember a phone's own settings. A file left by a run that was killed holds the real ones."""
    kept = FOLDER / f"{DEVICE}.settings.json"
    if not kept.is_file():
        kept.write_text(json.dumps([shell("settings", "get", *where).strip() for where in SETTINGS]))


def restore_settings():
    kept = FOLDER / f"{DEVICE}.settings.json"
    if kept.is_file():
        for where, value in zip(SETTINGS, json.loads(kept.read_text())):
            shell("settings", *(["delete", *where] if value == "null" else ["put", *where, value]))
        kept.unlink()


def boot():
    """Start the private emulator, creating it the first time (about a minute)."""
    listed = subprocess.run([ADB[0], "devices"], capture_output=True, text=True, timeout=30).stdout
    if SERIAL:
        if f"{SERIAL}\tdevice" not in listed:
            raise RuntimeError("The phone is not connected: see `A connected phone` in tests/gpui/e2e/README.md")
        shell("input", "keyevent", "KEYCODE_WAKEUP")
        if "isKeyguardShowing=true" in shell("dumpsys", "window"):
            raise RuntimeError("The phone is locked: unlock it, and keep it awake while the tests run")
        if GBOARD not in shell("ime", "list", "-s", "-a"):
            raise RuntimeError("The phone needs Gboard, the keyboard the cases use")
        keep_settings()
        shell("ime", "enable", GBOARD)
        shell("ime", "set", GBOARD)
        return
    if f"emulator-{PORT}\tdevice" not in listed:
        env = {**os.environ, "ANDROID_AVD_HOME": str(FOLDER / "avd"), "JAVA_HOME": java_home()}
        if not (FOLDER / f"avd/{DEVICE}.ini").is_file():
            (FOLDER / "avd").mkdir(parents=True, exist_ok=True)
            tools = SDK / "cmdline-tools/latest/bin"
            subprocess.run([str(tools / "avdmanager"), "create", "avd", "-n", DEVICE, "-k", IMAGE, "-d", "pixel_7"],
                           env=env, input=b"no\n", check=True, capture_output=True)
        subprocess.Popen(
            [str(SDK / "emulator/emulator"), "-avd", DEVICE, "-port", str(PORT), "-no-window", "-no-audio", "-no-boot-anim",
             "-cores", "2", "-memory", "2048", "-gpu", "host", "-no-snapshot", "-camera-back", "none", "-camera-front", "none"],
            env=env, stdin=subprocess.DEVNULL, stdout=(FOLDER / f"{DEVICE}.log").open("w"), stderr=subprocess.STDOUT,
            start_new_session=True)
        adb("wait-for-device", timeout=120)
    if adb("emu", "avd", "name", timeout=120).decode().split()[:1] != [DEVICE]:
        raise RuntimeError(f"emulator-{PORT} is not the test emulator; close it first")
    deadline = time.monotonic() + 150
    while b"1" not in adb("shell", "getprop", "sys.boot_completed", check=False):
        if time.monotonic() > deadline:
            raise RuntimeError(f"The emulator did not start; see {FOLDER / f'{DEVICE}.log'}")
        time.sleep(1)
    for _ in range(10):  # Its `adbd` may still start again.
        done = adb("root", check=False)  # For its touch screen.
        adb("wait-for-device")
        if b"0" == adb("shell", "id", "-u", check=False).strip():
            return
        time.sleep(1)
    raise RuntimeError(f"The emulator gave no root access: {done.decode(errors='replace').strip()}")


class Added:
    """An input device that Android's `uinput` command adds until `close`."""
    def __init__(self, name, configuration, **more):
        self.shell = subprocess.Popen([*ADB, "shell", "-T", "uinput -"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
        self.queue = None
        self.send(command="register", name=name, vid=0x18D1, pid=0x1234, bus="usb",
                  configuration=[{"type": kind, "data": data} for kind, data in configuration], **more)
        deadline = time.monotonic() + 10
        while name not in shell("dumpsys", "input"):
            if time.monotonic() > deadline:
                raise RuntimeError(f"Android did not add the {name}")
            time.sleep(.1)
        time.sleep(.5)

    def send(self, **command):
        line = json.dumps({"id": 1, **command}).encode() + b"\n"
        if self.queue is not None:
            return self.queue.append(line)
        self.shell.stdin.write(line)
        self.shell.stdin.flush()

    @contextmanager
    def timed_there(self):
        """Send everything inside at once, with its pauses (`delay`) timed by the
        phone: over a slow link a short tap would otherwise become a long press."""
        self.queue, self.pauses = [], 0.
        try:
            yield
        finally:
            lines, self.queue = self.queue, None
            self.shell.stdin.write(b"".join(lines))
            self.shell.stdin.flush()
        time.sleep(self.pauses)

    def delay(self, seconds):
        if seconds < .001:
            return  # `uinput` quits at a pause of 0.
        self.pauses += seconds
        self.send(command="delay", duration=round(seconds * 1000))

    def inject(self, *events):
        self.send(command="inject", events=[part for event in events for part in event])

    def close(self):
        try:
            self.shell.stdin.close()
        except BrokenPipeError:
            pass  # `uinput` or the link has ended already.
        self.shell.terminate()
        self.shell.wait(5)


class Fingers:
    """Real touches: Linux input events written to the emulator's touch screen,
    or to a second touch screen that Android's `uinput` adds to a phone."""
    def __init__(self):
        self.width, self.height = map(int, shell("wm", "size").split()[-1].split("x"))
        self.turn, self.down, self.next = 0, {}, 1
        self.report = None
        self.added = None
        if SERIAL:
            axes = {SLOT: 9, X: 32767, Y: 32767, TOOL: 0, TRACKING: 65535, PRESSURE: 1024}
            self.added = Added("Test Touch Screen", [
                (SET_EVENTS, [KEY, ABS]), (SET_KEYS, [BTN_TOUCH]), (SET_AXES, list(axes)), (SET_PROPERTIES, [1])],  # 1: a screen, not a pad
                abs_info=[{"code": code, "info": {"value": 0, "minimum": 0, "maximum": most, "fuzz": 0, "flat": 0, "resolution": 0}}
                          for code, most in axes.items()])
        else:
            self.shell = subprocess.Popen([*ADB, "shell", "-T", "cat > /dev/input/event1"], stdin=subprocess.PIPE)

    @contextmanager
    def together(self):
        """One report for every finger inside, as a touch screen sends them.
        Android guesses where a finger goes next from its last two reports, so
        fingers reported alone would seem to move apart by half a step."""
        self.report = []
        try:
            yield
        finally:
            events, self.report = self.report, None
            if events:
                self.send(*events)

    def send(self, *events):
        if self.report is not None:
            return self.report.extend(events)
        if self.added:
            return self.added.inject(*events, (KEY, BTN_TOUCH, int(bool(self.down))), (SYN, 0, 0))
        self.shell.stdin.write(b"".join(struct.pack("<qqHHi", 0, 0, *event) for event in (*events, (SYN, 0, 0))))
        self.shell.stdin.flush()

    def touch(self, phase, x, y, finger=1):
        """`x`, `y` in display pixels, as the display is turned now."""
        # The panel does not turn with the display.
        if self.turn == 1:
            x, y = self.width - y, x
        elif self.turn == 3:
            x, y = y, self.height - x
        slot = (ABS, SLOT, finger - 1)
        if phase == "ended":
            if self.down.pop(finger, None):
                self.send(slot, (ABS, PRESSURE, 0), (ABS, TRACKING, -1))
            return
        events = [slot]
        if finger not in self.down:
            self.down[finger], self.next = self.next, self.next % 60000 + 1
            events += [(ABS, TRACKING, self.down[finger]), (ABS, TOOL, 0)]
        self.send(*events, (ABS, X, round(x / self.width * 32767)), (ABS, Y, round(y / self.height * 32767)), (ABS, PRESSURE, 512))

    def close(self):
        for finger in list(self.down):
            self.touch("ended", 0, 0, finger)
        if self.added:
            return self.added.close()
        self.shell.stdin.close()
        try:
            self.shell.wait(5)
        except subprocess.TimeoutExpired:
            self.shell.kill()


class Keyboard(Added):
    """A USB keyboard plugged into the phone, for shortcuts and typing with
    the on-screen keyboard closed. Android may hide its own while it is there."""
    def __init__(self):
        super().__init__("Test Keyboard", [(SET_EVENTS, [KEY]), (SET_KEYS, list(range(1, 128)))])

    def press(self, *keys):
        """Linux key names held together, such as `LEFTCTRL`, `C`."""
        self.inject(*(event for down, names in ((1, keys), (0, reversed(keys))) for name in names
                      for event in ((KEY, KEYS[name], down), (SYN, 0, 0))))


class Mouse(Added):
    """A USB mouse plugged into the phone. Android draws its own pointer."""
    def __init__(self, phone):
        super().__init__("Test Mouse", [(SET_EVENTS, [KEY, REL]), (SET_KEYS, list(BUTTONS.values())), (SET_RELATIVE, [0, 1, 8])])
        self.phone = phone

    def move(self, target, y=None):
        """Point at a target. Android speeds a mouse up, so look where the pointer is and correct."""
        want = self.phone.on_display(*self.phone._point(target, y))
        for _ in range(40):
            at = self.where()
            if at is None:
                self.inject((REL, 0, 1), (SYN, 0, 0))  # The pointer appears with its first movement.
                time.sleep(.1)
                continue
            off = [goal - now for goal, now in zip(want, at)]
            if max(map(abs, off)) < 4:
                return
            step = [round(max(-60, min(60, part / 3))) or (part > 0) - (part < 0) for part in off]
            self.inject((REL, 0, step[0]), (REL, 1, step[1]), (SYN, 0, 0))
            time.sleep(.05)
        raise Failed(f"The mouse pointer did not reach {want} (it is at {self.where()})")

    @staticmethod
    def where():
        """Where Android's newest mouse event says the pointer is, in display pixels."""
        found = re.findall(r"source=MOUSE,.*?xCursorPosition=(-?[\d.]+), yCursorPosition=(-?[\d.]+)", shell("dumpsys", "input"))
        return found and tuple(map(float, found[-1])) or None

    def press(self, button="left"):
        self.inject((KEY, BUTTONS[button], 1), (SYN, 0, 0))

    def release(self, button="left"):
        self.inject((KEY, BUTTONS[button], 0), (SYN, 0, 0))

    def click(self, button="left"):
        self.press(button)
        time.sleep(.05)
        self.release(button)

    def wheel(self, notches):
        """Positive turns the wheel away from the hand, which shows what is above."""
        for _ in range(abs(notches)):
            self.inject((REL, 8, 1 if notches > 0 else -1), (SYN, 0, 0))
            time.sleep(.05)


class Screen(threading.Thread):
    """The phone's display as live video; `latest` is the newest picture."""
    def __init__(self, size, sideways=False):
        super().__init__(daemon=True)
        self.size, self.sideways, self.latest, self.closed = size, sideways, None, False
        # Android 14 and later record without a limit; older ones for three minutes at most.
        self.limit = "0" if int(shell("getprop", "ro.build.version.sdk")) >= 34 else "180"
        self.record()
        self.start()

    def record(self):
        size, sideways = self.size, self.sideways
        self.source = subprocess.Popen(
            [*ADB, "exec-out", "screenrecord", "--output-format=h264", "--time-limit", self.limit, "--bit-rate", "6M",
             "--size", "1200x540" if sideways else "540x1200", "-"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        side = max(size)
        self.decoder = subprocess.Popen(
            ["ffmpeg", "-v", "error", "-probesize", "32", "-flags", "low_delay", "-threads", "1", "-f", "h264", "-i", "-",
             "-vf", f"scale={side}:{side}:force_original_aspect_ratio=decrease,pad={side}:{side}:0:0", "-fps_mode", "passthrough",
             "-pix_fmt", "rgb24", "-f", "rawvideo", "-"],
            stdin=self.source.stdout, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)

    def run(self):
        side = max(self.size)
        while not self.closed:
            while len(data := self.decoder.stdout.read(side * side * 3)) == side * side * 3:
                self.latest = Image.frombytes("RGB", (side, side), data)
            if self.limit == "0" or self.closed:
                return
            self.record()  # The time limit ended it.

    def close(self):
        self.closed = True
        self.source.terminate()
        self.decoder.terminate()
        self.source.wait(5)
        self.decoder.wait(5)


class Process:
    """The app on the emulator, with the calls `Test` makes on its own process."""
    returncode = 0

    def poll(self):
        if shell("pidof", PACKAGE, check=False).strip():
            return None
        return 1

    def terminate(self):
        shell("am", "force-stop", PACKAGE)

    kill = terminate

    def wait(self, _seconds=10):
        deadline = time.monotonic() + 10
        while self.poll() is None and time.monotonic() < deadline:
            time.sleep(.05)


class Phone(Test):
    """`connect=False` in a case's SETUP leaves it at the server list."""
    listen = "127.0.0.1:0"

    def __init__(self, *args, connect=True, **kwargs):
        super().__init__(*args, **kwargs)
        self.signing_in = connect
        self.fingers = self.screen = self.logcat = None
        self.scale, self.insets = 1., [0, 0, 0, 0]

    # --- setup ------------------------------------------------------------

    def __enter__(self):
        if not APK.is_file():
            raise RuntimeError(f"{APK} is missing: run `mise run gpui:e2e:build-android`")
        boot()
        installed = FOLDER / f"{DEVICE}.installed"
        stamp = f"{APK.stat().st_mtime_ns} {APK.stat().st_size}"
        if PACKAGE not in shell("pm", "list", "packages", PACKAGE) or not installed.is_file() or installed.read_text() != stamp:
            adb("install", "--no-incremental", "-r", APK, timeout=400)
            installed.write_text(stamp)
        shell("am", "force-stop", PACKAGE)
        shell("pm", "clear", PACKAGE)
        shell("settings", "put", "system", "accelerometer_rotation", 0)
        shell("settings", "put", "system", "user_rotation", 0)
        # The emulator's touch screen also reports a stylus, which opens a tutorial.
        shell("settings", "put", "secure", "stylus_handwriting_enabled", 0)
        # A Korean case that stopped early must not leave the next one typing Korean.
        shell("settings", "put", "secure", "selected_input_method_subtype", 1594443099)  # English (US)
        shell("input", "keyevent", "KEYCODE_WAKEUP")
        shell("wm", "dismiss-keyguard")
        self.fingers = Fingers()
        os.chdir("/tmp")  # The server's first shell starts here, not in the checkout.
        return super().__enter__()

    def write_client(self, text):
        path = f"/data/data/{PACKAGE}/files/config"
        script = f"mkdir -p {path} && cat > {path}/client.toml"
        adb("shell", f"run-as {PACKAGE} sh -c {shlex.quote(script)}", input=(("" if text.startswith("language") else 'language = "en-US"\n') + text).encode())

    def launch(self, *_args):
        self.log = (self.folder / "app.log").open("a")
        self.write_client(self.client)
        self.start_app()
        self.link = self.wait(self._connect, "The app opens its test connection", 40, quiet=True)
        self.wait(lambda: self.has("home-start") or self.window_kind(), "The first page is drawn", 30, quiet=True)
        self.wait(lambda: not shell("dumpsys", "window", "windows").count("Splash Screen " + PACKAGE), "The launch picture leaves", 10, quiet=True)
        time.sleep(1)  # The app's own launch picture fades over the first page, and takes taps until then.
        if self.video:
            from harness import Recorder
            size = (round(VIEW * self.fingers.width / self.fingers.height), VIEW)
            self.screen = Screen(size)
            self.overlay.panel = VIEW if self.fingers.turn else size[0]
            self.recorder = Recorder(self, self.folder / "video.mp4")
            self.recorder.start()
        if self.signing_in:
            self.sign_in()

    def start_app(self, *_args):
        port = urlparse(self.remote()["url"]).port
        adb("reverse", f"tcp:{port}", f"tcp:{port}")
        self.reversed = port
        if not self.logcat:
            adb("logcat", "-c")
            self.logcat = subprocess.Popen([*ADB, "logcat", "-v", "time", "graffitty:V", "AndroidRuntime:E", "DEBUG:E", "*:S"],
                                           stdout=self.log, stderr=self.log)
        shell("am", "start", "-W", "-n", ACTIVITY)
        self.wait(lambda: PACKAGE in self.focused(), "Android gives the app the input focus", 20, quiet=True)
        time.sleep(.7)  # Android's own opening animation takes no touches.
        self.process = Process()
        # One case at a time uses a phone. Links left by a restart or a stopped
        # case would pile up until adb itself runs out of files.
        for line in adb("forward", "--list").decode().splitlines():
            match line.split():
                case [device, port, "localabstract:graffitty-e2e"] if device == ADB[-1]:
                    adb("forward", "--remove", port, check=False)
        self.port = int(adb("forward", "tcp:0", "localabstract:graffitty-e2e"))

    def focused(self):
        """The window that Android sends keys to."""
        return next((line for line in shell("dumpsys", "window").splitlines() if "mCurrentFocus" in line), "")

    def connect(self):
        link = Link.__new__(Link)
        import socket
        link.socket = socket.create_connection(("127.0.0.1", self.port), 30)
        link.file = link.socket.makefile("rb")
        link.ask("windows")  # adb accepts a connection before the app listens.
        return link

    def _connect(self):
        try:
            return super()._connect()
        except (RuntimeError, ValueError):
            return None

    def relaunch(self, client=None, video=False):
        """Restart the app and keep its data. The recording goes on."""
        self.process.terminate()
        self.process.wait()
        if client is not None:
            self.write_client(client)
        self.window = None
        self.start_app()
        self.link = self.wait(self._connect, "The app opens its test connection again", 40, quiet=True)

    def close(self):
        try:
            super().close()
        finally:
            try:
                for part in (self.screen, self.fingers):
                    if part:
                        part.close()
            finally:
                if SERIAL:  # Whatever failed, the phone gets its own settings back.
                    restore_settings()
            if self.logcat:
                self.logcat.terminate()
            if getattr(self, "reversed", None):
                adb("reverse", "--remove", f"tcp:{self.reversed}", check=False)
            if getattr(self, "port", None):
                adb("forward", "--remove", f"tcp:{self.port}", check=False)

    def messages(self):
        return super().messages() if self.window_kind() else []

    def check_guard(self):
        self.blocked = []
        log = (self.folder / "app.log").read_text(errors="replace")
        bad = [line for line in log.splitlines() if any(w in line for w in ("panicked", "GPU error", "FATAL EXCEPTION", "device lost", "Fatal signal"))]
        self.check(not bad, "The app's log has no crash or GPU error" + (f": {bad[0][:200]}" if bad else ""))

    def sign_in(self, name="Test Mac", url=None, token=None):
        """Setup: add the private server with fingers and the keyboard."""
        remote = self.remote()
        self.say("Setup: sign in to the private server")
        self.tap("add-server")
        # Android says the keyboard shows before it is drawn: wait until it takes its room.
        tall = self.windows()[0]["bounds"][3]
        self.wait(lambda: self.has("server-field-2") and self.windows()[0]["bounds"][3] < tall * .85,
                  "The form and its keyboard open", 20, quiet=True)
        self.settle_page()
        for index, text in ((0, name), (2, url or remote["url"]), (3, token or remote["token"])):
            self.reveal(f"server-field-{index}", "server-form")
            self.fill(f"server-field-{index}", text)
        self.tap("server-save")
        self.enter()

    def fill(self, field, text, clear=False):
        """Tap a form field that does not have the keyboard yet, wait until Android's keyboard has moved to it, then type.
        `clear` replaces the old text, also in a field that already has the keyboard."""
        def starts():
            return max(map(int, re.findall(r"StartInput #(\d+)", shell("dumpsys", "input_method"))), default=0)
        before = starts()
        for attempt in range(4):
            if attempt:  # Shown in the report, so a tap the app dropped is not hidden.
                self.say(f"Setup: tap {field} again, the keyboard did not move")
            self.tap(field)
            deadline = time.monotonic() + (2 if clear else 4)
            while starts() == before and time.monotonic() < deadline:
                time.sleep(.05)
            if starts() != before or clear:
                break
        else:
            raise RuntimeError(f"The keyboard never moved to {field}")
        time.sleep(.4)
        if clear:
            self.key("CTRL_LEFT", "A")
        self.type(text)

    def enter(self):
        """Tap the logo of a connected server list, which opens the workspace."""
        self.wait(self.window_kind, "The server connects", 40, quiet=True)
        self.settle_page()
        # The list is drawn anew when its server connects.
        self.wait(lambda: self.has("home-start") or self.state()["ready"], "The list or the workspace is drawn", 20, quiet=True)
        # The logo is drawn before its server can open: a tap then rightly does nothing.
        for attempt in range(5):
            logo = self.elements("home-start")
            if not logo:
                break
            if attempt:
                self.say("Setup: tap the logo again, the server was not ready")
            self.tap(logo[-1])
            deadline = time.monotonic() + 3
            while self.has("home-start") and time.monotonic() < deadline:
                time.sleep(.05)
        self.wait(lambda: not self.has("home-start"), "The workspace opens", quiet=True)
        self.wait(lambda: self.window_kind() and self.state()["ready"], "The first terminal is ready", 40, quiet=True)
        self.settle()

    def settle_page(self, seconds=5.):
        """Wait until a page without a workspace stops moving."""
        last, since, deadline = None, time.monotonic(), time.monotonic() + seconds
        while time.monotonic() < deadline:
            now = [(e.path, e.bounds) for e in self.elements()]
            if now != last:
                last, since = now, time.monotonic()
            elif time.monotonic() - since > .3:
                return
            time.sleep(.05)

    def window_kind(self):
        """Whether a server is connected: the list alone has no workspace."""
        return any(w["desktop"] for w in self.windows())

    def reveal(self, name, inside):
        """Swipe a list or form until all of `name` is on screen."""
        for _ in range(12):
            found = [e for e in self.elements() if e.name == name]
            if found and found[-1].visible[3] >= found[-1].bounds[3] - 1:
                return found[-1]
            box = self.find(inside).visible
            up = not found or found[-1].bounds[1] >= box[1]
            middle, reach = box[0] + 6, box[3] * .3
            y = box[1] + box[3] * (.7 if up else .3)
            self.swipe((middle, y), (middle, y + (-reach if up else reach)), .25, end_hold=.12)
            time.sleep(.25)
        self.need(False, f"{name} can be scrolled to")

    # --- the display ------------------------------------------------------

    def geometry(self):
        reply = self.link.ask("windows")
        self.scale, self.insets = reply["scale"] or 1., reply["insets"]

    def on_display(self, x, y):
        """A window point in display pixels."""
        return x * self.scale + self.insets[0], y * self.scale + self.insets[1]

    def frame(self, _link):
        picture = self.screen.latest
        if picture is None:
            picture = Image.new("RGB", (VIEW, VIEW))
        result = Image.new("RGBA", (self.overlay.panel + 750, VIEW), (24, 28, 34, 255))
        result.paste(picture.crop((0, 0, self.overlay.panel, VIEW)), (0, 0))
        return result

    def picture(self):
        import io
        return Image.open(io.BytesIO(adb("exec-out", "screencap", "-p"))).convert("RGBA")

    def capture(self, shrink=1, **_params):
        """The window's part of the display."""
        self.geometry()
        whole = self.picture()
        left, top, right, bottom = map(round, self.insets)
        window = whole.crop((left, top, whole.width - right, whole.height - bottom))
        return window.resize((window.width // shrink, window.height // shrink)) if shrink > 1 else window

    def rotate(self, turn):
        """Turn the display: 0 upright, 1 and 3 on its sides."""
        shell("settings", "put", "system", "user_rotation", turn)
        self.wait(lambda: self.windows()[0]["bounds"][2] > self.windows()[0]["bounds"][3] if turn % 2
                  else self.windows()[0]["bounds"][2] < self.windows()[0]["bounds"][3], "The app turns", quiet=True)
        self.fingers.turn = turn
        if self.screen:
            old, self.screen = self.screen, Screen(self.screen.size, bool(turn % 2))
            old.close()
            self.overlay.panel = VIEW if turn % 2 else round(VIEW * self.fingers.width / self.fingers.height)

    def keyboard(self):
        """Whether Android shows its on-screen keyboard."""
        return "mInputShown=true" in shell("dumpsys", "input_method")

    # --- fingers ----------------------------------------------------------

    def _point(self, target, y=None):
        """A named target may still be sliding, as when the keyboard opens."""
        if y is None and isinstance(target, str):
            last, same, deadline = None, 0, time.monotonic() + 3
            while same < 3 and time.monotonic() < deadline:
                now = self.find(target).visible
                last, same = now, same + 1 if now == last else 0
                time.sleep(.04)
            return self.uncovered(target)
        return super()._point(target, y)

    def uncovered(self, name):
        """A point of `name` that no round button covers: on a small phone they can
        sit over the middle of a control, and a person then taps beside them."""
        elements = self.elements()
        x, y, w, h = self.find(name).visible
        round_buttons = [] if name.startswith("floating-control") else [
            e.bounds for e in elements if e.name.startswith("floating-control") and e.shown]
        middle = (x + w / 2, y + h / 2)
        free = lambda p: not any(b[0] - 4 < p[0] < b[0] + b[2] + 4 and b[1] - 4 < p[1] < b[1] + b[3] + 4 for b in round_buttons)
        points = [(x + w * i / 12, y + h * j / 12) for i in range(1, 12) for j in range(1, 12)]
        points = [p for p in points if free(p)]
        if free(middle) or not points:
            return middle
        self.say(f"A round button covers the middle of {name}: tap beside it")
        return min(points, key=lambda p: (p[0] - middle[0]) ** 2 + (p[1] - middle[1]) ** 2)

    def touch(self, phase, x, y, finger=1):
        if phase == "started":
            self.geometry()
        self.at = (x, y)
        here = self.on_display(x, y)
        shown = VIEW / max(self.fingers.width, self.fingers.height)
        self.overlay.pointer = (here[0] * shown, here[1] * shown)
        self.overlay.pressed = phase in ("started", "moved")
        self.fingers.touch(phase, *here, finger)

    def send(self, *events):
        """Fingers go through Android; anything else goes straight to the app."""
        with self.fingers.together():
            for event in events:
                if event["type"] == "touch":
                    self.touch(event["phase"], event["x"], event["y"], event["id"])
                else:
                    super().send(event)

    def gesture(self):
        """One gesture and the pause to use inside it."""
        added = self.fingers.added
        return (added.timed_there(), added.delay) if added else (nullcontext(), time.sleep)

    def wait(self, ready, message, seconds=10., quiet=False):
        return super().wait(ready, message, seconds * SLOWER, quiet)

    def settle(self, seconds=10.):
        return super().settle(seconds * SLOWER)

    def tap(self, target, y=None, hold=.05):
        x, y = self._point(target, y)
        gesture, pause = self.gesture()
        with gesture:
            self.touch("started", x, y)
            pause(hold)
            self.touch("ended", x, y)
        self.overlay.ripple(self.overlay.pointer)

    def swipe(self, start, end, seconds=.4, hold=0., end_hold=0.):
        """Drag one finger after resting it for `hold` seconds. `end_hold`
        rests it before it lifts, so nothing coasts on."""
        (x, y), (to_x, to_y) = self._point(start), self._point(end)
        gesture, pause = self.gesture()
        with gesture:
            self.touch("started", x, y)
            pause(hold)
            steps = max(4, int(seconds * 60))
            for i in range(1, steps + 1):
                self.touch("moved", x + (to_x - x) * i / steps, y + (to_y - y) * i / steps)
                pause(seconds / steps)
            pause(end_hold)
            self.touch("ended", to_x, to_y)

    def click(self, target, y=None, button="left", clicks=1):
        """On a phone the shared steps tap."""
        if button != "left":
            raise Failed("A phone has no right button; use a long press")
        for _ in range(clicks):
            self.tap(target, y)
            time.sleep(.08)

    # --- keys -------------------------------------------------------------

    @contextmanager
    def usb_keyboard(self):
        """Plug in a real keyboard: `with t.usb_keyboard() as keys: keys.press("LEFTCTRL", "A")`."""
        keys = Keyboard()
        try:
            yield keys
        finally:
            keys.close()

    @contextmanager
    def usb_mouse(self):
        """Plug in a real mouse: `with t.usb_mouse() as mouse: mouse.move("add-server"); mouse.click()`."""
        mouse = Mouse(self)
        try:
            yield mouse
        finally:
            mouse.close()

    def key(self, *codes):
        """Android key codes, such as `BACK`; several are held together."""
        names = [f"KEYCODE_{code}" for code in codes]
        self.overlay.key("+".join(codes))
        shell("input", *(["keyevent"] if len(names) == 1 else ["keycombination"]), *names)

    def type(self, text, enter=False):
        """Type as a hardware keyboard does. Only ASCII: use `tap_key` for the rest.
        Android types about six letters a second here, so a long line, which is
        only ever setup, goes straight to a terminal instead."""
        if len(text) > 60 and not self.has("server-form"):
            return super().type(text, enter)
        self.overlay.key(text + (" ⏎" if enter else ""))
        parts = []
        for line in text.split("\n"):
            # `input` reads %s as a space, so a real % is sent apart from its s.
            pieces = [piece for part in line.replace("%s", "%\0s").split("\0") for piece in [part[i:i + 10] for i in range(0, len(part), 10)]]  # Android drops keys older than 10 s.
            parts += [["text", piece.replace(" ", "%s")] for piece in pieces] + [["keyevent", "KEYCODE_ENTER"]]
        if not enter:
            parts.pop()
        adb("shell", "; ".join(shlex.join(["input", *part]) for part in parts))

    def keyboard_keys(self):
        """The keys of the on-screen keyboard by their label, in window points."""
        self.geometry()
        shell("uiautomator", "dump", "--windows", "/data/local/tmp/keys.xml", timeout=30, check=False)
        import xml.etree.ElementTree as xml
        found = {}
        for node in xml.fromstring(adb("exec-out", "cat", "/data/local/tmp/keys.xml")).iter("node"):
            if "inputmethod" not in node.get("package", ""):
                continue
            label = node.get("content-desc") or node.get("text")
            x, y, right, bottom = map(int, re.findall(r"-?\d+", node.get("bounds")))
            if label and right > x:
                box = [(x - self.insets[0]) / self.scale, (y - self.insets[1]) / self.scale, (right - x) / self.scale, (bottom - y) / self.scale]
                found[label] = Element([label], box, box)
        return found

    def tap_key(self, label):
        """Tap a key of the on-screen keyboard by its label, such as `a` or `Delete`."""
        keys = self.keyboard_keys()
        found = keys.get(label) or next((e for name, e in keys.items() if name.lower() == label.lower()), None)
        if not found:
            self.need(False, f"The keyboard shows {label} (it has {', '.join(list(keys)[:50])})")
        self.overlay.key(label)
        self.tap(found)
