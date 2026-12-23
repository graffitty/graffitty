# Configuration files at startup

The case runs on macOS; Windows is not covered.

Shell/environment and actual font ownership belong to `server.toml`; Graffitty
presentation overlays configure FPS, world and gap. `client.toml` unbinds an action with
an empty `[bindings]` array; [input-routing](../integration/input-routing.md) checks that the
key then reaches the terminal. Do not introduce a second binding-map schema. Use only isolated
config/state directories.

`--check-config` must apply the automatic file before both explicit overlays, preserving unrelated nested fields and treating null bindings as unbindings. `--no-config` must omit only the automatic file. Source-relative paths must resolve correctly, and literal environment values must not execute. Invalid syntax, unknown keys, invalid values, missing font files and capability overrides must return clear errors without creating a session owner.

The first real shell must report the configured working directory and exact literal environment value from a child process. Its original PID and configured font/FPS values must be established at startup. A subsequent split must honor the new-tab gap/default font. Look at `configured-startup` for readable terminal titles/text, coherent pane bounds and the expected Bistro scene. The configuration files must stay unchanged.
