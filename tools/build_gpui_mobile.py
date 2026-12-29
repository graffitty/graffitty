#!/usr/bin/env python3
"""Build the GPUI mobile clients.

  uv run --no-project tools/build_gpui_mobile.py ios [--device] [--release]
  uv run --no-project tools/build_gpui_mobile.py android [--release]

iOS: an ad-hoc-signed Simulator `.app` (or an unsigned device `.app` to sign
with your team). Android: a debug-signed arm64 APK (GraffittyActivity, a NativeActivity).
Outputs go to build/gpui-mobile/. See docs/developers/build-and-run/gpui-mobile.md.
"""

import argparse
import hashlib
import json
import os
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

from build_environment import release_environment

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "build/gpui-mobile"
BUNDLE_ID = "com.graffitty.client"
ANDROID_PACKAGE = "com.graffitty.client"
NDK_VERSION = "28.1.13356709"
ANDROID_API = 28
ANDROID_TARGET_SDK = 36
MIN_IOS = "16.0"
# Catalog messages (English source text) shown in the system permission prompts.
LOCAL_NETWORK_MESSAGE = "Graffitty uses your local network to connect to the Graffitty servers you add, so you can view and control your terminals."
MICROPHONE_MESSAGE = "Graffitty records from the microphone only while you dictate, and sends the audio to your configured dictation service to turn it into text."


def run(*args, **kwargs):
    print("+", " ".join(str(a) for a in args), flush=True)
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True, **kwargs)


def rustup_cargo():
    """rustup's cargo, which has the mobile std libraries (Homebrew's does not)."""
    cargo = shutil.which("cargo", path=str(Path.home() / ".cargo/bin")) or "cargo"
    return cargo


def rustup_rustc():
    """rustup's compiler; a Homebrew rustc earlier on PATH lacks mobile targets."""
    return subprocess.run(
        ["rustup", "which", "rustc"], capture_output=True, text=True, check=True
    ).stdout.strip()


def profile_dir(release):
    return "release" if release else "debug"


def target_dir():
    """Cargo's target directory; a relative CARGO_TARGET_DIR is under ROOT,
    where `run` starts cargo."""
    return ROOT / os.environ.get("CARGO_TARGET_DIR", "target")


# The Simulator reads an ad-hoc app's entitlements from its executable, as
# Xcode's "Sign to Run Locally" links them; a signature carrying them does not
# launch. The keychain needs application-identifier: without it every vault
# call fails with errSecMissingEntitlement. The prefix is a placeholder; a
# device build gets its entitlements from the person's provisioning profile.
SIMULATOR_APP_ID_PREFIX = "SIMLOCAL00"


def simulator_entitlements_xml():
    identifier = f"{SIMULATOR_APP_ID_PREFIX}.{BUNDLE_ID}"
    return plistlib.dumps({"application-identifier": identifier}, fmt=plistlib.FMT_XML)


def simulator_entitlements(folder, env):
    """The entitlements plist and its DER form, as Xcode's `<target>-Simulated.xcent`.

    Named by content in a fixed folder: the link arguments, part of Cargo's
    fingerprint, stay the same until the entitlements change, so an unchanged
    build does not relink."""
    xml = simulator_entitlements_xml()
    stem = "Graffitty-" + hashlib.sha256(xml).hexdigest()[:12]
    xcent = folder / f"{stem}.xcent"
    der = folder / f"{stem}.xcent.der"
    # The linker splits -Wl arguments at commas.
    if "," in str(folder):
        raise ValueError(f"The Cargo target directory must not contain a comma: {folder}")
    if xcent.is_file() and der.is_file() and xcent.read_bytes() == xml:
        return xcent, der
    folder.mkdir(parents=True, exist_ok=True)
    partial = folder / f"{stem}.partial"
    partial.write_bytes(xml)
    partial.replace(xcent)
    run("derq", "query", "-f", "xml", "-i", xcent, "-o", partial, "--raw", env=env)
    partial.replace(der)
    return xcent, der


def simulator_link_args(xcent, der):
    """rustc arguments linking the entitlements into `__TEXT` like Xcode."""
    return [
        "-C", f"link-arg=-Wl,-sectcreate,__TEXT,__entitlements,{xcent}",
        "-C", f"link-arg=-Wl,-sectcreate,__TEXT,__ents_der,{der}",
    ]


