"""Drive the Graffitty test app in an iOS Simulator that shows no window.

`Simulator` is a `Test` (`tests/gpui/e2e/harness.py`). The Simulator shares the
Mac's files and network, so the app opens its test connection at a path here
and reaches the private server directly. Fingers and keys go straight to the
app; pictures are the Simulator's own, with its status bar."""
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import time

from PIL import Image

from harness import ROOT, Failed, Link, Test

APP = ROOT / "build/gpui-e2e-ios.noindex/Graffitty.app"
BUNDLE = "com.graffitty.client"
ROTATE = Path(__file__).with_name("rotate")
FOLD = Path(__file__).with_name("fold.m")


def simctl(*args, check=True, **kwargs):
    done = subprocess.run(["xcrun", "simctl", *map(str, args)], capture_output=True, **kwargs)
    if check and done.returncode:
        raise RuntimeError(f"simctl {' '.join(map(str, args[:2]))}: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


def find(name, sideways, opened=None):
    """The simulator for this device type, made if there is none. It is kept apart
    from the ones used for work, as each run erases the app's data."""
    # A phone that folds is one device in every pose.
    wanted = f"Graffitty store {name}{' sideways' if sideways and opened is None else ''}"
    listed = json.loads(simctl("list", "--json", "devices", "available"))["devices"]
    for devices in listed.values():
        for device in devices:
            if device["name"] == wanted:
                return device["udid"]
    try:
        return simctl("create", wanted, name).decode().strip()
    except RuntimeError as error:
        raise SystemExit(f"Xcode has no simulator type named {name!r}: see `xcrun simctl list devicetypes` ({error})") from None


class Process:
    """The app, as `Test` expects a process."""
    returncode = None

    def __init__(self, udid, pid):
        self.udid, self.pid = udid, pid

    def poll(self):
        try:
            os.kill(self.pid, 0)
        except ProcessLookupError:
            self.returncode = 1
        return self.returncode

    def terminate(self):
        simctl("terminate", self.udid, BUNDLE, check=False)

    kill = terminate

    def wait(self, seconds=10):
        deadline = time.monotonic() + seconds
        while self.poll() is None and time.monotonic() < deadline:
            time.sleep(.05)


class Simulator(Test):
    listen = "127.0.0.1:0"

    def __init__(self, *args, device, sideways=False, opened=None, **kwargs):
        """`opened` is for a phone that folds: whether it is open."""
        super().__init__(*args, video=False, **kwargs)
        self.device, self.sideways, self.opened, self.udid, self.screen = device, sideways, opened, None, None

    def __enter__(self):
        if not APP.is_dir():
            raise SystemExit("Build the simulator app first: mise run store:build")
        self.udid = find(self.device, self.sideways, self.opened)
        self.prepare()
        simctl("boot", self.udid, check=False)  # It may be on already.
        simctl("bootstatus", self.udid, "-b", timeout=300)
        # A new installation: no servers, passwords or worlds of an earlier run.
        simctl("uninstall", self.udid, BUNDLE, check=False)
        simctl("install", self.udid, APP)
        if self.opened is not None:
            self.fold()
        elif self.sideways:
            self.turn()
        simctl("status_bar", self.udid, "override", "--time", "9:41", "--dataNetwork", "wifi", "--wifiMode", "active", "--wifiBars", 3,
               "--cellularMode", "active", "--cellularBars", 4, "--operatorName", "", "--batteryState", "discharging", "--batteryLevel", 100)
        os.chdir("/tmp")  # The server's first shell starts here, not in the checkout.
        return super().__enter__()

    def prepare(self):
        """The status bar's date follows the Mac's language otherwise, and an iPad
        draws a mark for resizing in the corner of its window."""
        folder = Path.home() / f"Library/Developer/CoreSimulator/Devices/{self.udid}/data/Library/Preferences"
        for name, wanted in ((".GlobalPreferences", {"AppleLocale": "en_US", "AppleLanguages": ["en-US"]}),
                             ("com.apple.springboard", {"SBChamoisWindowingEnabled": False, "SBMedusaMultitaskingEnabled": False})):
            path = folder / f"{name}.plist"
            settings = plistlib.loads(path.read_bytes()) if path.is_file() else {}
            if all(settings.get(key) == value for key, value in wanted.items()):
                continue
            simctl("shutdown", self.udid, check=False)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(plistlib.dumps({**settings, **wanted}))

    def turn(self):
        """Hold the simulator sideways. The test is built outside the sources:
        Xcode writes its project beside them."""
        work = ROOT / f"build/store-screenshots/rotate-{self.udid}"
        shutil.copytree(ROTATE, work, dirs_exist_ok=True)
        done = subprocess.run(["xcodegen", "--quiet"], cwd=work, capture_output=True, text=True)
        if not done.returncode:
            done = subprocess.run(["xcodebuild", "test", "-quiet", "-project", "Rotate.xcodeproj", "-scheme", "Rotate", "-derivedDataPath", "derived",
                                   "-destination", f"id={self.udid}"], cwd=work, capture_output=True, text=True, timeout=400)
        if done.returncode:
            raise RuntimeError(f"The simulator did not turn: {(done.stderr or done.stdout)[-600:]}")

    def shown(self):
        """The screen of a folding phone that is on, as Xcode describes it."""
        done = subprocess.run(["xcrun", "devicectl", "device", "info", "displays", "--device", self.udid, "--json-output", "-"],
                              capture_output=True, check=True, timeout=60)
        displays = json.loads(done.stdout)["result"]["displays"]
        return next((d for d in displays if d.get("active") and d.get("name", "").startswith("LCD")), None)

    def fold(self):
        """Fold or open the phone, and hold it as `sideways` says."""
        tool = ROOT / "build/store-screenshots/fold"
        tool.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(["xcrun", "-sdk", "iphonesimulator", "clang", "-fobjc-arc", "-target", "arm64-apple-ios27.0-simulator",
                        "-framework", "Foundation", "-framework", "IOKit", FOLD, "-o", tool], check=True)

        def until(ready, seconds=8):
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                if (screen := self.shown()) and ready(screen):
                    return screen
                time.sleep(.3)

        for _ in range(4):
            # Half open first: a simulator that has just started ignores a flat hinge.
            for angle in (90, 180 if self.opened else 0):
                simctl("spawn", self.udid, tool, "hinge", angle)
                time.sleep(1)
            if until(lambda screen: bool(screen.get("primary")) != self.opened, 12):
                break
        else:
            raise RuntimeError(f"The phone did not {'open' if self.opened else 'fold'}")
        # The two screens sit a quarter turn apart, so try each way of holding it.
        turned = ("rot90", "rot270") if self.sideways else ("rot0", None)
        for way in ("portrait", "landscape-left", "landscape-right"):
            if self.screen:
                break
            simctl("spawn", self.udid, tool, "orientation", way)
            self.screen = until(lambda screen: screen.get("currentOrientation") in turned)
        if not self.screen:
            raise RuntimeError("The phone did not turn")

    def container(self):
        return Path(simctl("get_app_container", self.udid, BUNDLE, "data").decode().strip())

    def launch(self, *_args):
        self.log = (self.folder / "app.log").open("a")
        config = self.container() / "Library/Application Support/config"
        config.mkdir(parents=True, exist_ok=True)
        (config / "client.toml").write_text('language = "en-US"\n' + self.client)
        self.start_app()
        self.link = self.wait(self._connect, "The app opens its test connection", 60, quiet=True)
        self.wait(lambda: self.has("add-server"), "The server list is drawn", 30, quiet=True)
        time.sleep(1)

    def start_app(self, *_args):
        self.socket.unlink(missing_ok=True)
        out = simctl("launch", f"--stdout={self.log.name}", f"--stderr={self.log.name}", self.udid, BUNDLE,
                     env={**os.environ, "SIMCTL_CHILD_GRAFFITTY_E2E_SOCKET": str(self.socket)})
        self.process = Process(self.udid, int(out.decode().split(":")[-1]))

    def connect(self):
        return Link(self.socket)

    def picture(self):
        path = self.home / "screen.png"
        display = [f"--display={self.screen['displayId']}"] if self.screen else []
        simctl("io", self.udid, "screenshot", "--type=png", *display, path)
        with Image.open(path) as picture:
            return picture.convert("RGBA")

    def capture(self, shrink=1, **_params):
        whole = self.picture()
        return whole.resize((whole.width // shrink, whole.height // shrink)) if shrink > 1 else whole

    def check_guard(self):
        self.blocked = []

    def messages(self):
        return super().messages() if any(w["desktop"] for w in self.windows()) else []

    def bistro(self):
        """Show the Bistro world, installed as `Test.open_bistro` does."""
        app = self.container() / "Library/Application Support/data/worlds"
        app.mkdir(parents=True, exist_ok=True)
        worlds = self.home / "data/graffitty/worlds"
        if not worlds.exists():
            worlds.parent.mkdir(parents=True, exist_ok=True)
            worlds.symlink_to(app)
        self.open_bistro()

    def close(self):
        super().close()
        if self.udid:
            simctl("status_bar", self.udid, "clear", check=False)
