# FAQ

## How many terminals can I open?

**As many as your operating system allows: 511 on a Mac and 4096 on Linux, unless you raise it.**

All programs on the computer share that limit:

| System | Default | Highest | What stops you first |
| --- | --- | --- | --- |
| macOS | 511 | 999 | macOS. [Raise its limit](#how-do-i-raise-the-limit-on-macos). |
| Linux | 4096 | 1,048,576 | Linux. [Raise its limit](#how-do-i-raise-the-limit-on-linux). |
| Windows | No documented number | No documented number | Memory. There is no setting to change. |

Graffitty itself stops only at 65,536 per server, to catch a program that opens terminals without end:

- Terminals in detached sessions and file trees count. Chromium panes do not.
- Each remote server counts its own.
- `gft session list` ends with the current use, such as `120/65536 terminals in use`.

To make room, close sessions you no longer need: right-click one in the
**Sessions** panel and choose **Kill Session**. This ends its programs.

## How do I raise the limit on macOS?

Run this in a terminal. It works at once and lasts until you restart the Mac.

```sh
sudo sysctl -w kern.tty.ptmx_max=999
```

999 is the most macOS accepts. Graffitty, Terminal, iTerm, tmux and SSH logins
all share this number. Check it with `sysctl kern.tty.ptmx_max`.

??? note "Keep it after a restart"

    1. Create a startup job:

        ```sh
        sudo tee /Library/LaunchDaemons/local.ptmx-max.plist >/dev/null <<'EOF'
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0"><dict>
          <key>Label</key><string>local.ptmx-max</string>
          <key>ProgramArguments</key><array>
            <string>/usr/sbin/sysctl</string><string>-w</string><string>kern.tty.ptmx_max=999</string>
          </array>
          <key>RunAtLoad</key><true/>
        </dict></plist>
        EOF
        ```

    2. Start it:

        ```sh
        sudo launchctl bootstrap system /Library/LaunchDaemons/local.ptmx-max.plist
        ```

    To undo it, run this and restart the Mac:

    ```sh
    sudo launchctl bootout system/local.ptmx-max
    sudo rm /Library/LaunchDaemons/local.ptmx-max.plist
    ```

## How do I raise the limit on Linux?

Most computers never need this. Compare the terminals in use with the limit:

```sh
sysctl kernel.pty.nr kernel.pty.max
```

If they are close, raise the limit. It works at once and stays after a restart:

```sh
echo 'kernel.pty.max = 8192' | sudo tee /etc/sysctl.d/90-pty.conf
sudo sysctl -p /etc/sysctl.d/90-pty.conf
```

In a container, run these on the host. Linux keeps 1024 of the total for the
host, so containers share 3072 by default.

## Why does Claude Code say `gft: command not found`?

**Its hooks were installed by Graffitty 0.0.15 or older.** Choose **Update** in the
**Agent setup is outdated** notification, or run this in a Graffitty pane:

```sh
"$GRAFFITTY_BIN" integrate agent claude --apply
```

See [agent setup](../agents/agent-setup.md) if you use another settings folder.