def cargo_options(release, e2e=False):
    """Every package enables `world-preview`; worlds themselves are only
    downloaded at run time, never bundled."""
    if e2e:
        return ["--profile", "e2e", "--features", "world-preview,e2e"]
    flags = ["--release"] if release else []
    flags.extend(["--features", "world-preview"])
    return flags


def ios_cargo(cargo, target, release, link_args, e2e=False):
    """The app's build: a device build as is, a Simulator build with the
    link arguments, which `cargo rustc` gives the app binary alone."""
    profile = cargo_options(release, e2e)
    if not link_args:
        return [cargo, "build", "-p", "graffitty-gpui", "--target", target, *profile]
    return [cargo, "rustc", "-p", "graffitty-gpui", "--bin", "graffitty-gpui",
            "--target", target, *profile, "--", *link_args]


# UIKit's scene life cycle (required on iOS 27): one window scene whose
# delegate class lives in frontends/gpui/src/mobile/ios_application.m.
IOS_SCENE_DELEGATE = "GraffittySceneDelegate"

INFO_PLIST = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{bundle}</string>
  <key>CFBundleExecutable</key><string>Graffitty</string>
  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>{build}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleSupportedPlatforms</key><array><string>{platform}</string></array>
  <key>MinimumOSVersion</key><string>16.0</string>
  <key>CADisableMinimumFrameDurationOnPhone</key><true/>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>UIApplicationSupportsIndirectInputEvents</key><true/>
  <key>UILaunchStoryboardName</key><string>Launch Screen</string>
  <key>UIApplicationSceneManifest</key><dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key><dict>
      <key>UIWindowSceneSessionRoleApplication</key><array><dict>
        <key>UISceneConfigurationName</key><string>Default Configuration</string>
        <key>UISceneClassName</key><string>UIWindowScene</string>
        <key>UISceneDelegateClassName</key><string>{scene_delegate}</string>
      </dict></array>
    </dict>
  </dict>
  <key>UIStatusBarHidden</key><false/>
  <key>UIStatusBarStyle</key><string>UIStatusBarStyleLightContent</string>
  <key>UIUserInterfaceStyle</key><string>Dark</string>
  <key>NSLocalNetworkUsageDescription</key><string>{local_network}</string>
  <key>NSMicrophoneUsageDescription</key><string>{microphone}</string>
  <key>UISupportedInterfaceOrientations</key><array><string>UIInterfaceOrientationPortrait</string><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
  <key>UISupportedInterfaceOrientations~ipad</key><array><string>UIInterfaceOrientationPortrait</string><string>UIInterfaceOrientationPortraitUpsideDown</string><string>UIInterfaceOrientationLandscapeLeft</string><string>UIInterfaceOrientationLandscapeRight</string></array>
