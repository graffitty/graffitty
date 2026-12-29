# Capture a desktop demo

Open a disposable local workspace and use a trusted JSON file. The recorder
can switch tabs, create panes and type into a focused terminal. Check what
will be visible before sharing the images.

The recorder opens without requesting keyboard focus. The selected pane's
cursor looks active in the recording even when another app has focus.
Terminal focus reports and text input still follow the actual window focus.

Save this example as `demo.json`.

```json
{"version":1,"steps":[
  {"type":"wait","ms":500},
  {"type":"screenshot","name":"initial"},
  {"type":"action","action":"NewPaneRight"},
  {"type":"capture_sequence","frames":10,"interval_ms":50,"prefix":"split"}
]}
```

Run the desktop executable with a new output folder.

```sh
mkdir frames
graffitty --record-script="$PWD/demo.json" --record-output="$PWD/frames"
```

Inspect the PNG files and `recording.json` in `frames`. Capture requires
Metal or wgpu. The interval sets a minimum delay between captures.

## Type into a pane from the command line

Use this when you record with your own screen recorder. It types into the pane
you start it from, one second later:

```sh
(sleep 1; "$GRAFFITTY_BIN" internal terminal demo-type --text 'echo hello' --interval-ms 60; \
 "$GRAFFITTY_BIN" terminal press Enter) > /tmp/graffitty-demo.log 2>&1 &
```

`terminal press` accepts named keys and Ctrl, Alt, Shift or Meta chords, such as
`Ctrl+u`. Add `--no-effects` to send a key without a typing effect.

## Optional: run the shell in a container

A container gives every take the same prompt and files. Start one, then make it
the terminal's shell in `server.toml`:

```sh
docker run -d --name demo-shell <image> sleep infinity   # or: podman run …
```

```toml
[terminal]
shell = ["docker", "exec", "-it", "demo-shell", "zsh"]    # or: "podman"
```

The image needs the shell and the tools your demo shows. Remove the container
with `docker rm -f demo-shell` when you are done.
