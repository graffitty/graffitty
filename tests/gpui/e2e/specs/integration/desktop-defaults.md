Use only the fixture's temporary profile directories, local HTTP server and loopback
listener; only the test-owned native popup receives input. Do not open an existing
user's chromium profile.

Require the exact random marker after the actual chromium process closes and
reopens with the default profile. The strict IndexedDB commit must run in
Chromium through CDP; copying profile files or inspecting preferences is not
substitute evidence. Explicit empty profiles must start empty on both creations;
an explicit alternate profile must not change the default profile's contents.

Require the declared headless startup to leave its listener closed. Explicit
enable must accept loopback connections and disable must stop accepting them,
while the original terminal PID survives. This is not acceptance of interactive
automatic startup or remote-host profile isolation; those scopes stay separate.

Look at `persistent-profile-reopened` and `remote-settings`. Check that
the page shows the kept `PROFILE_…` marker and the settings
controls are readable, without a local profile field or Save profile button;
the profile default belongs in server.toml. Note clipped or unreachable
controls as failures even if state assertions pass.