</dict>
</plist>
"""


def build_version():
    if version := os.environ.get("GRAFFITTY_BUILD_VERSION"):
        return version
    text = (ROOT / "Cargo.toml").read_text()
    return re.search(r'(?m)^version = "([^"]+)"', text).group(1)


def info_plist(platform, *, release=False):
    return INFO_PLIST.format(
        bundle=BUNDLE_ID,
        name="Graffitty",
        scene_delegate=IOS_SCENE_DELEGATE,
        version=build_version(),
        build=str(int(os.environ.get("GRAFFITTY_IOS_BUILD_NUMBER", "1"))),
        platform=platform,
        local_network=escape(LOCAL_NETWORK_MESSAGE),
        microphone=escape(MICROPHONE_MESSAGE),
    )


def permission_strings(catalog, locale):
    """The localized system-permission prompts for one locale (InfoPlist.strings text)."""
    local_network = catalog["messages"][LOCAL_NETWORK_MESSAGE][locale]
    microphone = catalog["messages"][MICROPHONE_MESSAGE][locale]
    return ('NSLocalNetworkUsageDescription = ' + json.dumps(local_network, ensure_ascii=False) + ';\n'
            + 'NSMicrophoneUsageDescription = ' + json.dumps(microphone, ensure_ascii=False) + ';\n')


def localize_permissions(app):
    """The permission prompts in every app language."""
    catalog = json.loads((ROOT / "crates/client-core/localization.json").read_text(encoding="utf-8"))
    for locale in catalog["locales"]:
        folder = app / f"{locale}.lproj"
        folder.mkdir()
        (folder / "InfoPlist.strings").write_text(
            permission_strings(catalog, locale), encoding="utf-8"
        )


def ios_build_env():
    """Keep Xcode target flags away from LuaJIT's macOS build tools."""

    env = dict(
        os.environ,
        DEVELOPER_DIR=os.environ.get(
            "DEVELOPER_DIR", "/Applications/Xcode.app/Contents/Developer"
        ),
        RUSTC=rustup_rustc(),
        # Info.plist's MinimumOSVersion; rustc's default (iOS 10) leaves
        # QuickJS's ___chkstk_darwin unresolved at link time.
        IPHONEOS_DEPLOYMENT_TARGET=MIN_IOS,
    )
    # make -e passes generic flags to both minilua and the iOS VM.
    # cc-rs selects the SDK from the Rust target and keeps target-specific flags.
    for key in ("SDKROOT", "CC", "CFLAGS", "LDFLAGS"):
        env.pop(key, None)
    env.update(TARGET_SYS="iOS", HOST_CC="env -u IPHONEOS_DEPLOYMENT_TARGET xcrun --sdk macosx clang")
    return env


def ios(args):
    target = "aarch64-apple-ios" if args.device else "aarch64-apple-ios-sim"
    env = release_environment(ios_build_env(), target) if args.release else ios_build_env()
    cargo = rustup_cargo()
    run("rustup", "target", "add", target)
    link_args = []
    if not args.device:
        link_args = simulator_link_args(*simulator_entitlements(target_dir() / target / "entitlements", env))
    run(*ios_cargo(cargo, target, args.release, link_args, args.e2e), env=env)
    binary = target_dir() / target / ("e2e" if args.e2e else profile_dir(args.release)) / "graffitty-gpui"
    app = ios_app(args.device, args.e2e)
    if app.exists():
        shutil.rmtree(app)
    app.mkdir(parents=True)
    shutil.copy2(binary, app / "Graffitty")
    platform = "iPhoneOS" if args.device else "iPhoneSimulator"
    (app / "Info.plist").write_text(info_plist(platform, release=args.release))
    localize_permissions(app)
    shutil.copy2(ROOT / "frontends/gpui/src/mobile/PrivacyInfo.xcprivacy", app)
    ios_artwork(app, args.device, env)
    if not args.device:
        # The Simulator accepts an ad-hoc signature; devices need a team.
        # Its entitlements are linked in (simulator_entitlements), not signed.
        run("codesign", "--force", "--sign", "-", app, env=env)
    print(app)


def ios_app(device, e2e=False):
    """The built iOS bundle. `.noindex` keeps Spotlight from listing it as a Mac app."""
    if e2e:
        return ROOT / "build/gpui-e2e-ios.noindex/Graffitty.app"
    return OUT / ("ios-device.noindex" if device else "ios-simulator.noindex") / "Graffitty.app"


