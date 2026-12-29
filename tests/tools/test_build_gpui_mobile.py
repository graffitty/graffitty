import importlib.util
import json
import os
from pathlib import Path
import plistlib
import re
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
spec = importlib.util.spec_from_file_location("build_gpui_mobile", ROOT / "tools/build_gpui_mobile.py")
mobile = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mobile)

ANDROID = "{http://schemas.android.com/apk/res/android}"


class GpuiMobileBuildTests(unittest.TestCase):
    def test_app_binary_compiles_as_cdylib(self):
        args = ["--crate-name", "graffitty_gpui", "--edition=2024", "src/main.rs",
                "--crate-type", "bin", "-C", "extra-filename=-abc", "--out-dir", "/t/deps"]
        new_args, library, expected = mobile.cdylib_build(args)
        self.assertEqual(new_args[new_args.index("--crate-type") + 1], "cdylib")
        self.assertEqual(library, Path("/t/deps/libgraffitty_gpui-abc.so"))
        self.assertEqual(expected, Path("/t/deps/graffitty_gpui-abc"))

    def test_android_wrapper_copies_only_linked_builds(self):
        with tempfile.TemporaryDirectory() as output:
            args = ["wrapper", "rustc", "--crate-name", "graffitty_gpui",
                    "--crate-type", "bin", "--out-dir", output]
            binary = Path(output) / "graffitty_gpui"
            with patch.object(mobile.subprocess, "run") as compiler, \
                    patch.dict(mobile.os.environ, {"CARGO_MAKEFLAGS": ""}):
                compiler.return_value.returncode = 0
                with patch.object(mobile.sys, "argv", [*args, "--emit=dep-info,metadata"]):
                    mobile.rustc_wrapper()
                self.assertFalse(binary.exists())
                (Path(output) / "libgraffitty_gpui.so").write_bytes(b"library")
                with patch.object(mobile.sys, "argv", [*args, "--emit=dep-info,link"]):
                    mobile.rustc_wrapper()
                self.assertEqual(binary.read_bytes(), b"library")

    def test_wrapped_rustc_keeps_only_the_jobserver_pipe(self):
        read, write = os.pipe()
        self.addCleanup(os.close, read)
        self.addCleanup(os.close, write)
        with tempfile.TemporaryDirectory() as output:
            argv = ["wrapper", "rustc", "--crate-name", "graffitty_gpui", "--crate-type", "bin",
                    "--out-dir", output, "--emit=metadata"]
            for makeflags, fds in ((f"-j2 --jobserver-auth={read},{write}", (read, write)),
                                   ("-j2 --jobserver-auth=fifo:/tmp/jobserver", ())):
                with self.subTest(makeflags=makeflags), \
                        patch.object(mobile.subprocess, "run") as compiler, \
                        patch.object(mobile.sys, "argv", argv), \
                        patch.dict(mobile.os.environ, {"CARGO_MAKEFLAGS": makeflags}):
                    compiler.return_value.returncode = 0
                    mobile.rustc_wrapper()
                    self.assertEqual(compiler.call_args.kwargs["pass_fds"], fds)

    def test_jobserver_fds_accepts_only_open_pipes(self):
        read, write = os.pipe()
        self.addCleanup(os.close, read)
        self.addCleanup(os.close, write)
        closed_read, closed_write = os.pipe()
        os.close(closed_read)
        os.close(closed_write)
        with tempfile.TemporaryFile() as file:
            regular = file.fileno()
            cases = {
                f"-j2 --jobserver-auth={read},{write}": (read, write),
                f"-j2 --jobserver-fds={read},{write}": (read, write),
                # make passes both spellings; the last one wins.
                f"--jobserver-fds=99,98 --jobserver-auth={read},{write}": (read, write),
                f"--jobserver-auth={read},{write} --jobserver-auth=fifo:/tmp/js": (),
                "-j2 --jobserver-auth=fifo:/tmp/jobserver": (),
                f"--jobserver-auth={closed_read},{closed_write}": (),
                f"--jobserver-auth={read},{regular}": (),
                f"--jobserver-auth={read}": (),
                f"--jobserver-auth={read},{write},{read}": (),
                f"--jobserver-auth=-1,{write}": (),
                "--jobserver-auth=": (),
                "-j2": (),
                "": (),
            }
            for makeflags, fds in cases.items():
                with self.subTest(makeflags=makeflags):
                    self.assertEqual(mobile.jobserver_fds(makeflags), fds)

    def test_world_build_separates_mac_host_tools_from_ios_vm(self):
        xcode = dict(SDKROOT="iphoneos", CC="clang", CFLAGS="-arch arm64", LDFLAGS="-framework UIKit")
        with patch.dict(os.environ, xcode, CFLAGS_aarch64_apple_ios="-O2"), patch.object(
            mobile, "rustup_rustc", return_value="rustc"
        ):
            env = mobile.ios_build_env()
            self.assertEqual(env["TARGET_SYS"], "iOS")
            self.assertIn("-u IPHONEOS_DEPLOYMENT_TARGET xcrun --sdk macosx clang", env["HOST_CC"])
            self.assertEqual(env["CFLAGS_aarch64_apple_ios"], "-O2")
            self.assertEqual(env["IPHONEOS_DEPLOYMENT_TARGET"], mobile.MIN_IOS)
            for key, value in xcode.items():
                self.assertNotIn(key, env)

    def test_release_hides_the_home_folder_and_keeps_other_flags(self):
        env = mobile.release_environment(
            {"RUSTFLAGS": "-C debuginfo=0", "CFLAGS_aarch64_apple_ios": "-O2", "OTHER": "1"}, "aarch64-apple-ios")
        self.assertNotIn("RUSTFLAGS", env)
        self.assertEqual(env["OTHER"], "1")
        self.assertEqual(env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f"),
                         ["-C", "debuginfo=0", f"--remap-path-prefix={Path.home()}=~"])
        self.assertEqual(env["CFLAGS_aarch64_apple_ios"], f"-O2 -ffile-prefix-map={Path.home()}=~")
        self.assertEqual(env["CXXFLAGS_aarch64_apple_ios"], f"-ffile-prefix-map={Path.home()}=~")

    def test_device_build_is_unchanged(self):
        self.assertEqual(
            mobile.ios_cargo("cargo", "aarch64-apple-ios", True, []),
            ["cargo", "build", "-p", "graffitty-gpui", "--target", "aarch64-apple-ios", "--release", "--features", "world-preview"],
        )

    def test_simulator_build_links_entitlements_into_the_app_binary(self):
        args = mobile.simulator_link_args(Path("/t/e.xcent"), Path("/t/e.xcent.der"))
        self.assertEqual(args, [
            "-C", "link-arg=-Wl,-sectcreate,__TEXT,__entitlements,/t/e.xcent",
            "-C", "link-arg=-Wl,-sectcreate,__TEXT,__ents_der,/t/e.xcent.der",
        ])
        command = mobile.ios_cargo("cargo", "aarch64-apple-ios-sim", False, args)
        # Only the app binary takes them; dependencies keep their fingerprints.
        self.assertEqual(command[:7], ["cargo", "rustc", "-p", "graffitty-gpui", "--bin", "graffitty-gpui", "--target"])
        self.assertNotIn("--release", command)
        self.assertEqual(command[command.index("--") + 1:], args)

    def test_simulator_entitlements_match_xcode_and_stay_put(self):
        def derq(*args, **_):
            if args[0] == "derq":
                output = Path(args[args.index("-o") + 1])
                output.write_bytes(b"der:" + Path(args[args.index("-i") + 1]).read_bytes())
        with tempfile.TemporaryDirectory() as folder, \
                patch.object(mobile, "run", side_effect=derq) as run:
            folder = Path(folder) / "aarch64-apple-ios-sim/entitlements"
            xcent, der = mobile.simulator_entitlements(folder, {})
            self.assertEqual(plistlib.loads(xcent.read_bytes()),
                             {"application-identifier": "SIMLOCAL00.com.graffitty.client"})
            self.assertEqual(der.read_bytes(), b"der:" + xcent.read_bytes())
            self.assertEqual(der.name, xcent.name + ".der")
            [call] = run.call_args_list
            self.assertEqual(call.args[:4], ("derq", "query", "-f", "xml"))
            self.assertIn("--raw", call.args)
            # Unchanged entitlements: same paths, no rewrite, so no forced relink.
            mtime = xcent.stat().st_mtime_ns
            self.assertEqual(mobile.simulator_entitlements(folder, {}), (xcent, der))
            self.assertEqual(run.call_count, 1)
            self.assertEqual(xcent.stat().st_mtime_ns, mtime)
            self.assertEqual(sorted(p.name for p in folder.iterdir()), sorted([xcent.name, der.name]))
            # Changed entitlements get new paths, which relinks the app.
            with patch.object(mobile, "BUNDLE_ID", "com.graffitty.other"):
                other, _ = mobile.simulator_entitlements(folder, {})
            self.assertNotEqual(other, xcent)
            # A half-written DER is regenerated.
            der.unlink()
            self.assertEqual(mobile.simulator_entitlements(folder, {}), (xcent, der))
            self.assertTrue(der.is_file())

    def test_simulator_entitlements_reject_comma_paths(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(mobile, "run"):
            with self.assertRaisesRegex(ValueError, "comma"):
                mobile.simulator_entitlements(Path(folder) / "a,b", {})

    def test_scripted_world_is_built_in_and_stays_out_of_simulator_link_args(self):
        self.assertEqual(mobile.cargo_options(False), ["--features", "world-preview"])
        flags = ["--release", "--features", "world-preview"]
        self.assertEqual(mobile.cargo_options(True), flags)
        device = mobile.ios_cargo("cargo", "aarch64-apple-ios", True, [])
        self.assertEqual(device[-3:], flags)
        simulator = mobile.ios_cargo("cargo", "aarch64-apple-ios-sim", True, ["-C", "link-arg=test"])
        self.assertEqual(simulator[-6:], [*flags, "--", "-C", "link-arg=test"])

    def test_no_package_bundles_worlds(self):
        # Worlds, Bistro included, are only downloaded at run time.
        source = (ROOT / "tools/build_gpui_mobile.py").read_text()
        for obsolete in ("--world-preview", "GRAFFITTY_WORLD_ASSETS", "assets/worlds", "bistro"):
            self.assertNotIn(obsolete, source)
        self.assertFalse(hasattr(mobile, "world_preview_assets"))
        self.assertFalse(hasattr(mobile, "ios_world_assets"))

    def test_ios_rebuild_drops_stale_bundled_worlds_before_signing(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            target_root = base / "target"
            app_dir = base / "ios-simulator.noindex/Graffitty.app"
            device_app_dir = base / "ios-device.noindex/Graffitty.app"
            for app in (app_dir, device_app_dir):
                stale = app / "worlds/bistro/bistro.mesh"
                stale.parent.mkdir(parents=True)
                stale.write_bytes(b"GFT1")
            signed_worlds = []

            def fake_run(*args, **kwargs):
                if args[0] == "cargo":
                    target = args[args.index("--target") + 1]
                    profile = "release" if "--release" in args else "debug"
                    binary = target_root / target / profile / "graffitty-gpui"
                    binary.parent.mkdir(parents=True, exist_ok=True)
                    binary.write_bytes(b"macho")
                    self.assertIn("world-preview", args)
                elif args[0] == "codesign":
                    signed_worlds.append((Path(args[-1]) / "worlds").exists())

            with patch.object(mobile, "run", side_effect=fake_run), \
                    patch.object(mobile, "rustup_cargo", return_value="cargo"), \
                    patch.object(mobile, "rustup_rustc", return_value="rustc"), \
                    patch.object(mobile, "simulator_entitlements", return_value=(base / "a.xcent", base / "a.der")), \
                    patch.object(mobile, "localize_permissions"), \
                    patch.object(mobile, "ios_artwork"), \
                    patch.object(mobile, "target_dir", return_value=target_root), \
                    patch.object(mobile, "ios_app", side_effect=lambda dev, e2e=False: device_app_dir if dev else app_dir):
                mobile.ios(SimpleNamespace(e2e=False, device=False, release=False))
                self.assertEqual(signed_worlds, [False])
                self.assertFalse((app_dir / "worlds").exists())
                # Device builds stay unsigned and equally free of worlds.
                mobile.ios(SimpleNamespace(e2e=False, device=True, release=True))
                self.assertFalse((device_app_dir / "worlds").exists())
                privacy = plistlib.loads((device_app_dir / "PrivacyInfo.xcprivacy").read_bytes())
                reasons = {item["NSPrivacyAccessedAPIType"]: item["NSPrivacyAccessedAPITypeReasons"]
                           for item in privacy["NSPrivacyAccessedAPITypes"]}
                self.assertIn("E174.1", reasons["NSPrivacyAccessedAPICategoryDiskSpace"])
                self.assertEqual(signed_worlds, [False])

    def test_relative_cargo_target_dir_is_under_the_repo(self):
        with patch.dict(mobile.os.environ, {"CARGO_TARGET_DIR": "out/cargo"}):
            self.assertEqual(mobile.target_dir(), mobile.ROOT / "out/cargo")
        with patch.dict(mobile.os.environ, {"CARGO_TARGET_DIR": "/abs/cargo"}):
            self.assertEqual(mobile.target_dir(), Path("/abs/cargo"))

    def test_other_crates_pass_through(self):
        self.assertIsNone(mobile.cdylib_build(["-vV"]))
        self.assertIsNone(mobile.cdylib_build(["--crate-name", "gpui", "--crate-type", "lib"]))
        self.assertIsNone(mobile.cdylib_build(["--crate-name", "graffitty_gpui", "--crate-type", "lib"]))

    def test_android_installs_as_client_with_its_own_clipboard_authority(self):
        for release in (True, False):
            with self.subTest(release=release):
                root = ET.fromstring(mobile.android_manifest(release))
                self.assertEqual(root.get("package"), "com.graffitty.client")
                provider = root.find("application/provider")
                self.assertEqual(provider.get(f"{ANDROID}authorities"), "com.graffitty.client.clipboard")
                self.assertEqual(provider.get(f"{ANDROID}exported"), "false")

    def test_android_play_target_keeps_the_minimum_device_api(self):
        self.assertGreaterEqual(mobile.ANDROID_TARGET_SDK, 36)
        self.assertEqual(mobile.ANDROID_API, 28)

    def test_android_manifest_loads_the_app_library(self):
        root = ET.fromstring(
            mobile.android_manifest(release=True)
        )
        application = root.find("application")
        self.assertEqual(application.get(f"{ANDROID}label"), "Graffitty")
        debug_app = ET.fromstring(mobile.android_manifest(release=False)).find("application")
        self.assertEqual(debug_app.get(f"{ANDROID}label"), "Graffitty (Debug)")
        # GraffittyActivity (NativeActivity plus the composing editor) is in classes.dex.
        self.assertEqual(application.get(f"{ANDROID}hasCode"), "true")
        self.assertEqual(application.get(f"{ANDROID}debuggable"), "false")
        # Saved servers and remembered state stay off Auto Backup.
        self.assertEqual(application.get(f"{ANDROID}allowBackup"), "false")
        activity = application.find("activity")
        self.assertEqual(activity.get(f"{ANDROID}name"), "com.graffitty.gpui.GraffittyActivity")
        self.assertEqual(activity.get(f"{ANDROID}windowSoftInputMode"), "adjustResize")
        meta = activity.find("meta-data")
        self.assertEqual(meta.get(f"{ANDROID}value"), "graffitty_gpui")

    def test_android_world_import_uses_a_private_document_picker(self):
        for release in (True, False):
            manifest = ET.fromstring(mobile.android_manifest(release))
            picker = next(a for a in manifest.findall("application/activity")
                          if a.get(f"{ANDROID}name") == "dev.gpui.mobile.GpuiPathPicker")
            self.assertEqual(picker.get(f"{ANDROID}exported"), "false")
            permissions = {p.get(f"{ANDROID}name") for p in manifest.findall("uses-permission")}
            self.assertNotIn("android.permission.MANAGE_EXTERNAL_STORAGE", permissions)
            self.assertNotIn("android.permission.READ_EXTERNAL_STORAGE", permissions)

    def test_android_build_code_can_advance_within_one_version(self):
        with patch.dict(mobile.os.environ, {"GRAFFITTY_BUILD_VERSION": "0.0.16"}, clear=True):
            default = ET.fromstring(mobile.android_manifest(release=False))
            self.assertEqual(default.get(f"{ANDROID}versionCode"), "1")
            for code in ("2", "3"):
                with patch.dict(mobile.os.environ, GRAFFITTY_ANDROID_VERSION_CODE=code):
                    manifest = ET.fromstring(mobile.android_manifest(release=True))
                    self.assertEqual(manifest.get(f"{ANDROID}versionName"), "0.0.16")
                    self.assertEqual(manifest.get(f"{ANDROID}versionCode"), code)

    def test_android_rejects_invalid_build_codes(self):
        for code in ("", "0", "-1", "2.5", "2147483648"):
            with self.subTest(code=code), patch.dict(mobile.os.environ, GRAFFITTY_ANDROID_VERSION_CODE=code):
                with self.assertRaisesRegex(ValueError, "GRAFFITTY_ANDROID_VERSION_CODE"):
                    mobile.android_manifest(release=False)

    def test_ios_apps_stay_out_of_spotlight(self):
        for device, folder in ((True, "ios-device.noindex"), (False, "ios-simulator.noindex")):
            app = mobile.ios_app(device)
            self.assertEqual(app, mobile.OUT / folder / "Graffitty.app")
            self.assertTrue(any(part.endswith(".noindex") for part in app.parts))

    def test_all_gpui_builds_use_the_main_graffitty_identity(self):
        for platform in ("iPhoneOS", "iPhoneSimulator"):
            for release in (True, False):
                with self.subTest(platform=platform, release=release):
                    plist = plistlib.loads(mobile.info_plist(platform, release=release).encode())
                    name = "Graffitty"
                    self.assertEqual(plist["CFBundleIdentifier"], "com.graffitty.client")
                    self.assertEqual(plist["CFBundleName"], name)
                    self.assertEqual(plist["CFBundleDisplayName"], name)

    def test_ios_plist_targets_ios_16(self):
        plist = plistlib.loads(mobile.info_plist("iPhoneSimulator").encode())
        self.assertEqual(plist["MinimumOSVersion"], "16.0")
        self.assertEqual(plist["CFBundleExecutable"], "Graffitty")
        self.assertTrue(plist["NSLocalNetworkUsageDescription"])
        self.assertTrue(plist["NSMicrophoneUsageDescription"])

    def test_ios_plist_enables_promotion_frame_rates(self):
        for platform in ("iPhoneSimulator", "iPhoneOS"):
            with self.subTest(platform=platform):
                plist = plistlib.loads(mobile.info_plist(platform).encode())
                self.assertIs(plist.get("CADisableMinimumFrameDurationOnPhone"), True)

    def test_ios_plist_declares_single_window_scene(self):
        for platform in ("iPhoneSimulator", "iPhoneOS"):
            with self.subTest(platform=platform):
                plist = plistlib.loads(mobile.info_plist(platform).encode())
                manifest = plist["UIApplicationSceneManifest"]
                self.assertIs(manifest["UIApplicationSupportsMultipleScenes"], False)
                roles = manifest["UISceneConfigurations"]
                self.assertEqual(list(roles), ["UIWindowSceneSessionRoleApplication"])
                [config] = roles["UIWindowSceneSessionRoleApplication"]
                self.assertEqual(config["UISceneClassName"], "UIWindowScene")
                self.assertEqual(config["UISceneDelegateClassName"], "GraffittySceneDelegate")
                self.assertNotIn("UISceneStoryboardFile", config)

    def test_ios_host_uses_scene_life_cycle(self):
        source = (mobile.ROOT / "frontends/gpui/src/mobile/ios_application.m").read_text()
        self.assertIn(
            f"@interface {mobile.IOS_SCENE_DELEGATE} : UIResponder <UIWindowSceneDelegate>", source
        )
        self.assertIn("gpui_ios_scene_will_connect((__bridge void *)scene)", source)
        for event in (
            "sceneWillEnterForeground", "sceneDidBecomeActive",
            "sceneWillResignActive", "sceneDidEnterBackground", "sceneDidDisconnect",
        ):
            self.assertEqual(source.count(f"- (void){event}:"), 1, event)
        # UIKit sends these to the scene delegate; app-delegate copies would be dead or duplicate.
        for legacy in (
            "applicationWillEnterForeground", "applicationDidBecomeActive",
            "applicationWillResignActive", "applicationDidEnterBackground",
            "gpui_ios_did_finish_launching", "keyWindow", "mainScreen", "connectedScenes",
        ):
            self.assertNotIn(legacy, source)

    def test_ios_scene_releases_scenery_only_after_suspending_surfaces(self):
        source = (mobile.ROOT / "fork/gpui-mobile/src/ios/ffi.rs").read_text()

        def callback(name):
            return source.split(f"fn gpui_ios_{name}(", 1)[1].split("\n}", 1)[0]

        self.assertNotIn("enter_background();", callback("will_resign_active"))
        for event in ("did_enter_background", "scene_did_disconnect"):
            body = callback(event)
            self.assertLess(body.index("suspend_surface()"), body.index("enter_background();"))
        for event in ("will_enter_foreground", "did_become_active"):
            body = callback(event)
            self.assertLess(body.index("BACKGROUNDED.store(false"), body.index("resume_surface()"))

    def test_ios_restored_window_scene_uses_one_gpui_connection(self):
        source = (mobile.ROOT / "frontends/gpui/src/mobile/ios_application.m").read_text()
        self.assertIn("name:UISceneWillConnectNotification", source)
        self.assertIn("UIWindowSceneSessionRoleApplication", source)
        self.assertIn("[scene.delegate isKindOfClass:GraffittySceneDelegate.class]", source)
        self.assertIn("scene.delegate = delegate;", source)
        self.assertIn("[delegate connectWindowScene:", source)
        self.assertIn("[self connectWindowScene:", source)
        self.assertEqual(source.count("gpui_ios_scene_will_connect((__bridge void *)scene)"), 1)
        self.assertIn("if (self.displayLink) return;", source)

    def test_ios_plist_uses_dark_interface_and_light_status_bar(self):
        for platform in ("iPhoneSimulator", "iPhoneOS"):
            with self.subTest(platform=platform):
                plist = plistlib.loads(mobile.info_plist(platform).encode())
                self.assertIs(plist.get("UIStatusBarHidden"), False)
                self.assertEqual(plist.get("UIStatusBarStyle"), "UIStatusBarStyleLightContent")
                self.assertEqual(plist.get("UIUserInterfaceStyle"), "Dark")

    def test_ios_upload_build_can_advance_within_one_version(self):
        with patch.dict(mobile.os.environ, GRAFFITTY_BUILD_VERSION="0.0.16", GRAFFITTY_IOS_BUILD_NUMBER="2"):
            plist = plistlib.loads(mobile.info_plist("iPhoneOS").encode())
        self.assertEqual(plist["CFBundleShortVersionString"], "0.0.16")
        self.assertEqual(plist["CFBundleVersion"], "2")

    def test_permission_prompts_are_localized(self):
        with tempfile.TemporaryDirectory() as name:
            app = Path(name)
            mobile.localize_permissions(app)
            locales = sorted(p.name for p in app.glob("*.lproj"))
            self.assertGreaterEqual(len(locales), 11)
            for locale in locales:
                text = (app / locale / "InfoPlist.strings").read_text()
                self.assertIn("NSLocalNetworkUsageDescription", text)


HOME_RS = ROOT / "frontends/gpui/src/servers/home.rs"
MOBILE_RS = ROOT / "frontends/gpui/src/mobile.rs"
ACTIVITY = ROOT / "frontends/gpui/android/src/com/graffitty/gpui/GraffittyActivity.java"


def ios_artwork_inputs():
    """Runs `ios_artwork` with Xcode's tools stubbed; returns the asset catalog
    (imageset name -> PNG bytes) and the storyboard handed to ibtool."""
    seen = {}

    def xcode(*args, **_):
        if "actool" in args:
            catalog = Path(args[2])
            seen["sets"] = {
                folder.name.removesuffix(".imageset"): (folder / "icon.png").read_bytes()
                for folder in catalog.iterdir() if folder.suffix == ".imageset"
            }
            partial = Path(args[args.index("--output-partial-info-plist") + 1])
            partial.write_bytes(plistlib.dumps({}))
        if "ibtool" in args:
            seen["storyboard"] = Path(args[args.index("--compile") + 2]).read_text()

    with tempfile.TemporaryDirectory() as folder, patch.object(mobile, "run", side_effect=xcode):
        app = Path(folder) / "Graffitty.app"
        app.mkdir()
        (app / "Info.plist").write_bytes(plistlib.dumps({}))
        mobile.ios_artwork(app, False, {})
    return seen["sets"], seen["storyboard"]


def android_launch_resources():
    """Runs `android_resources` with aapt2 stubbed; returns {relative path: bytes}."""
    with tempfile.TemporaryDirectory() as folder, patch.object(mobile, "run"):
        stage = Path(folder)
        mobile.android_resources(stage, Path("/sdk/build-tools"))
        res = stage / "res"
        return {str(p.relative_to(res)): p.read_bytes() for p in res.rglob("*") if p.is_file()}


class PermissionPromptTests(unittest.TestCase):
    def setUp(self):
        self.catalog = json.loads((ROOT / "crates/client-core/localization.json").read_text(encoding="utf-8"))

    def test_purpose_strings_are_catalog_messages_with_translations(self):
        for key in (mobile.LOCAL_NETWORK_MESSAGE, mobile.MICROPHONE_MESSAGE):
            messages = self.catalog["messages"][key]
            # The English source is the catalog key, so Info.plist cannot drift from it.
            self.assertEqual(messages["en-US"], key)
            self.assertGreater(len(key.split()), 8)  # a purpose, not a UI label
            self.assertEqual(set(messages), set(self.catalog["locales"]))
            for locale in self.catalog["locales"]:
                if locale != "en-US":
                    self.assertNotEqual(messages[locale], key, locale)

    def test_audio_errors_have_catalog_translations(self):
        # Static dictation errors from the iOS/device capture adapters.
        errors = {
            "crates/dictation-audio/src/ios.rs": [
                "Allow microphone access, then tap Record again.",
                "Microphone permission was not answered. Tap Record again.",
                "Microphone is already active",
                "Microphone was interrupted by a call or another app. Recording stopped. Review the transcript.",
                "The microphone is in use by a call or another app. Try again when it is free.",
                "Could not start the microphone audio session.",
            ],
            "crates/dictation-audio/src/device.rs": ["Microphone capture stopped unexpectedly"],
        }
        for path, messages in errors.items():
            source = (ROOT / path).read_text(encoding="utf-8")
            for message in messages:
                self.assertIn(f'"{message}"', source, f"{path} no longer emits this; update the catalog")
                self.assertEqual(set(self.catalog["messages"][message]), set(self.catalog["locales"]), message)
                for locale in self.catalog["locales"]:
                    if locale != "en-US":
                        self.assertNotEqual(self.catalog["messages"][message][locale], message, (locale, message))


class MobileLaunchScreenTests(unittest.TestCase):
    """The native screens own the complete artwork through the first GPUI frame."""

    def test_ios_launch_storyboard_names_packaged_images(self):
        sets, storyboard = ios_artwork_inputs()
        # An unreplaced placeholder compiles, but UIKit then draws no logo
        # until GPUI's own cover loads.
        self.assertNotIn("@SPLASH_IMAGE@", storyboard)
        self.assertNotIn("@LOGO@", storyboard)
        root = ET.fromstring(storyboard)
        views = {view.get("image") for view in root.iter("imageView")}
        declared = {image.get("name") for image in root.iter("image")}
        self.assertEqual(views, {"LaunchWall", "SplashImage"})
        self.assertEqual(declared, views)
        self.assertLessEqual(views, set(sets))

    def test_launch_artwork_is_the_same_files_everywhere(self):
        wall = mobile.BRANDING / "graffitty-icon-android-background.png"
        logo = mobile.BRANDING / "graffitty-icon-android-foreground.png"
        self.assertNotIn("struct Branding", MOBILE_RS.read_text())
        # iOS launch screen.
        sets, _ = ios_artwork_inputs()
        self.assertEqual(sets["LaunchWall"], wall.read_bytes())
        self.assertEqual(sets["SplashImage"], logo.read_bytes())
        # Android launch theme.
        res = android_launch_resources()
        self.assertEqual(res["mipmap/icon_background.png"], wall.read_bytes())
        self.assertEqual(res["mipmap/icon_foreground.png"], logo.read_bytes())

    def test_launcher_background_is_the_home_color_and_the_foreground_the_picture(self):
        icon = ET.fromstring(android_launch_resources()["mipmap-anydpi-v26/icon.xml"])
        layers = icon.findall("foreground/layer-list/item/bitmap")
        self.assertEqual([layer.get(f"{ANDROID}src") for layer in layers],
                         ["@mipmap/icon_background", "@mipmap/icon_foreground"])
        self.assertTrue(all(layer.get(f"{ANDROID}gravity") == "fill" for layer in layers))
        # Samsung's launcher stretches the background alone to the window on resume.
        self.assertEqual([child.tag for child in icon.find("background")], ["color"])
        self.assertEqual(icon.find("background/color").get(f"{ANDROID}color"), "#101720")
        self.assertEqual(icon.find("monochrome").get(f"{ANDROID}drawable"), "@mipmap/icon_monochrome")

    def test_native_launch_geometry_matches_on_both_platforms(self):
        self.assertEqual(mobile.LAUNCH_LOGO_POINTS, 288)
        _, storyboard = ios_artwork_inputs()
        root = ET.fromstring(storyboard)
        view = root.find(".//viewController/view")
        views = {v.get("image"): v for v in root.iter("imageView")}
        wall, logo = views["LaunchWall"], views["SplashImage"]
        self.assertEqual((wall.get("contentMode"), wall.get("clipsSubviews")), ("scaleAspectFill", "YES"))
        self.assertEqual(logo.get("contentMode"), "scaleAspectFit")
        sizes = {c.get("firstAttribute"): float(c.get("constant")) for c in logo.iter("constraint")}
        self.assertEqual(sizes, {"width": 288, "height": 288})
        pins = {(c.get("firstItem"), c.get("firstAttribute"), c.get("secondItem"), c.get("secondAttribute"))
                for c in view.find("constraints")}
        root_id, wall_id, logo_id = view.get("id"), wall.get("id"), logo.get("id")
        for edge in ("top", "bottom", "leading", "trailing"):
            self.assertIn((wall_id, edge, root_id, edge), pins)
        for axis in ("centerX", "centerY"):
            self.assertIn((logo_id, axis, root_id, axis), pins)
        # Same background behind the artwork while it loads.
        color = view.find("color[@key='backgroundColor']")
        storyboard_rgb = tuple(round(float(color.get(c)) * 255) for c in ("red", "green", "blue"))
        for got, want in zip(storyboard_rgb, (5, 5, 8)):
            self.assertLessEqual(abs(got - want), 1, (storyboard_rgb, (5, 5, 8)))

        res = android_launch_resources()
        layers = ET.fromstring(res["drawable/graffitty_launch.xml"]).findall("item")
        self.assertEqual(len(layers), 2)
        wall_item, logo_item = layers
        self.assertEqual(wall_item.find("bitmap").get(f"{ANDROID}src"), "@mipmap/icon_background")
        self.assertEqual(wall_item.find("bitmap").get(f"{ANDROID}gravity"), "fill")
        self.assertEqual(logo_item.get(f"{ANDROID}width"), "288dp")
        self.assertEqual(logo_item.get(f"{ANDROID}height"), "288dp")
        self.assertEqual(logo_item.get(f"{ANDROID}gravity"), "center")
        self.assertEqual(logo_item.find("bitmap").get(f"{ANDROID}src"), "@mipmap/icon_foreground")

    def test_android_launch_theme_hands_over_to_gpui_cover(self):
        res = android_launch_resources()
        manifest = ET.fromstring(mobile.android_manifest(release=False))
        self.assertEqual(manifest.find("application").get(f"{ANDROID}theme"), "@style/GraffittyLaunch")

        def items(folder):
            [style] = ET.fromstring(res[f"{folder}/styles.xml"]).findall("style")
            self.assertEqual(style.get("name"), "GraffittyLaunch")
            return {item.get("name"): item.text for item in style.findall("item")}

        # There must be no separate window artwork behind the fading bitmap.
        expected = {"android:windowBackground": "#101720", "android:windowDisablePreview": "true"}
        self.assertEqual(items("values"), expected)
        self.assertEqual(items("values-v31"), {**expected, "android:windowIsTranslucent": "true"})
        activity = ACTIVITY.read_text()
        self.assertIn("else showLaunchArtwork();", activity)
        self.assertIn("if (Build.VERSION.SDK_INT >= 31) setTranslucent(false);", activity)

    def test_android_launch_publishes_one_composited_bitmap_per_size(self):
        self.assertNotIn("layout/graffitty_launch.xml", android_launch_resources())
        activity = ACTIVITY.read_text()
        body = activity.split("private void showLaunchArtwork()", 1)[1].split("private void showHome()", 1)[0]
        self.assertIn('getIdentifier("graffitty_launch", "drawable", getPackageName())', body)
        self.assertEqual(body.count("new ImageView("), 1)
        self.assertIn("onSizeChanged(int w, int h", body)
        self.assertIn("Bitmap.createBitmap(w, h", body)
        self.assertLess(body.index("artwork.setBounds(left, top, left + side, top + side)"), body.index("artwork.draw(new Canvas(frame))"))
        self.assertLess(body.index("artwork.draw(new Canvas(frame))"), body.index("setImageBitmap(frame)"))
        # A square around the screen: no direction is squashed.
        self.assertIn("int side = Math.max(w, h);", body)
        # NativeActivity draws into the decor surface itself. A normal child
        # gets layout callbacks but may never receive onDraw.
        self.assertNotIn("decor.addView(", body)
        self.assertIn("TYPE_APPLICATION_PANEL", body)
        self.assertIn("params.token = decor.getWindowToken()", body)
        self.assertIn("getWindowManager().addView(cover, params)", body)
        self.assertIn("launchOverlay.setAlpha(opacity)", body)
        self.assertIn("removeView(launchOverlay)", body)
        self.assertIn("launchOverlay = null;", body)

    def test_stopping_before_frame_one_retires_android_launch_artwork(self):
        activity = ACTIVITY.read_text()
        stop = activity.split("protected void onStop() {", 1)[1].split("\n    }", 1)[0]
        self.assertLess(stop.index("gpuiLaunchOpacity(0f);"), stop.index("super.onStop();"))
        self.assertIn("if (launchOverlay == null) return;", activity)

    def test_android_resume_shows_the_home_color_not_the_launch_wall(self):
        """Only a cold launch shows the wall: after the cover hands off, the window
        background (a resume's first frame, the edge-to-edge bar insets) is the
        home screen's dark background, and a recreated activity starts on it."""
        activity = ACTIVITY.read_text()
        home = int(re.search(r"const BACKGROUND: u32 = 0x([0-9a-fA-F]{6});",
                             (ROOT / "frontends/gpui/src/servers.rs").read_text())[1], 16)
        java = int(re.search(r"HOME_BACKGROUND = 0xFF([0-9a-fA-F]{6});", activity)[1], 16)
        self.assertEqual(java, home)
        show = activity[activity.index("private void showHome()"):]
        show = show[: show.index("\n    }")]
        self.assertIn("getWindow().setBackgroundDrawable(new ColorDrawable(HOME_BACKGROUND));", show)
        # Process-wide: set by the first handoff, read by every later onCreate.
        self.assertIn("private static boolean launched;", activity)
        create = activity[activity.index("protected void onCreate("):]
        create = create[: create.index("\n    }")]
        self.assertRegex(create, r"super\.onCreate\(state\);\s*(//[^\n]*\n\s*)*if \(launched\) showHome\(\);")

    def test_launch_wall_is_opaque(self):
        """Android 12+'s launch window is translucent and its layer list has no
        colour under the wall: a see-through wall would show the launcher, not
        the wall, around the logo on the first frame."""
        wall = mobile.BRANDING / "graffitty-icon-android-background.png"
        data = wall.read_bytes()
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        chunks, offset = {}, 8
        while offset < len(data):
            length = int.from_bytes(data[offset : offset + 4], "big")
            chunks.setdefault(data[offset + 4 : offset + 8], data[offset + 8 : offset + 8 + length])
            offset += 12 + length
        # Colour type 0 (grey) or 2 (RGB): no alpha channel and no palette.
        self.assertIn(chunks[b"IHDR"][9], (0, 2))
        self.assertNotIn(b"tRNS", chunks)

    def test_gpui_fades_the_native_cover_without_repainting_the_layers(self):
        source = HOME_RS.with_name("launch_cover.rs").read_text()
        self.assertNotIn("RenderImage", source)
        self.assertIn("gpui_mobile::first_frame_presented()", source)
        self.assertIn("gpui_mobile::android::graffitty::launch_opacity(opacity)", source)
        self.assertIn("graffitty_scene_core::launch::cover_opacity", source)
        self.assertIn("cover.draw(window)", HOME_RS.read_text())

    def test_android_api_28_29_resolves_ime_hidden_from_visible_display_frame(self):
        """API 28-29 TerminalIme reports height -1; GraffittyActivity must measure the
        visible display frame so Recovery::hidden() (notifyImeHidden) is still reached."""
        activity = ACTIVITY.read_text()
        self.assertIn("getWindowVisibleDisplayFrame(", activity)
        self.assertIn("getStableInsetBottom()", activity)
        self.assertIn("int measured = resolvedKeyboardHeight(height);", activity)
        self.assertIn("if (isKeyboardHidden()) notifyImeHidden();", activity)
        self.assertNotIn("if (ime.height() == 0 && imeInsetsHidden())", activity)
        self.assertNotIn("if (height != 0 || !imeInsetsHidden())", activity)


if __name__ == "__main__":
    unittest.main()
