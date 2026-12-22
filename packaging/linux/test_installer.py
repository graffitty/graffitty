"""Tests for install.sh. Releases come from local fixtures, so nothing is
downloaded. Everything installs into a temporary home."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "install.sh"
ICON_PATHS = [Path(f"icons/hicolor/{size}x{size}/apps/graffitty.png")
              for size in (16, 22, 24, 32, 48, 64, 96, 128, 256, 512)]


def after_cutover(version: str) -> bool:
    """install.sh `before_desktop_cutover` is false: the GPUI app from 0.0.16."""
    return tuple(map(int, version.removeprefix("v").split("."))) >= (0, 0, 16)


def fake_app(machine: int = 62, app_id: bool = True, godot: bool = False) -> bytes:
    """A gft-gui install.sh accepts as the app's identity, never run: a 64-bit
    little-endian ELF header for `machine` (62 x86_64, 183 arm64), the
    com.graffitty.app app ID, and with `godot` a trailing embedded Godot pack."""
    header = b"\x7fELF" + bytes([2, 1, 1]) + bytes(11) + machine.to_bytes(2, "little") + bytes(44)
    return header + (b"\0com.graffitty.app\0" if app_id else b"\0app\0") + (b"pck GDPC" if godot else b"")


def write_release(releases: Path, version: str, gft: Path | None = None, gui: Path | bytes | None = None) -> None:
    """Create a test release directory containing one bundle.

    Use the supplied gft binary if present. Otherwise, create a stub
    that records its arguments. `gui` is a file to copy or the app's bytes;
    by default a shell stub before the cutover and `fake_app()` from it.
    """
    bundle = releases / version / "graffitty"
    (bundle / "tools").mkdir(parents=True)
    if after_cutover(version):
        (bundle / "build.json").write_text(json.dumps({"architecture": "x86_64", "frontend": "gpui"}, indent=2))
    if gft:
        shutil.copy(gft, bundle / "tools/gft")
    else:
        (bundle / "tools/gft").write_text(
            f'#!/bin/sh\necho "{version} $*" >> "$GFT_LOG"\necho "Restarted; 1 terminal(s) kept"\n')
    if isinstance(gui, bytes):
        (bundle / "gft-gui").write_bytes(gui)
    elif gui:
        shutil.copy(gui, bundle / "gft-gui")
    elif after_cutover(version):
        (bundle / "gft-gui").write_bytes(fake_app())
    else:
        (bundle / "gft-gui").write_text("#!/bin/sh\n")
    for name in ("tools/gft", "gft-gui"):
        (bundle / name).chmod(0o755)
    for icon in ICON_PATHS:
        (bundle / icon).parent.mkdir(parents=True)
        (bundle / icon).write_text(f"{version} {icon}")
    (bundle / "install.py").write_text("")
    (bundle / "PLATFORM").write_text("linux-x86_64\n")
    names = ("gft-gui", "tools/gft", "install.py", "PLATFORM", *ICON_PATHS)
    if after_cutover(version):
        (bundle / "gft").symlink_to("tools/gft")
        names += ("gft",)
    (bundle / "SHA256SUMS").write_text(
        "".join(f"{hashlib.sha256((bundle / name).read_bytes()).hexdigest()}  {name}\n" for name in names))
    archive = releases / version / "graffitty-linux-x86_64.tar.gz"
    with tarfile.open(archive, "w:gz", compresslevel=1) as tar:
        tar.add(bundle, arcname="graffitty")
    # One line per archive: checksum, the name install.sh asks for, and where the
    # file is. Here it sits in a folder beside the listing.
    (releases / f"{version}.txt").write_text(
        f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}  {version}/{archive.name}\n")


def write_macos_release(releases: Path, version: str) -> None:
    """Create a test macOS release directory containing one Graffitty.app archive."""
    app = releases / version / "Graffitty.app"
    (app / "Contents/MacOS").mkdir(parents=True)
    (app / "Contents/Resources/graffitty/tools").mkdir(parents=True)
    (app / "Contents/MacOS/Graffitty").write_text("#!/bin/sh\n")
    (app / "Contents/Resources/graffitty/tools/gft").write_text(
        f'#!/bin/sh\necho "{version} $*" >> "$GFT_LOG"\necho "Restarted; 1 terminal(s) kept"\n')
    (app / "Contents/Resources/graffitty/tools/gft-gui").write_text("#!/bin/sh\n")
    for rel in ("Contents/MacOS/Graffitty",
                "Contents/Resources/graffitty/tools/gft",
                "Contents/Resources/graffitty/tools/gft-gui"):
        (app / rel).chmod(0o755)
    archive = releases / version / "graffitty-macos-arm64.tar.gz"
    with tarfile.open(archive, "w:gz", compresslevel=1) as tar:
        tar.add(app, arcname="Graffitty.app")
    (releases / f"{version}.txt").write_text(
        f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}  {version}/{archive.name}\n")


def install_script(entry: str = "arch=x86_64\ninstall_linux") -> str:
    """Returns install.sh changed for testing: it runs `entry` (one platform's
    install function) and skips detection. Releases come from the local
    directory in GRAFFITTY_RELEASES, which the script supports itself."""
    script = SCRIPT.read_text().rsplit('main "$@"', 1)[0]
    return script + "\n" + entry + "\n"


class InstallerTests(unittest.TestCase):
    def test_macos_cutover_checks_both_new_identifiers_before_replacement(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            verifier = root / "codesign"
            verifier.write_text("""#!/bin/sh