# The app icon and launch screen (the wall stretched full-screen, the logo
# centred at 288 pt), compiled by Xcode's asset and storyboard tools.
IOS_ICON = ROOT / "assets/branding/exports/graffitty-icon.png"
IOS_LOGO = ROOT / "assets/branding/exports/graffitty-icon-android-foreground.png"
IOS_WALL = ROOT / "assets/branding/exports/graffitty-icon-android-background.png"
LAUNCH_LOGO_POINTS = 288  # Android's launch cover draws the logo at 288dp.
LAUNCH_STORYBOARD = """<?xml version="1.0" encoding="UTF-8"?>
<document type="com.apple.InterfaceBuilder3.CocoaTouch.Storyboard.XIB" version="3.0" toolsVersion="16097" targetRuntime="iOS.CocoaTouch" propertyAccessControl="none" useAutolayout="YES" launchScreen="YES" useTraitCollections="YES" useSafeAreas="YES" colorMatched="YES" initialViewController="01J-lp-oVM">
    <device id="retina6_1" orientation="portrait" appearance="light"/>
    <dependencies>
        <deployment identifier="iOS"/>
        <plugIn identifier="com.apple.InterfaceBuilder.IBCocoaTouchPlugin" version="16087"/>
        <capability name="documents saved in the Xcode 8 format" minToolsVersion="8.0"/>
    </dependencies>
    <scenes>
        <scene sceneID="EHf-IW-A2E">
            <objects>
                <viewController id="01J-lp-oVM" sceneMemberID="viewController">
                    <view key="view" contentMode="scaleToFill" id="Ze5-6b-2t3">
                        <rect key="frame" x="0.0" y="0.0" width="414" height="896"/>
                        <autoresizingMask key="autoresizingMask" widthSizable="YES" heightSizable="YES"/>
                        <subviews>
                            <imageView userInteractionEnabled="NO" contentMode="scaleAspectFill" clipsSubviews="YES" image="LaunchWall" translatesAutoresizingMaskIntoConstraints="NO" id="gW1-wa-LL0">
                                <rect key="frame" x="0.0" y="0.0" width="414" height="896"/>
                            </imageView>
                            <imageView userInteractionEnabled="NO" contentMode="scaleAspectFit" image="@SPLASH_IMAGE@" translatesAutoresizingMaskIntoConstraints="NO" id="tjZ-vn-Lsv">
                                <rect key="frame" x="63" y="304" width="@LOGO@" height="@LOGO@"/>
                                <constraints>
                                    <constraint firstAttribute="width" constant="@LOGO@" id="lW0-0a-007"/>
                                    <constraint firstAttribute="height" constant="@LOGO@" id="lH0-0a-008"/>
                                </constraints>
                            </imageView>
                        </subviews>
                        <color key="backgroundColor" red="0.02" green="0.02" blue="0.03" alpha="1" colorSpace="custom" customColorSpace="sRGB"/>
                        <constraints>
                            <constraint firstItem="gW1-wa-LL0" firstAttribute="top" secondItem="Ze5-6b-2t3" secondAttribute="top" id="wTp-0a-001"/>
                            <constraint firstItem="gW1-wa-LL0" firstAttribute="bottom" secondItem="Ze5-6b-2t3" secondAttribute="bottom" id="wBt-0a-002"/>
                            <constraint firstItem="gW1-wa-LL0" firstAttribute="leading" secondItem="Ze5-6b-2t3" secondAttribute="leading" id="wLd-0a-003"/>
                            <constraint firstItem="gW1-wa-LL0" firstAttribute="trailing" secondItem="Ze5-6b-2t3" secondAttribute="trailing" id="wTr-0a-004"/>
                            <constraint firstItem="tjZ-vn-Lsv" firstAttribute="centerX" secondItem="Ze5-6b-2t3" secondAttribute="centerX" id="lCx-0a-005"/>
                            <constraint firstItem="tjZ-vn-Lsv" firstAttribute="centerY" secondItem="Ze5-6b-2t3" secondAttribute="centerY" id="lCy-0a-006"/>
                        </constraints>
                    </view>
                </viewController>
                <placeholder placeholderIdentifier="IBFirstResponder" id="iYj-Kq-Ea1" userLabel="First Responder" sceneMemberID="firstResponder"/>
            </objects>
        </scene>
    </scenes>
    <resources>
        <image name="LaunchWall" width="432" height="432"/>
        <image name="@SPLASH_IMAGE@" width="216" height="216"/>
    </resources>
</document>
""".replace("@LOGO@", str(LAUNCH_LOGO_POINTS))


