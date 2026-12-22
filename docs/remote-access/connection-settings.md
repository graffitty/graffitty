# Remote connection settings

Configure these on the computer running your sessions.

## Listen on the right network

Open **Sessions (<img class="menu-icon" src="../images/menu/panels-top-left.svg" alt="" width="18" height="18">) → Remote Access Settings…** on the host. Choose **Enable remote access**, enter the **Listen IP address** and **Listen port**, then select **Save**.

Save applies the change immediately and records it in `[server.remote]` in the host’s
`remembered.toml`. Passwords stay separate. At startup, any keys you set in
`~/.config/graffitty/server.toml` override the saved address and port. Sharing stays off if either file disables it.
To turn it back on, enable it in the dialog and remove any explicit `enabled = false` from `server.toml`.

```toml
[remote]
enabled = true
bind_address = "127.0.0.1"
port = 7183
```

- `127.0.0.1` accepts local connections and SSH tunnels only.
- For a phone or tablet on the same Wi-Fi, use the host computer’s LAN IP for both the bind address and the server address on the mobile device.
- For Tailscale, run `tailscale ip -4` and use that computer's address.
- `enabled = true` starts sharing automatically.

Apply direct file edits with a [server restart](../customize/server-configuration.md#reload-server-configuration).
An unavailable address prevents sharing. Update the setting if its Tailscale address changes.

## Enter a server address

A bare hostname uses `ws://` on port **7183**. An explicit `wss://` address uses
TLS and defaults to **443**.

On desktop, enter `ssh://user@computer` to connect through OpenSSH. SSH and WebSocket addresses for the same computer have separate entries. Use **Sessions (<img class="menu-icon" src="../images/menu/panels-top-left.svg" alt="" width="18" height="18">)** to select a session after login. A saved SSH entry remembers your selection for the next connection.
Saved passwords enter the device credential store after successful login.

## Understand encryption

Terminal data and verification codes are encrypted after login, including over
`ws://`. OPAQUE verifies the password without sending the password itself.

On `ws://`, setup metadata and framing remain visible. Use trusted TLS,
Tailscale, or SSH for additional protection. Addresses, timing, and traffic sizes
can still be observable.

## Set up the server over SSH

```sh
gft remote connect user@computer
```

When you run this on your client computer, `gft` does the following:

1. **Log in over SSH.** OpenSSH checks the remote host key and authenticates your account using your usual SSH settings.
2. **Find Graffitty on the remote computer.** `gft` detects the OS and CPU and checks the installation. An existing installation is used as it is, whatever its version; to upgrade it, run `gft self update` on that computer. If the computer has no Graffitty, `gft` installs the release matching your client. If the host cannot download it, the client verifies the archive and uploads it over SSH. After a successful connect, `gft` remembers that computer's OS and Graffitty path in `remote-hosts.json` in its state folder, so the next connect starts the server in one SSH command. If that start fails, it checks the computer again.
3. **Find or start the Graffitty server.** An existing server keeps its live sessions. Through its authenticated local socket, `gft` asks it to open a private loopback listener on a free port. If no server is running, `gft` starts one first. You do not need to enable network access or restart an existing server.
4. **Read the connection details over SSH.** The remote server reports its listening port and, in temporary-password mode, its generated password. A manually configured password is omitted.
5. **Open the tunnel.** `gft` picks a free port on your client and runs `ssh -N -T -L 127.0.0.1:CLIENT_PORT:127.0.0.1:SERVER_PORT user@computer` with the actual port numbers. SSH listens on the client port. For each connection there, the SSH service on the remote computer opens a connection to its own server port. Only the SSH port needs to be reachable across the network.
6. **Show the session in Graffitty.** An existing desktop window displays the session. If the app is closed, it opens. The app connects to `ws://127.0.0.1:CLIENT_PORT` and performs Graffitty login through the tunnel. It uses the temporary password from step 4 when available. A manual password or required verification code still applies.

The command returns to your shell once the desktop accepts the connection. A background process monitors the tunnel and retries if it drops. With `--no-gui`, the command stays in the foreground until you stop it. Closing the client closes the tunnel and leaves remote shells running. A remote reboot ends those programs.

For a custom build, pass `--server-binary PATH` with a `gft` executable built for the destination. [SSH server deployment](../developers/build-and-run/remote-server.md)

For several hosts, pass their SSH aliases together:

```sh
gft remote connect build-server home-pc laptop
```

## Plain `ssh` from a Graffitty terminal

If you run `ssh user@remote-host` inside a terminal pane, install the Ghostty terminfo once on that host so shell programs recognize the terminal. This command writes to `~/.terminfo` on the remote host:

```sh
infocmp -x xterm-ghostty | ssh user@remote-host -- tic -x -
```
