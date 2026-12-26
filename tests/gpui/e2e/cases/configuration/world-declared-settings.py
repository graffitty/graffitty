"""A Lua world's own settings: declared in world.json, set in client.toml and
from the menu, read in Lua, and remembered.

GPUI only: it has no shared scenario."""
import json
import shutil

from harness import ROOT

MANIFEST = {
    "id": "garden", "name": "Garden", "version": "1.0.0", "engines": {"graffitty": "*"},
    "settings": {
        "camera.distance": {"type": "number", "default": 4, "min": 2, "max": 9},
        "side": {"type": "string", "default": "middle", "choices": ["middle", "left"]},
    },
}
SCRIPT = """local settings = world.settings
local distance = settings.camera.distance
function settings_changed(key)
    if key == "camera.distance" then distance = settings.camera.distance end
end
function update(frame, scene)
    local x = settings.side == "left" and -1 or 0
    scene:prop("tower", "tower.glb", {0, 0, 0})
    scene:camera({eye = {x, 1, distance}, target = {x, 1, 0}, fov_y = 1.0})
end
"""


def entry(label, setting, value):
    return f'[[menu.items]]\nlabel = "View::{label}"\naction = "SetWorldSetting"\nworld = "garden"\nsetting = "{setting}"\nvalue = {value}\n'


BASE = '[effects]\nprofile = "off"\n[terminal.background]\ncolor = "#101418"\nalpha = 0.3\n[world]\nruntime_dirs = ["worlds"]\npath = "garden"\n'
MENU = entry("Far", "camera.distance", 9) + entry("Too far", "camera.distance", 50) + entry("Left side", "side", '"left"')
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    eye = lambda: (t.state()["camera"] or {}).get("eye")
    at = lambda x, z: (e := eye()) and abs(e[0] - x) < .01 and abs(e[2] - z) < .01

    def tower():
        """The share of the workspace the green tower fills."""
        part = list(t.pixels(t.capture(shrink=4), t.state()["area"]).getdata())
        return sum(g > r + 25 and g > b + 25 for r, g, b in part) / len(part)
    warned = lambda part: any(part in m["text"] for m in t.messages())

    folder = t.home / "config/graffitty/worlds/garden"
    folder.mkdir(parents=True)
    (folder / "world.json").write_text(json.dumps(MANIFEST))
    (folder / "init.lua").write_text(SCRIPT)
    shutil.copy(ROOT / "frontends/gpui/world-bevy/examples/courtyard/tower.glb", folder)
    t.relaunch(BASE + MENU, video=True)
    if t.state()["world"] != "garden":
        t.menu("Garden")
        t.wait(lambda: t.state()["world"] == "garden", "The world opens", 30)
    t.settle()

    t.say("Defaults")
    t.wait(lambda: at(0, 4), "The camera stands at the declared default distance")
    t.wait(lambda: tower() > .02, "The tower shows behind the terminal")
    t.settle()
    near = tower()
    t.shot("default")

    t.say("Change settings from the menu")
    t.menu("Far")
    t.wait(lambda: at(0, 9), "The camera moves at once")
    t.settle()
    t.check(0 < tower() < near / 2, "The tower looks smaller from there")
    t.shot("far")
    t.menu("Left side")
    t.wait(lambda: at(-1, 9), "A choice applies too, and the distance stays")

    t.say("A value outside the limits")
    t.allow_message("was not applied")
    t.menu("Too far")
    t.wait(lambda: warned("must be between 2 and 9"), "A message names the limits")
    t.check(at(-1, 9), "The camera stays")

    t.say("Restart")
    t.relaunch(BASE + MENU, video=True)
    t.wait(lambda: at(-1, 9), "Both choices are remembered", 30)
    t.relaunch(BASE + "[worlds.garden.camera]\ndistance = 6\n" + MENU, video=True)
    t.wait(lambda: at(-1, 6), "client.toml wins over the remembered distance", 30)

    t.say("An unknown key")
    t.allow_message("Invalid [worlds.garden] settings")
    t.relaunch(BASE + "[worlds.garden.camera]\ndistanse = 6\n" + MENU, video=True)
    t.wait(lambda: warned("Unknown setting worlds.garden.camera.distanse"), "A message names the unknown key", 30)
    t.wait(lambda: at(0, 4), "The world keeps its defaults")