def ios_artwork(app, device, env):
    """Compiles the icon and launch screen into `app` and names them in its Info.plist."""
    stage = app.parent / "artwork"
    if stage.exists():
        shutil.rmtree(stage)
    catalog = stage / "Assets.xcassets"
    info = {"author": "xcode", "version": 1}
    logo_name = "SplashImage"
    for name, source, contents in (
        ("AppIcon.appiconset", IOS_ICON, {"images": [{"idiom": "universal", "platform": "ios", "size": "1024x1024", "filename": "icon.png"}]}),
        ("LaunchWall.imageset", IOS_WALL, {"images": [{"idiom": "universal", "filename": "icon.png"}]}),
        (f"{logo_name}.imageset", IOS_LOGO, {"images": [{"idiom": "universal", "filename": "icon.png"}]}),
    ):
        folder = catalog / name
        folder.mkdir(parents=True)
        shutil.copy2(source, folder / "icon.png")
        (folder / "Contents.json").write_text(json.dumps({**contents, "info": info}, indent=2) + "\n")
    (catalog / "Contents.json").write_text(json.dumps({"info": info}, indent=2) + "\n")
    platform = "iphoneos" if device else "iphonesimulator"
    devices = ("--target-device", "iphone", "--target-device", "ipad")
    partial = stage / "icon-info.plist"
    run(
        "xcrun", "actool", catalog, "--compile", app, "--platform", platform,
        "--minimum-deployment-target", MIN_IOS, *devices, "--app-icon", "AppIcon",
        "--output-partial-info-plist", partial, "--errors", "--warnings", env=env,
    )
    storyboard = stage / "Launch Screen.storyboard"
    storyboard.write_text(LAUNCH_STORYBOARD.replace("@SPLASH_IMAGE@", logo_name))
    run(
        "xcrun", "ibtool", "--compile", app / "Launch Screen.storyboardc", storyboard,
        "--minimum-deployment-target", MIN_IOS, *devices, "--errors", "--warnings", env=env,
    )
    plist = app / "Info.plist"
    merged = plistlib.loads(plist.read_bytes())
    merged.update(plistlib.loads(partial.read_bytes()))
    plist.write_bytes(plistlib.dumps(merged))
    shutil.rmtree(stage)


# ── Android ─────────────────────────────────────────────────────────────────

MANIFEST = """<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{package}" android:versionCode="{code}" android:versionName={version}>
  <uses-permission android:name="android.permission.INTERNET" />
  <uses-permission android:name="android.permission.RECORD_AUDIO" />
  <application android:label="{label}" android:hasCode="true" android:debuggable="{debuggable}"
      android:allowBackup="false" android:enableOnBackInvokedCallback="true"
      android:extractNativeLibs="true" android:icon="@mipmap/icon"
      android:theme="@style/GraffittyLaunch">
    <activity android:name="com.graffitty.gpui.GraffittyActivity" android:exported="true"
        android:launchMode="singleTask"
        android:windowSoftInputMode="adjustResize"
        android:configChanges="orientation|screenSize|screenLayout|smallestScreenSize|keyboard|keyboardHidden|navigation|uiMode|density|colorMode|fontScale|fontWeightAdjustment|locale|layoutDirection|mcc|mnc|touchscreen">
      <meta-data android:name="android.app.lib_name" android:value="graffitty_gpui" />
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
    <activity android:name="dev.gpui.mobile.GpuiPathPicker" android:exported="false"
        android:theme="@android:style/Theme.Translucent.NoTitleBar" />
    <provider android:name="com.graffitty.gpui.ClipboardProvider"
        android:authorities="{package}.clipboard"
        android:exported="false"
        android:grantUriPermissions="true" />
  </application>
</manifest>
"""


# The launcher icon and launch screen: the wall with the logo in the middle until the app draws, which then fades
# the same artwork out (servers/home.rs, launch_cover).
BRANDING = ROOT / "assets/branding/exports"
# Samsung's launcher stretches the adaptive background alone to the window on
# resume. Keep it the home color: a wall there shows without the logo, and a
# logo there shows huge. The foreground holds the whole picture.
ICON = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
  <background><color android:color="#101720" /></background>
  <foreground>
    <layer-list>
      <item><bitmap android:src="@mipmap/icon_background" android:gravity="fill" /></item>
      <item><bitmap android:src="@mipmap/icon_foreground" android:gravity="fill" /></item>
    </layer-list>
  </foreground>
  <monochrome android:drawable="@mipmap/icon_monochrome" />
