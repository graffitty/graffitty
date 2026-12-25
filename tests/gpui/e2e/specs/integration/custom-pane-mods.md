# Pane mods of your own

Use a disposable home. Disable `pane-strip`, add a mod with `host = "pane"` that
shows `pane().pane` and counts clicks, and override `pane-header` with one that
fills the title with a colour and shows the number of `panes()`.

1. The pane's title area shows the mod's colour.
2. Point at the header, split the pane, and point again. The number of panes follows.
3. Zoom out. Each pane has the strip with its own pane ID.
4. Click one strip twice. Its count reaches 2, the other stays at 0, and the
   clicked pane is selected.
5. Drag the strip by a part that is not clickable. The pane moves with it, and
   the count stays.
6. Select the other pane, click the strip once more, and restart the app. The
   strip's pane is still the selected one.
