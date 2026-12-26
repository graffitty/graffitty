# Windows that follow another one

Run `uv run tests/gpui/e2e/windows.py HOST windows-that-follow`.

1. Drag Resource Monitor out of its dock. Its window belongs to the main window and asks for no taskbar button.
2. Hide the panels. The window hides and is not minimized. Shown again, it is where it was.
3. Drag its title and press Escape. It goes back.
4. Press its bottom right corner. Windows starts to resize it.
5. Drag a tab out. A window with the tab follows the pointer. Escape closes it and the tab stays; a release keeps it.

The case moves a stand-in pointer. Check a real mouse and the taskbar by hand.