</adaptive-icon>
"""
# GraffittyActivity gives it square bounds, so `fill` keeps the wall's shape.
LAUNCH = """<?xml version="1.0" encoding="utf-8"?>
<layer-list xmlns:android="http://schemas.android.com/apk/res/android">
  <item><bitmap android:src="@mipmap/icon_background" android:gravity="fill" /></item>
  <item android:width="288dp" android:height="288dp" android:gravity="center">
    <bitmap android:src="@mipmap/icon_foreground" android:gravity="fill" />
  </item>
</layer-list>
"""
THEME = """<?xml version="1.0" encoding="utf-8"?>
<resources>
  <style name="GraffittyLaunch" parent="@android:style/Theme.DeviceDefault.NoActionBar">
    <item name="android:windowBackground">#101720</item>
    <item name="android:windowDisablePreview">true</item>{extra}
  </style>
</resources>
"""
# Android 12+ would draw its own launch screen, a color and an icon only. A
# translucent activity has no system splash. The native cover stays over the surface until GPUI
# presents the home screen and GraffittyActivity restores opacity.
SPLASH = """
    <item name="android:windowIsTranslucent">true</item>"""


def android_resources(stage, tools):
    """Compiles the icon and launch theme; returns aapt2's compiled archive."""
    res = stage / "res"
    (res / "mipmap").mkdir(parents=True)
    for layer in ("background", "foreground", "monochrome"):
        shutil.copy2(BRANDING / f"graffitty-icon-android-{layer}.png", res / f"mipmap/icon_{layer}.png")
    # minSdk 28: every launcher takes the adaptive icon.
    (res / "mipmap-anydpi-v26").mkdir()
    (res / "mipmap-anydpi-v26/icon.xml").write_text(ICON)
    (res / "drawable").mkdir()
    (res / "drawable/graffitty_launch.xml").write_text(LAUNCH)
    for folder, extra in (("values", ""), ("values-v31", SPLASH)):
        (res / folder).mkdir()
        (res / folder / "styles.xml").write_text(THEME.format(extra=extra))
    compiled = stage / "res.zip"
    run(tools / "aapt2", "compile", "--dir", res, "-o", compiled)
    return compiled


def android_sdk():
    sys.path.insert(0, str(ROOT / "tools"))
    from mise_tasks import android_sdk as sdk

    return sdk()


def cdylib_build(args):
    """For the app's binary compile: the rustc arguments that build it as a
    cdylib, the library rustc writes, and the path Cargo expects. Otherwise None."""
    crate = args[args.index("--crate-name") + 1] if "--crate-name" in args else None
    if crate != "graffitty_gpui" or "--crate-type" not in args:
        return None
    index = args.index("--crate-type")
    if args[index + 1] != "bin":
        return None
    args = [*args[: index + 1], "cdylib", *args[index + 2 :]]
    out_dir = Path(args[args.index("--out-dir") + 1])
    extra = next(
        (a.split("extra-filename=", 1)[1] for a in args if "extra-filename=" in a), ""
    )
    return (
        args,
        out_dir / f"libgraffitty_gpui{extra}.so",
        out_dir / f"graffitty_gpui{extra}",
    )


def jobserver_fds(makeflags):
    """Cargo's jobserver pipe in `CARGO_MAKEFLAGS`, so the wrapped rustc
    shares Cargo's job limit instead of starting its own threads.
    Accepts `--jobserver-auth=R,W` and the older `--jobserver-fds=R,W`; the
    last one wins, as in make. A named fifo (`fifo:PATH`) needs no
    descriptors. Returns both only if each is an open pipe in this process."""
    value = None
    for flag in makeflags.split():
        for prefix in ("--jobserver-auth=", "--jobserver-fds="):
            if flag.startswith(prefix):
                value = flag.removeprefix(prefix)
    if value is None or not re.fullmatch(r"[0-9]+,[0-9]+", value):
        return ()
    fds = tuple(int(fd) for fd in value.split(","))
    for fd in fds:
        try:
            if not stat.S_ISFIFO(os.fstat(fd).st_mode):
                return ()
        except OSError:
            return ()
    return fds


