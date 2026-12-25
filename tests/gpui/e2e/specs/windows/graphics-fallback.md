# The next graphics driver

Run `uv run tests/gpui/e2e/windows.py HOST graphics-fallback`.

1. Start the app. It writes down that Direct3D drew.
2. Forget that and start with a Direct3D that crashes. The app starts again by itself.
3. It draws with the first driver that works, remembers which failed, and its terminal takes typing.

The crash is made up. Check the Retry message by hand: set `GRAFFITTY_E2E_GRAPHICS_CRASH=direct3d,vulkan,opengl,software` for the test build.
