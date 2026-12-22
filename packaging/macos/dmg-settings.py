"""Finder layout for the Graffitty drag installer."""
from pathlib import Path

app = Path(defines["app"])  # supplied by dmgbuild
files = [str(app)]
symlinks = {"Applications": "/Applications"}
icon = str(app / "Contents/Resources/Graffitty.icns")
window_rect = ((140, 140), (660, 360))
icon_size = 120
icon_locations = {"Graffitty.app": (165, 155), "Applications": (495, 155)}
format = "UDZO"