def rustc_wrapper():
    """Cargo builds the app crate as a binary; Android loads a shared
    library. As RUSTC_WRAPPER, this script compiles that one crate as a
    cdylib and leaves it where Cargo expects the binary."""
    rustc, *args = sys.argv[1:]
    build = cdylib_build(args)
    if build is None:
        os.execvp(rustc, [rustc, *args])
    args, library, expected = build
    # subprocess closes inherited descriptors; keep only the jobserver's.
    fds = jobserver_fds(os.environ.get("CARGO_MAKEFLAGS", ""))
    result = subprocess.run([rustc, *args], check=False, pass_fds=fds)
    if result.returncode:
        sys.exit(result.returncode)
    # Cargo check asks rustc for metadata only and expects no linked binary.
    emits = next((arg.removeprefix("--emit=") for arg in args if arg.startswith("--emit=")), None)
    if emits is None or "link" in emits.split(","):
        shutil.copy2(library, expected)


def android_manifest(release, e2e=False):
    code = os.environ.get("GRAFFITTY_ANDROID_VERSION_CODE", "1")
    if not re.fullmatch(r"[0-9]{1,10}", code) or not 1 <= int(code) <= 2_147_483_647:
        raise ValueError("GRAFFITTY_ANDROID_VERSION_CODE must be an integer from 1 to 2147483647")
    if e2e:
        # Its own package: it never replaces or reads an installed client.
        return MANIFEST.format(package=ANDROID_PACKAGE + ".e2e", version=quoteattr(build_version()),
                               code=int(code), debuggable="true", label="Graffitty (Test)")
    return MANIFEST.format(package=ANDROID_PACKAGE, version=quoteattr(build_version()),
                           code=int(code), debuggable=str(not release).lower(),
                           label="Graffitty" if release else "Graffitty (Debug)")


def android(args):
    manifest_xml = android_manifest(args.release, args.e2e)
    sdk = android_sdk()
    ndk = Path(os.environ.get("ANDROID_NDK_HOME", sdk / "ndk" / NDK_VERSION))
    host = "darwin-x86_64" if sys.platform == "darwin" else "linux-x86_64"
    if os.name == "nt":
        sys.exit("The GPUI Android build runs on macOS or Linux")
    toolchain = ndk / "toolchains/llvm/prebuilt" / host
    clang = toolchain / f"bin/aarch64-linux-android{ANDROID_API}-clang"
    if not clang.exists():
        sys.exit(f"Install Android NDK {NDK_VERSION}, or set ANDROID_NDK_HOME: {ndk}")
    run("rustup", "target", "add", "aarch64-linux-android")
    env = dict(
        os.environ,
        ANDROID_NDK_HOME=str(ndk),
        CC_aarch64_linux_android=str(clang),
        CXX_aarch64_linux_android=str(clang) + "++",
        AR_aarch64_linux_android=str(toolchain / "bin/llvm-ar"),
        CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=str(clang),
        # rquickjs (crates/mods) generates its bindings with the NDK's libclang.
        LIBCLANG_PATH=str(toolchain / "lib"),
        BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android=f"--sysroot={toolchain / 'sysroot'}",
        # font-kit's fontconfig source is compiled but never used on Android.
        RUST_FONTCONFIG_DLOPEN="1",
        RUSTC_WRAPPER=str(Path(__file__).resolve()),
        RUSTC=rustup_rustc(),
    )
    if args.release:
        env = release_environment(env, "aarch64-linux-android")
    cargo = rustup_cargo()
    run(
        cargo,
        "build",
        "-p",
        "graffitty-gpui",
        "--bin",
        "graffitty-gpui",
        "--target",
        "aarch64-linux-android",
        *cargo_options(args.release, args.e2e),
        env=env,
    )
    library = (
        Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        / "aarch64-linux-android"
        / ("e2e" if args.e2e else profile_dir(args.release))
        / "graffitty-gpui"
    )
    out = ROOT / "build/gpui-e2e-android" if args.e2e else OUT
    stage = out / "android"
    if stage.exists():
        shutil.rmtree(stage)
    (stage / "lib/arm64-v8a").mkdir(parents=True)
    shutil.copy2(library, stage / "lib/arm64-v8a/libgraffitty_gpui.so")
    manifest = stage / "AndroidManifest.xml"
    # Debug builds allow `adb shell run-as` to read the app's own files.
    manifest.write_text(manifest_xml)
    platform = max(
        (sdk / "platforms").glob("android-*"), key=lambda p: int(p.name.split("-")[1])
    )
    tools = max(
        (sdk / "build-tools").iterdir(),
        key=lambda p: [int(x) for x in p.name.split(".") if x.isdigit()],
    )
    unsigned = stage / "unsigned.apk"
    resources = android_resources(stage, tools)
    run(
        tools / "aapt2",
        "link",
        "-R",
        resources,
        "--auto-add-overlay",
        "-o",
        unsigned,
        "--manifest",
        manifest,
        "-I",
        platform / "android.jar",
        "--min-sdk-version",
        str(ANDROID_API),
        "--target-sdk-version",
        str(ANDROID_TARGET_SDK),
    )
    dex = java_classes(stage, platform / "android.jar", tools)
    with zipfile.ZipFile(unsigned, "a", zipfile.ZIP_DEFLATED) as apk:
        apk.write(dex, "classes.dex")
        apk.write(
            stage / "lib/arm64-v8a/libgraffitty_gpui.so",
            "lib/arm64-v8a/libgraffitty_gpui.so",
        )
    aligned = stage / "aligned.apk"
    run(tools / "zipalign", "-f", "-P", "16", "4", unsigned, aligned)
    keystore = Path(
        os.environ.get(
            "GRAFFITTY_GPUI_DEBUG_KEYSTORE", Path.home() / ".android/debug.keystore"
        )
    )
    if not keystore.exists():
        sys.exit(
            f"Missing debug keystore {keystore}; set GRAFFITTY_GPUI_DEBUG_KEYSTORE"
        )
    output = out / "graffitty-gpui.apk"
    run(
        tools / "apksigner",
        "sign",
        "--ks",
        keystore,
        "--ks-pass",
        "pass:android",
        "--ks-key-alias",
        "androiddebugkey",
        "--out",
        output,
        aligned,
        env=java_env(),
    )
    print(output)


