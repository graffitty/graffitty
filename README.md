# Graffitty (Graph TTY)

<p align="center">
  <img width="1920" height="768" alt="graffitty-wide-1mb" src="https://github.com/user-attachments/assets/14a92c6d-c0de-4b4c-9fe7-ab058b714779" />
</p>

<p align="center">
  <a href="https://graffitty.com">graffitty.com</a> · <a href="#install">install</a> · <a href="https://docs.graffitty.com">docs</a>
</p>


Graffitty takes its name from Graph Terminal. It’s a wide terminal workspace with graph-based agent orchestration.

[main-demo-github.webm](https://github.com/user-attachments/assets/13afc461-ac6b-46b1-a795-aa307b60efa7)

- **Tiling window manager, and wide workspace**: the main view is tiled, but zoom out to use floating windows to stash or organize them however you like
- **Truly cross-platform**: Supports Windows, Linux, macOS, Android, and iOS. Use all machines you have to run agents and view them on mobile.
- **Remote workspace**: Any PC or mobile client can attach to remote computers
- **Chromium**: Watch and interact with the same browser your agents are using, directly inside your workspace.
- **Graph-based agent orchestration**: connect agents based on events, not their own memory. The graph protocol allows you to send signals to any terminal
- **Custom 3D background**: Use [bistro-world](https://github.com/graffitty/bistro-world) or make any 3D world like that on your own
- **Resource monitor**: every terminal shows CPU, RAM usage

## Why Graffitty?

In *Iron Man*, Tony Stark asks JARVIS to visualize his ideas across a vast holographic workspace. In 2027, AI can already do much of that visualization for us. Graffitty gives us the workspace to spread out the results, connect AI agents visually, and direct them by touch or voice.

## Architecture

- **Rust** keeps terminal sessions running and routes messages between agents.
- **GPUI + wgpu** render the workspace on desktop and mobile.
- **Bevy + Lua** power 3D worlds like [Bistro](https://github.com/graffitty/bistro-world).
- **Chromium** displays web pages alongside terminals.

## Install

### macOS & Linux

```sh
curl -fsSL https://graffitty.com/install.sh | sh
```

Installs to `/Applications/Graffitty.app` on macOS and `~/.local/share/graffitty` on Linux.

On macOS, you can also install Graffitty using the DMG from [Releases](https://github.com/graffitty/graffitty/releases/latest).

### Windows

```powershell
powershell -c "irm https://graffitty.com/install.ps1 | iex"
```

Installs versioned releases under `%USERPROFILE%\.graffitty\packages\standalone\releases\<version>-<unique>` and links `%LOCALAPPDATA%\Programs\Graffitty` as the stable path.

### Update

```sh
gft self update
```

Updates the running server and reopens windows while terminals keep running. Use `gft self update --install-only` to switch later.

### Android

Download the APK from [Releases](https://github.com/graffitty/graffitty/releases).

### iOS

1. Install [TestFlight](https://apps.apple.com/app/testflight/id899247664) on your iPhone or iPad.
2. Open the [Graffitty invitation](https://testflight.apple.com/join/bhMwkkEg) on that device. Tap **Accept**, then **Install**.
3. If TestFlight asks for a code, skip the prompt and [open the invitation again](https://testflight.apple.com/join/bhMwkkEg).

### Remote server

Graffitty connects to its own server on the other computer. Either install it there:

```sh
curl -fsSL https://graffitty.com/install.sh | sh
gft server --set-password
gft server --listen 0.0.0.0:7183   # or its Tailscale IP
```

then add it in Graffitty: **Sessions (<img src="docs/images/menu/panels-top-left-github.svg" alt="" width="16" height="16">) → Servers… → Add server**.

Or set it up from your computer, using SSH to reach it:

```sh
gft remote connect user@remote-host
```

After login, the desktop app shows the remote session in the current window and saves the SSH destination under **Sessions (<img src="docs/images/menu/panels-top-left-github.svg" alt="" width="16" height="16">) → Servers…**. Graffitty reuses an existing remote installation. On a host without Graffitty, it installs the release for your client version and the remote OS and CPU. If the host cannot download the release, your computer uploads it over SSH. See [remote access](https://docs.graffitty.com/remote-access/).

### Plain `ssh` from a Graffitty terminal

Graffitty uses Ghostty, so remote computers need its terminfo. Run this once per remote; it installs to `~/.terminfo` there:

```sh
infocmp -x xterm-ghostty | ssh user@remote-host -- tic -x -
```

## Agent integration

To use agent status and graph orchestration, install the integration for each
agent you use. Install and sign in to the agent's own CLI first; Graffitty's
integration connects that CLI to your workspace.

For example, preview and apply Claude integration:

```sh
# claude, codex, agy, opencode, pi
gft integrate agent claude  # preview only
gft integrate agent claude --apply
gft integrate agent claude --status
```

For [Antigravity](https://docs.graffitty.com/agents/antigravity/), wrap the CLI with `alias agy='gft agent run agy'`.

See [agent integration](https://docs.graffitty.com/agents/agent-setup/) for provider details,
custom config locations and removal, and [the agent graph](https://docs.graffitty.com/agents/connect-agents/)
to connect agents and route their messages.

### Configure your workspace

- **Appearance and shortcuts:** [Client configuration](https://docs.graffitty.com/customize/configuration/)
  covers themes, effects, key bindings and menus.
- **Shell, fonts and navigation:** [Server configuration](https://docs.graffitty.com/customize/server-configuration/)
  covers settings shared by the clients connected to a session server.
- **Neovim and tmux:** [Navigation setup](https://docs.graffitty.com/customize/nvim-tmux-navigator/)
  connects editor splits, tmux panes and Graffitty panes.
- **Slack, Discord and Telegram:** [Chat integration setup](https://docs.graffitty.com/agents/chat-integrations/)
  explains credentials, destinations and graph send nodes.
- **Sessions and remote access:** Start with [sessions](https://docs.graffitty.com/everyday-use/sessions/) and
  [remote control](https://docs.graffitty.com/remote-access/).

## Contributing

### Building from source

See the [developer documentation](https://github.com/graffitty/graffitty/blob/main/docs/developers/index.md) for each platform.

#### DVC assets

There is no public DVC server. Download `graffitty-build-assets.zip` from the
[v0.0.21 release](https://github.com/graffitty/graffitty/releases/tag/v0.0.21)
and unzip it at the repository root:

```sh
unzip graffitty-build-assets.zip
```