printf '%s\n' "$*" >> "$LOG"
case "$*" in
  *app.gft*) test "$BAD" != cli ;;
  *) test "$BAD" != app ;;
esac
""")
            verifier.chmod(0o755)
            log = root / "checks"
            for bad in ("app", "cli", "neither"):
                with self.subTest(bad=bad):
                    log.write_text("")
                    env = dict(os.environ, PATH=f"{root}:/usr/bin:/bin", LOG=str(log), BAD=bad)
                    result = subprocess.run(["sh"], env=env, text=True, input=install_script(
                        'version=v0.0.16\nverify_macos_release "/test folder/Graffitty.app"'))
                    self.assertEqual(result.returncode == 0, bad == "neither")
                    self.assertIn('identifier "com.graffitty.app"', log.read_text())
                    if bad != "app":
                        self.assertIn('identifier "com.graffitty.app.gft"', log.read_text())


    def select(self, glibc=None, musl=False, arch="aarch64"):
        with tempfile.TemporaryDirectory() as directory:
            bin_dir = Path(directory)
            scripts = {
                "getconf": f"echo 'glibc {glibc}'" if glibc else "exit 1",
                "ldd": "echo 'musl libc' >&2; exit 1" if musl else "echo unknown; exit 1",
                "uname": f"echo {arch}",
            }
            for name, text in scripts.items():
                path = bin_dir / name
                path.write_text("#!/bin/sh\n" + text + "\n")
                path.chmod(0o755)
            script = SCRIPT.read_text().rsplit('main "$@"', 1)[0]
            return subprocess.run(["sh"], input=script + '\nlinux_arch\nprintf "%s" "$arch"\n',
                                  text=True, capture_output=True,
                                  env=dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"]))

    def test_glibc_baseline(self):
        result = self.select(glibc="2.35")
        self.assertEqual((result.returncode, result.stdout), (0, "arm64"))

    def test_musl_rejected(self):
        result = self.select(musl=True, arch="x86_64")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("needs glibc 2.35 or newer; this system uses musl", result.stderr)

    def test_old_glibc_rejected(self):
        result = self.select(glibc="2.31")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("2.35 or newer", result.stderr)

    def test_unknown_rejected(self):
        self.assertNotEqual(self.select().returncode, 0)

    def test_installed_bundle_must_match_platform(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ('gft-gui', 'tools/gft', 'install.py', 'SHA256SUMS', *ICON_PATHS):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
                path.chmod(0o755)
            script = SCRIPT.read_text().rsplit('main "$@"', 1)[0]
            (root / "gft").symlink_to("tools/gft")
            script += '\nversion=v0.0.16\narch=arm64\nsha_check() { return 0; }\nbundle_ok "$BUNDLE"\n'
            for marker, expected in [('linux-x86_64', 1), ('linux-arm64-glibc', 1), ('linux-arm64', 0)]:
                (root / 'PLATFORM').write_text(marker + '\n')
                result = subprocess.run(['sh'], input=script, text=True,
                                        env=dict(os.environ, BUNDLE=directory))
                self.assertEqual(result.returncode, expected, marker)
            for target in (None, "gft-gui"):
                (root / "gft").unlink(missing_ok=True)
                if target:
                    (root / "gft").symlink_to(target)
                result = subprocess.run(["sh"], input=script, text=True,
                                        env=dict(os.environ, BUNDLE=directory))
                self.assertNotEqual(result.returncode, 0, target)

    def test_latest_version_and_archive_address_come_from_the_release_listing(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases, elsewhere = home / "releases", home / "elsewhere"
            write_release(releases, "v0.3.0")
            name = "graffitty-linux-x86_64.tar.gz"
            listing = releases / "v0.3.0.txt"
            checksum = listing.read_text().split()[0]
            # The archive is stored somewhere else, under another name, among
            # other platforms' lines; the listing gives its exact address.
            elsewhere.mkdir()
            (releases / "v0.3.0" / name).rename(elsewhere / "linux-build-3.bin")
            listing.write_text(f"{'a' * 64}  graffitty-macos-arm64.tar.gz  https://example.invalid/mac\r\n"
                               f"{checksum}  {name}  {elsewhere}/linux-build-3.bin\r\n")
            (releases / "latest.txt").write_text("v0.3.0\r\n")
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases) + "/", GRAFFITTY_NO_DESKTOP="1",
                       GFT_LOG=str(home / "gft.log"))
            installs = home / ".local/share/graffitty/installs"

            def run(**change):
                return subprocess.run(["sh"], input=install_script(), text=True, capture_output=True,
                                      env=dict(env, **change))

            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(os.readlink(installs / "current"), "0.3.0")
            self.assertFalse((home / ".local/share/icons").exists())
            for change, message in (
                (dict(GRAFFITTY_VERSION="v9.9.9"), "Graffitty v9.9.9 is not listed at"),
                (dict(GRAFFITTY_RELEASES="releases"), "GRAFFITTY_RELEASES must be an https URL or an absolute directory"),
                (dict(GRAFFITTY_RELEASES="http://example.invalid/releases"), "GRAFFITTY_RELEASES must be an https URL"),
            ):
                result = run(**change)
                self.assertNotEqual(result.returncode, 0, change)
                self.assertIn(message, result.stderr)
            # Nothing installs from a listing that lacks this platform, names it
            # twice, points at a missing file, or gives another file's checksum.
            good = f"{checksum}  {name}  {elsewhere}/linux-build-3.bin\n"
            for text, message in (
                (f"{checksum}  graffitty-macos-arm64.tar.gz  {elsewhere}/linux-build-3.bin\n", f"Graffitty v0.3.0 has no {name}"),
                (good + good, f"Graffitty v0.3.0 lists {name} more than once"),
                (f"{checksum}  {name}  {home}/nowhere.bin\n", f"could not download {name} for release v0.3.0"),
                (f"{'b' * 64}  {name}  {elsewhere}/linux-build-3.bin\n", f"checksum mismatch for {name}"),
                (f"{checksum}  {name}  http://example.invalid/linux.bin\n", "which is not an https address"),
            ):
                listing.write_text(text)
                shutil.rmtree(installs, ignore_errors=True)
                result = run()
                self.assertNotEqual(result.returncode, 0, text)
                self.assertIn(message, result.stderr)
                self.assertFalse((installs / "current").exists(), "nothing was installed")

    def test_reinstall_and_skip_republished_tag(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            # A stable pre-cutover release: its gft-gui (the Godot app) needs no
            # app identity, so a running host executable can stand in for it.
            version = "v0.0.15"
            # A native executable keeps its old mapping after the exchange.
            write_release(releases, version, gui=Path(shutil.which("cat")))
            listing = releases / f"{version}.txt"
            archive = releases / version / "graffitty-linux-x86_64.tar.gz"
            current = home / ".local/share/graffitty/installs/current"
            log = home / "gft.log"
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_VERSION=version,
                       GRAFFITTY_NO_DESKTOP="1", GFT_LOG=str(log))

            def install(skip=False, handoff=False):
                change = dict(GRAFFITTY_INSTALL_SKIP_IF_EXISTS=str(int(skip)))
                if handoff:
                    change["GRAFFITTY_HANDOFF"] = "1"
                result = subprocess.run(["sh"], input=install_script(), text=True, capture_output=True,
                                        env=dict(env, **change), timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stderr

            self.assertIn("gft server restart --relaunch", install())
            gui = current / "gft-gui"
            ino = gui.stat().st_ino
            with subprocess.Popen([gui], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as running:
                try:
                    # Even a pristine same-version install must replace the executable.
                    install()
                    self.assertNotEqual(gui.stat().st_ino, ino)
                    output, _ = running.communicate("still running\n", timeout=5)
                    self.assertEqual((running.returncode, output), (0, "still running\n"))
                finally:
                    if running.poll() is None:
                        running.kill()
            (current / "install.py").write_text("local edit")
            install()
            self.assertEqual((current / "install.py").read_text(), "")
            self.assertFalse(log.exists(), "default install leaves running sessions untouched")

            before = gui.stat().st_ino
            archive.unlink()  # A skip can read the listing but cannot fetch the archive.
            skipped = install(skip=True)
            self.assertIn("archive SHA-256 matches", skipped)
            self.assertIn("gft server restart --relaunch", skipped)
            self.assertEqual(gui.stat().st_ino, before)
            self.assertFalse(log.exists())

            # Opting into handoff runs `internal update finish` even on a checksum match.
            handed_off = install(skip=True, handoff=True)
            self.assertIn("archive SHA-256 matches", handed_off)
            self.assertIn("Restarted; 1 terminal(s) kept", handed_off)
            self.assertEqual(gui.stat().st_ino, before)
            self.assertEqual(log.read_text().splitlines(),
                             [f"{version} --version", f"{version} internal update finish"])

            # Publish a changed executable under the original release tag.
            calls = log.read_text()
            shutil.rmtree(releases / version)
            write_release(releases, version)
            republished = install(skip=True)
            self.assertIn("downloading", republished)
            self.assertIn("gft server restart --relaunch", republished)
            self.assertEqual(gui.read_text(), "#!/bin/sh\n")
            receipt = current / ".archive-sha256"
            self.assertEqual(receipt.read_text().strip(), listing.read_text().split()[0])
            self.assertEqual(log.read_text(), calls)
            self.assertIn("Restarted; 1 terminal(s) kept", install(skip=True, handoff=True))
            self.assertIn("internal update finish", log.read_text()[len(calls):])
            receipt.unlink()
            self.assertIn("downloading", install(skip=True))
            self.assertEqual(os.readlink(current), version[1:])
            self.assertEqual(list(current.parent.glob(".staging.*")), [])

    def identity(self, gui: bytes | None, version="v0.0.16", arch="x86_64", link=False, frontend="gpui", built=None):
        """install.sh `verify_linux_release` on a bundle whose gft-gui is `gui`."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "gft-gui"
            if frontend and after_cutover(version):
                (root / "build.json").write_text(json.dumps({"architecture": built or arch, "frontend": frontend}, indent=2))
            if link:
                (root / "tools").mkdir()
                (root / "tools/gft").write_bytes(fake_app())
                app.symlink_to("tools/gft")
            elif gui is not None:
                app.write_bytes(gui)
            script = SCRIPT.read_text().rsplit('main "$@"', 1)[0]
            script += f'\nversion={version}\narch={arch}\nverify_linux_release "$BUNDLE"\n'
            return subprocess.run(["sh"], input=script, text=True, capture_output=True, check=False,
                                  env=dict(os.environ, BUNDLE=directory)).returncode

    def test_from_the_cutover_gft_gui_must_be_the_app_for_this_machine(self):
        self.assertEqual(self.identity(fake_app()), 0)
        self.assertEqual(self.identity(fake_app(183), arch="arm64"), 0)
        for name, gui, options in (
            ("another machine", fake_app(183), {}),
            ("arm64 app on x86_64 listing", fake_app(62), {"arch": "arm64"}),
            ("the Godot regression app", fake_app(godot=True), {}),
            ("no app ID", fake_app(app_id=False), {}),
            ("no build metadata", fake_app(), {"frontend": None}),
            ("wrong frontend", fake_app(), {"frontend": "godot"}),
            ("wrong build architecture", fake_app(), {"built": "arm64"}),
            ("a shell script", b"#!/bin/sh\n# com.graffitty.app\n", {}),
            ("a 32-bit ELF", b"\x7fELF\x01\x01" + fake_app()[6:], {}),
            ("a big-endian ELF", b"\x7fELF\x02\x02" + fake_app()[6:], {}),
            ("a truncated header", fake_app()[:12], {}),
            ("missing", None, {}),
            ("a link to the CLI", None, {"link": True}),
            ("an unknown machine", fake_app(), {"arch": "riscv64"}),
        ):
            with self.subTest(name):
                self.assertNotEqual(self.identity(gui, **options), 0, name)

    def test_before_the_cutover_the_godot_app_needs_no_identity(self):
        for version in ("v0.0.15", "v0.0.9"):
            for gui in (b"#!/bin/sh\n", fake_app(godot=True), fake_app(183)):
                with self.subTest(version=version, gui=gui[:8]):
                    self.assertEqual(self.identity(gui, version=version), 0)

    def test_a_download_with_the_wrong_app_is_refused_and_the_install_is_kept(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            installs = home / ".local/share/graffitty/installs"
            current = installs / "current"
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_NO_DESKTOP="1",
                       GFT_LOG=str(home / "gft.log"))

            def install(version, skip=False):
                return subprocess.run(["sh"], input=install_script(), text=True, capture_output=True, timeout=30,
                                      check=False, env=dict(env, GRAFFITTY_VERSION=version,
                                               GRAFFITTY_INSTALL_SKIP_IF_EXISTS=str(int(skip))))

            write_release(releases, "v0.0.16")
            result = install("v0.0.16")
            self.assertEqual(result.returncode, 0, result.stderr)
            installed = (current / "gft-gui").read_bytes()
            self.assertIn("archive SHA-256 matches", install("v0.0.16", skip=True).stderr)
            # A newer listing (or a republished tag) that carries another app.
            for version, gui in (("v0.0.17", fake_app(godot=True)), ("v0.0.18", fake_app(183)),
                                 ("v0.0.16", b"#!/bin/sh\n")):
                with self.subTest(version=version):
                    shutil.rmtree(releases / version, ignore_errors=True)
                    write_release(releases, version, gui=gui)
                    result = install(version)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("is not the Graffitty app for linux-x86_64 (unexpected gft-gui identity)",
                                  result.stderr)
                    self.assertEqual(os.readlink(current), "0.0.16")
                    self.assertEqual((current / "gft-gui").read_bytes(), installed)
                    self.assertEqual(list(installs.glob(".staging.*")), [])
                    self.assertFalse((installs / version[1:]).exists() and version != "v0.0.16")
            # An explicit pin to the last stable Godot release still installs it.
            write_release(releases, "v0.0.15")
            result = install("v0.0.15")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(os.readlink(current), "0.0.15")

    def test_unpinned_update_keeps_a_build_ahead_of_the_listing_and_a_pin_still_installs(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            data = home / "data"
            installs = data / "graffitty/installs"
            applications = data / "applications"
            log = home / "gft.log"
            for version in ("v0.0.14", "v0.0.15", "v0.0.16", "v0.0.17"):
                write_release(releases, version)
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), XDG_DATA_HOME=str(data), GFT_LOG=str(log))

            def install(requested=None, latest=None, handoff=False):
                """Runs install.sh as `gft self update` does: skip a matching receipt."""
                if latest:
                    (releases / "latest.txt").write_text(latest + "\n")
                change = dict(GRAFFITTY_INSTALL_SKIP_IF_EXISTS="1")
                if requested is not None:
                    change["GRAFFITTY_VERSION"] = requested
                if handoff:
                    change["GRAFFITTY_HANDOFF"] = "1"
                result = subprocess.run(["sh"], input=install_script(), text=True, capture_output=True,
                                        env=dict(env, **change), timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stderr

            def current():
                return os.readlink(installs / "current")

            # Below the cutover an unpinned update still upgrades.
            install("v0.0.14")
            self.assertNotIn("Keeping the installed app", install("latest", latest="v0.0.15"))
            self.assertEqual(current(), "0.0.15")
            gui = home / ".local/bin/gft-gui"
            self.assertTrue(gui.samefile(installs / "current/gft-gui"))
            install("v0.0.16")
            self.assertEqual(current(), "0.0.16")
            self.assertTrue(gui.samefile(installs / "current/tools/gft"))
            gui.unlink()
            self.assertIn("archive SHA-256 matches", install("v0.0.16"))
            self.assertTrue(gui.samefile(installs / "current/tools/gft"))
            self.assertFalse((applications / "Graffitty.desktop").exists())

            # The listing still names the previous frontend. Unpinned runs, with
            # GRAFFITTY_VERSION=latest or unset, keep the newer installed build.
            calls = log.read_text()
            installed = (installs / "current/tools/gft").stat().st_ino
            for requested in ("latest", None, ""):
                with self.subTest(requested=requested):
                    self.assertIn("Graffitty is ahead of the published release v0.0.15. Keeping the installed app.",
                                  install(requested, latest="v0.0.15", handoff=True))
                    self.assertEqual(current(), "0.0.16")
                    self.assertEqual(log.read_text(), calls, "the server was not restarted")
                    self.assertEqual((installs / "current/tools/gft").stat().st_ino, installed)
                    self.assertFalse((applications / "Graffitty.desktop").exists(), "no second launcher")
                    self.assertTrue((applications / "com.graffitty.app.desktop").is_file())

            # A newer listing upgrades as usual.
            self.assertIn("downloading", install("latest", latest="v0.0.17"))
            self.assertEqual(current(), "0.0.17")
            self.assertNotIn("v0.0.17 internal update finish", log.read_text())

            # An explicit pin still installs the earlier release.
            self.assertIn("downloading", install("v0.0.15", latest="v0.0.15", handoff=True))
            self.assertEqual(current(), "0.0.15")
            self.assertIn("v0.0.15 internal update finish", log.read_text())

    def test_upgrade_finishes_with_the_new_version_and_refreshes_desktop_icons(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            script = install_script()
            data = home / "desktop data"
            installs = data / "graffitty/installs"
            cache_tool = home / "gtk-update-icon-cache"
            cache_tool.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$XDG_DATA_HOME/cache-args"\n')
            cache_tool.chmod(0o755)
            log = home / "gft.log"
            first = ["v0.1.0 internal update worlds", "v0.1.0 --version", "v0.1.0 internal update finish"]
            for version, calls in (("v0.1.0", first),
                                   ("v0.2.0", first + ["v0.2.0 internal update worlds", "v0.2.0 --version", "v0.2.0 internal update finish"])):
                write_release(releases, version)
                env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
                env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_VERSION=version,
                           GRAFFITTY_HANDOFF="1", XDG_DATA_HOME=str(data),
                           PATH=str(home) + os.pathsep + os.environ["PATH"], GFT_LOG=str(log))
                result = subprocess.run(["sh"], input=script, text=True, capture_output=True, env=env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(os.readlink(installs / "current"), version[1:])
                for icon in ICON_PATHS:
                    self.assertEqual((data / icon).read_text(), f"{version} {icon}")
                desktop = (data / "applications/com.graffitty.app.desktop").read_text()
                self.assertIn("Icon=graffitty", desktop.splitlines())
                self.assertIn("StartupWMClass=com.graffitty.app", desktop.splitlines())
                previous = data / "applications/Graffitty.desktop"
                self.assertFalse(previous.exists())
                if version == "v0.1.0":
                    previous.write_text(desktop.replace("StartupWMClass=com.graffitty.app", "StartupWMClass=Graffitty"))
                self.assertEqual((data / "cache-args").read_text().splitlines(),
                                 ["--force", "--ignore-theme-index", str(data / "icons/hicolor")])
                (data / "cache-args").unlink()
                # The installed CLI refreshes worlds before checking and resuming sessions.
                self.assertEqual(log.read_text().splitlines(), calls)
                self.assertIn("Restarted; 1 terminal(s) kept", result.stderr)
            self.assertTrue((installs / "0.1.0").is_dir(), "the replaced version stays while it may still run")

    def test_linux_handoff_is_opt_in_including_on_skipped_install(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            write_release(releases, "v0.1.0")
            write_release(releases, "v0.2.0")
            log = home / "gft.log"
            installs = home / ".local/share/graffitty/installs"
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_NO_DESKTOP="1",
                       GFT_LOG=str(log))

            def run(version, skip=False, handoff=None):
                change = dict(GRAFFITTY_VERSION=version, GRAFFITTY_INSTALL_SKIP_IF_EXISTS=str(int(skip)))
                if handoff is not None:
                    change["GRAFFITTY_HANDOFF"] = handoff
                result = subprocess.run(["sh"], input=install_script(), text=True, capture_output=True,
                                        env=dict(env, **change), timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stderr

            # Default install leaves running sessions untouched and prints restart advice.
            installed = run("v0.1.0")
            self.assertIn("gft server restart --relaunch", installed)
            self.assertEqual(os.readlink(installs / "current"), "0.1.0")
            self.assertEqual(log.read_text().splitlines(), ["v0.1.0 internal update worlds"])

            # Skipping with GRAFFITTY_HANDOFF=0 still avoids handoff and prints advice.
            (releases / "v0.1.0/graffitty-linux-x86_64.tar.gz").unlink()
            skipped = run("v0.1.0", skip=True, handoff="0")
            self.assertIn("archive SHA-256 matches", skipped)
            self.assertIn("gft server restart --relaunch", skipped)
            self.assertEqual(log.read_text().splitlines(),
                             ["v0.1.0 internal update worlds", "v0.1.0 internal update worlds"])

            # Skipping with GRAFFITTY_HANDOFF=1 still runs `gft internal update finish`.
            skipped_handoff = run("v0.1.0", skip=True, handoff="1")
            self.assertIn("archive SHA-256 matches", skipped_handoff)
            self.assertIn("Restarted; 1 terminal(s) kept", skipped_handoff)
            self.assertEqual(log.read_text().splitlines(), [
                "v0.1.0 internal update worlds",
                "v0.1.0 internal update worlds",
                "v0.1.0 internal update worlds",
                "v0.1.0 --version",
                "v0.1.0 internal update finish",
            ])

            # Upgrading with GRAFFITTY_HANDOFF=1 installs then runs `gft internal update finish`.
            upgraded = run("v0.2.0", handoff="1")
            self.assertIn("Restarted; 1 terminal(s) kept", upgraded)
            self.assertEqual(os.readlink(installs / "current"), "0.2.0")
            self.assertEqual(log.read_text().splitlines()[-3:],
                             ["v0.2.0 internal update worlds", "v0.2.0 --version", "v0.2.0 internal update finish"])

    def test_update_without_the_variable_keeps_the_custom_link_folder(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            write_release(releases, "v0.1.0")
            write_release(releases, "v0.2.0")
            installs = home / ".local/share/graffitty/installs"
            # A development build in the default folder must stay untouched.
            development = home / ".local/bin/gft"
            development.parent.mkdir(parents=True)
            development.write_text("development build")
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_NO_DESKTOP="1",
                       GFT_LOG=str(home / "gft.log"))

            def install(version, cwd=home, **change):
                return subprocess.run(["sh"], input=install_script(), text=True, capture_output=True, check=False,
                                      cwd=cwd, env=dict(env, GRAFFITTY_VERSION=version, **change), timeout=30)

            self.assertIn("set GRAFFITTY_BIN_DIR to another directory", install("v0.1.0").stderr)
            # A relative folder is recorded as an absolute one.
            result = install("v0.1.0", GRAFFITTY_BIN_DIR="my tools")
            self.assertEqual(result.returncode, 0, result.stderr)
            links = [home / "my tools" / name for name in ("gft", "gft-gui")]

            # The variables `gft self update` passes, from another folder.
            for version in ("v0.1.0", "v0.2.0"):
                with self.subTest(version=version):
                    for link in links:
                        link.unlink()
                    result = install(version, cwd=releases, GRAFFITTY_INSTALL_DIR=str(installs),
                                     GRAFFITTY_INSTALL_SKIP_IF_EXISTS="1", GRAFFITTY_HANDOFF="0")
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(os.readlink(installs / "current"), version[1:])
                    for link in links:
                        self.assertTrue(link.samefile(installs / "current/tools/gft"))
                    self.assertEqual(development.read_text(), "development build")
                    self.assertFalse((home / ".local/bin/gft-gui").exists())

    def test_failed_handoff_reports_failure_and_keeps_installed_files(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            cli = home / "fixture"
            cli.write_text('#!/bin/sh\n[ "$*" != "internal update finish" ] || exit 1\n')
            write_release(releases, "v0.1.0", cli)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_VERSION="v0.1.0",
                       GRAFFITTY_NO_DESKTOP="1", GRAFFITTY_HANDOFF="1")
            result = subprocess.run(["sh"], input=install_script(), text=True, capture_output=True,
                                    env=env, timeout=30)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("gft server restart --relaunch", result.stderr)
            self.assertTrue((home / ".local/share/graffitty/installs/current/tools/gft").is_file())

    def test_failed_handoff_completes_linux_desktop_integration(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            data = home / "desktop data"
            installs = data / "graffitty/installs"
            cache_tool = home / "gtk-update-icon-cache"
            cache_tool.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$XDG_DATA_HOME/cache-args"\n')
            cache_tool.chmod(0o755)
            cli = home / "fixture"
            cli.write_text('#!/bin/sh\n[ "$*" != "internal update finish" ] || exit 1\n')
            write_release(releases, "v0.1.0", cli)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_VERSION="v0.1.0",
                       GRAFFITTY_HANDOFF="1", XDG_DATA_HOME=str(data),
                       PATH=str(home) + os.pathsep + os.environ["PATH"])
            result = subprocess.run(["sh"], input=install_script(), text=True, capture_output=True,
                                    env=env, timeout=30)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("gft server restart --relaunch", result.stderr)
            self.assertEqual(os.readlink(installs / "current"), "0.1.0")
            self.assertTrue((data / "applications/com.graffitty.app.desktop").is_file())
            for icon in ICON_PATHS:
                self.assertEqual((data / icon).read_text(), f"v0.1.0 {icon}")
            self.assertEqual((data / "cache-args").read_text().splitlines(),
                             ["--force", "--ignore-theme-index", str(data / "icons/hicolor")])

    def test_macos_handoff_is_opt_in_including_on_skipped_install(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory).resolve()
            releases = home / "releases"
            apps = home / "Applications"
            apps.mkdir()
            stubs = home / "stubs"
            stubs.mkdir()
            for name, body in (
                ("uname", 'case "${1:-}" in -m) echo arm64 ;; -s) echo Darwin ;; *) echo arm64 ;; esac\n'),
                ("codesign", "exit 0\n"),
                ("xattr", 'case "$1" in -dr) exit 0 ;; -w) printf "%s\\n" "$3" > "$4/.test-xattr-$2" ;; -p) cat "$3/.test-xattr-$2" ;; *) exit 1 ;; esac\n'),
            ):
                stub = stubs / name
                stub.write_text("#!/bin/sh\n" + body)
                stub.chmod(0o755)
            write_macos_release(releases, "v0.1.0")
            write_macos_release(releases, "v0.2.0")
            log = home / "gft.log"
            app = apps / "Graffitty.app"
            gft = app / "Contents/Resources/graffitty/tools/gft"
            env = {key: value for key, value in os.environ.items() if not key.startswith(("XDG_", "GRAFFITTY_"))}
            env.update(HOME=str(home), GRAFFITTY_RELEASES=str(releases), GRAFFITTY_APP_DIR=str(apps),
                       GRAFFITTY_BIN_DIR=str(home / "bin"), GFT_LOG=str(log),
                       PATH=str(stubs) + os.pathsep + os.environ["PATH"])

            def run(version, skip=False, handoff=None):
                change = dict(GRAFFITTY_VERSION=version, GRAFFITTY_INSTALL_SKIP_IF_EXISTS=str(int(skip)))
                if handoff is not None:
                    change["GRAFFITTY_HANDOFF"] = handoff
                result = subprocess.run(["sh"], input=install_script("install_macos"), text=True,
                                        capture_output=True, env=dict(env, **change), timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stderr

            lsregister = Path("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister")
            try:
                installed = run("v0.1.0")
                self.assertIn("gft server restart --relaunch", installed)
                self.assertTrue((home / "bin/gft").is_symlink())
                self.assertEqual(log.read_text().splitlines(), ["v0.1.0 internal update worlds"])
                first_ino = gft.stat().st_ino

                # Later updates run without the variable, as gft self update
                # does. A development build blocks the default folder.
                del env["GRAFFITTY_BIN_DIR"]
                development = home / ".local/bin/gft"
                development.parent.mkdir(parents=True)
                development.write_text("development build")

                (releases / "v0.1.0/graffitty-macos-arm64.tar.gz").unlink()
                skipped = run("v0.1.0", skip=True, handoff="0")
                self.assertIn("archive SHA-256 matches", skipped)
                self.assertIn("gft server restart --relaunch", skipped)
                self.assertEqual(gft.stat().st_ino, first_ino)
                self.assertEqual(log.read_text().splitlines(),
                                 ["v0.1.0 internal update worlds", "v0.1.0 internal update worlds"])

                skipped_handoff = run("v0.1.0", skip=True, handoff="1")
                self.assertIn("archive SHA-256 matches", skipped_handoff)
                self.assertIn("Restarted; 1 terminal(s) kept", skipped_handoff)
                self.assertEqual(gft.stat().st_ino, first_ino)
                self.assertEqual(log.read_text().splitlines(), [
                    "v0.1.0 internal update worlds",
                    "v0.1.0 internal update worlds",
                    "v0.1.0 internal update worlds",
                    "v0.1.0 --version",
                    "v0.1.0 internal update finish",
                ])

                (home / "bin/gft").unlink()
                upgraded = run("v0.2.0", handoff="1")
                self.assertIn("Restarted; 1 terminal(s) kept", upgraded)
                self.assertNotEqual(gft.stat().st_ino, first_ino)
                self.assertTrue((home / "bin/gft").samefile(gft))
                self.assertEqual(development.read_text(), "development build")
                self.assertEqual(log.read_text().splitlines()[-3:],
                                 ["v0.2.0 internal update worlds", "v0.2.0 --version", "v0.2.0 internal update finish"])
            finally:
                if lsregister.exists() and app.exists():
                    subprocess.run([str(lsregister), "-u", str(app)], capture_output=True)