# The activity and the terminal editor it hosts.
JAVA_SOURCES = ROOT / "frontends/gpui/android/src"


def java_classes(stage, android_jar, tools):
    """Compiles the activity's Java into `classes.dex`."""
    classes = stage / "classes"
    sources = sorted(str(p) for p in JAVA_SOURCES.rglob("*.java"))
    mobile = ROOT / "fork/gpui-mobile/src/android/java/dev/gpui/mobile"
    sources.extend(str(mobile / name) for name in ("GpuiPathPicker.java", "GpuiPlatformView.java"))
    env = java_env()
    run(Path(env["JAVA_HOME"]) / "bin/javac", "--release", "17", "-classpath", android_jar, "-d", classes, *sources, env=env)
    compiled = sorted(str(p) for p in classes.rglob("*.class"))
    run(tools / "d8", "--min-api", str(ANDROID_API), "--lib", android_jar, "--output", stage, *compiled, env=env)
    return stage / "classes.dex"


def java_env():
    """apksigner is a Java tool: use JAVA_HOME, else a Homebrew OpenJDK."""
    if os.environ.get("JAVA_HOME"):
        return dict(os.environ)
    for home in (
        "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
        "/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home",
        "/usr/local/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
    ):
        if Path(home, "bin/java").exists():
            return dict(
                os.environ,
                JAVA_HOME=home,
                PATH=f"{home}/bin{os.pathsep}{os.environ['PATH']}",
            )
    sys.exit("apksigner needs Java: set JAVA_HOME")


def main():
    if len(sys.argv) > 1 and Path(sys.argv[1]).name.startswith("rustc"):
        return rustc_wrapper()
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("platform", choices=("ios", "android"))
    parser.add_argument("--release", action="store_true")
    parser.add_argument(
        "--device",
        action="store_true",
        help="iOS: build for devices instead of the Simulator",
    )
    parser.add_argument(
        "--e2e",
        action="store_true",
        help="build the scripted test app: a separate Android package, or a Simulator app",
    )
    args = parser.parse_args()
    if args.e2e and (args.device or args.release):
        parser.error("--e2e builds the test app for Android or the iOS Simulator only")
    (ios if args.platform == "ios" else android)(args)


if __name__ == "__main__":
    main()
