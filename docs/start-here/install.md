# Install Graffitty

## Linux and macOS

```sh
curl -fsSL https://graffitty.com/install.sh | sh
```

On macOS, you can also [download the notarized DMG](https://github.com/graffitty/graffitty/releases/latest/download/graffitty-macos-arm64.dmg). Open it and drag **Graffitty** to **Applications**.

| | Linux | macOS |
| --- | --- | --- |
| **Requires** | x86_64 or arm64; glibc 2.35 or later (musl distributions such as Alpine are not supported) | Apple Silicon; macOS 12 or later |
| **Installs** | For your user under `~/.local`, without root access | `/Applications/Graffitty.app` |
| **Open** | Application menu, or `gft-gui` | Applications, or `gft-gui` |

- On Linux, replacing an existing build uses `mv --exchange` or Perl when the system has an older `mv`.
- **Command not found?** Add `~/.local/bin` to your `PATH`.
- **Browser panes on a headless Linux VM?** Run `gft server` as an ordinary user. With no desktop display or GPU, Chromium uses its bundled headless platform and renders panes for connected clients. Xvfb is unnecessary.

  On Ubuntu 22.04 or Debian 12, install the Chromium runtime libraries with:

  ```sh
  sudo apt install libnss3 libatk-bridge2.0-0 libcups2 libgbm1 libpango-1.0-0 libcairo2 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 libxkbcommon0 libasound2
  ```

  On Ubuntu 24.04 or Debian 13, use:

  ```sh
  sudo apt install libnss3 libatk-bridge2.0-0t64 libcups2t64 libgbm1 libpango-1.0-0 libcairo2 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 libxkbcommon0 libasound2t64
  ```

- **Cannot write to `/Applications`?** Set `GRAFFITTY_APP_DIR` to a folder you own, such as `~/Applications`, and run it again.

## Windows

On x64 Windows 10 (version 1809 or later) or Windows 11, run:

```powershell
powershell -c "irm https://graffitty.com/install.ps1 | iex"
```

- **Installs:** for your user, without administrator access.
- **CLI:** added to your user `PATH`.
- **Open:** **Graffitty** in the Start menu, or `gft-gui` in a new terminal.

The script downloads `graffitty-windows-x64.zip` from the address in the
release listing, verifies its SHA-256 against that listing, and unpacks it to
`%USERPROFILE%\.graffitty\packages\standalone\releases\<version>-<unique>`. It
points both `%USERPROFILE%\.graffitty\packages\standalone\current` and the
stable path `%LOCALAPPDATA%\Programs\Graffitty` to the active release via
directory junctions, so the GUI path, Start menu shortcut, and `PATH` tools
stay unchanged.

- If an older fixed `%LOCALAPPDATA%\Programs\Graffitty` folder exists, the
  installer migrates it into `releases` as the previous version when safe,
  never deleting user files. If files there are locked, it stops safely with
  guidance.
- The installer keeps the current, previous, and any in-use versions.
- It also adds **Open in Graffitty** to File Explorer. There is no separate
  installer program to download.

## Graphics startup on Windows and Linux

Open Graffitty normally. If a graphics driver crashes during startup, the
app starts again with the next renderer and remembers the one that works. A notice names the renderer in use. If effects are missing,
update your graphics driver and reopen Graffitty. A driver or Graffitty
version change triggers a fresh check.

If every renderer fails, a message shows why and where the log is. Choose
**Retry** to try them all again. Without a real GPU, Graffitty draws with the
CPU and starts with effects off.

## Update

If you dragged Graffitty from a Mac disk image into Applications, run the
bundled CLI from Terminal. This works without adding anything to your PATH.

```sh
/Applications/Graffitty.app/Contents/MacOS/gft self update
```

Run `gft self update` to install the latest published build. It checks the
release listing against the SHA-256 recorded at installation. Republishing an
archive under the same tag triggers an update. Use `gft self update --version
<tag>` to select a specific release.

`gft self update` installs the release and switches your running server to it.
If the server needs an update, Graffitty saves a [checkpoint](../everyday-use/checkpoints.md)
and reopens your windows on the same sessions. Programs in terminals keep running.
If the server is stopped, it stays stopped.

On Windows the update runs in the background and shows its progress in the
terminal where you typed the command. Closing that terminal does not stop it.

To install now and switch later, run `gft self update --install-only`.
The standalone install scripts also leave running sessions alone by default.
Run `gft server restart --relaunch` when ready.

Terminals that were already open stay on the previous version's terminal
process until you close them; new terminals use the new version. macOS and
Linux install layouts are unchanged.

Rerun the install command to download, verify and reinstall the published
archive, even when its checksum matches. To skip an identical build on
Linux or macOS, pass the option to the shell that runs the installer.

```sh
curl -fsSL https://graffitty.com/install.sh | GRAFFITTY_INSTALL_SKIP_IF_EXISTS=1 sh
```

On Windows, set `$env:GRAFFITTY_INSTALL_SKIP_IF_EXISTS = '1'` in PowerShell
before running the install command. On all three platforms, a missing checksum
triggers a verified install.

## Android

1. Download the APK from [Releases](https://github.com/graffitty/graffitty/releases).
2. Install it on your device.
3. Follow [Remote access](../remote-access/index.md) to connect to a computer running Graffitty.

## iOS

1. Install [TestFlight](https://apps.apple.com/app/testflight/id899247664) on your iPhone or iPad.
2. Open the [Graffitty invitation](https://testflight.apple.com/join/bhMwkkEg) on that device. Tap **Accept**, then **Install**.
3. If TestFlight asks for a code, skip the prompt and [open the invitation again](https://testflight.apple.com/join/bhMwkkEg).

### Alternative installation with an unsigned IPA

1. Download the unsigned IPA from [Releases](https://github.com/graffitty/graffitty/releases).
2. Connect your iPhone or iPad by USB to a Mac, Linux PC or Windows PC. Trust the computer when prompted, then use [iLoader](https://iloader.app/) to sign and install the IPA with your Apple ID.
3. On the device, enable **Settings → Privacy & Security → Developer Mode** and trust your Apple ID under **Settings → General → VPN & Device Management**.

With a free Apple ID, re-sign and reinstall every **7 days**.

## Next step

[Open your first workspace →](getting-started.md)
