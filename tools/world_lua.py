"""Emit the Lua entry point alongside a landscape's camera and mesh.

The LuaLS annotations are inline, so init.lua type-checks on its own. The
shared names from crates/world-script/src/world.lua ship inside the app, not
in the world folder; init.lua uses them only when a sibling .lua file in the
folder defines all of them.
"""

import json
import re

VEC3 = "[number, number, number]"
SHARED = ("Vec3", "WorldFrame", "WorldScene")
INLINE = {
    "Vec3": VEC3,
    "WorldFrame": "{flight: number}",
    "WorldScene": (
        "{load: fun(self: table, id: string, asset: string), "
        f"camera: fun(self: table, pose: {{eye: {VEC3}, target: {VEC3}, fov_y: number}})}}"
    ),
}
DEFINITION = re.compile(r"^---@(?:alias|class)\s+(\w+)", re.MULTILINE)


def shared_types(folder):
    """Whether the folder's other .lua files define every SHARED name."""
    defined = set()
    for path in folder.glob("*.lua"):
        if path.name != "init.lua" and path.is_file():
            defined.update(DEFINITION.findall(path.read_text(errors="replace")))
    return defined.issuperset(SHARED)


def write_world_lua(folder, world_id):
    camera = json.loads((folder / "camera.json").read_text())
    # Validate the exported pose before publishing init.lua.
    json.dumps([camera[key] for key in ("eye", "target", "fov_y")], allow_nan=False)
    types = {name: name for name in SHARED} if shared_types(folder) else INLINE
    vec3, frame, scene = (types[name] for name in SHARED)
    source = f"""---@type {{eye: {vec3}, target: {vec3}, fov_y: number}}
local camera = world.configure(world.read_json("camera.json"))
local eye, target = camera.eye, camera.target

---@param frame {frame} flight runs from 0 to 1
---@param scene {scene}
function update(frame, scene)
    scene:load("landscape", {json.dumps(world_id + ".mesh")})
    local t = 1 - frame.flight
    ---@type {vec3}
    local position = {{0, 0, 0}}
    for i = 1, 3 do
        position[i] = eye[i] + (eye[i] - target[i]) * 0.12 * t * t
    end
    scene:camera({{eye = position, target = target, fov_y = camera.fov_y}})
end
"""
    (folder / "init.lua").write_text(source)
