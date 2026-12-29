# Per-window launch overrides

Launch with `--no-tabfx --render-scale=0.5 --motion-render-scale=1 --no-focus-skip`.
Switch tabs in Flat 3D and Flat 2D. Check the tab effect stays off after a world
change, and both effective scenery scales are 0.5.

In a world with moving scenery, leave the pointer still and switch to another
application. After 750 ms the scenery keeps moving. Check that disabled
weather stays off. Launch a second window without flags and check that it
uses its own tab effect and scenery settings.
