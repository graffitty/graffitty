# Control-click menus in Overview

Use a temporary graph node, another local test session and a test browser page.
Check that the graph is editable for each press. Hold Control, press the left
button, then release Control before the button without dragging for menu checks.

1. Open the other session's context menu in Sessions and dismiss it with Escape.
2. Open a terminal link's menu and dismiss it with Escape. Check the URL was
   not opened. Command-click the link and verify exactly one request to open it.
3. Enable terminal mouse reporting. Hold Control through a click on a blank
   cell. Verify one unmodified right press and release in the program.
4. Open the page input's context menu and dismiss it with Escape. Check the
   page receives exactly one context click.

Capture each menu. The windowless app draws the browser menu itself. The test
uses the macOS button mapper and does not exercise physical AppKit input.
