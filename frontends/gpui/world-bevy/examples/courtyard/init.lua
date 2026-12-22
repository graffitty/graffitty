-- Positions are in metres. The camera looks along -Z.
local sin = math.sin
local pi = math.pi
local SIDES = { -1, 1 }

---@param frame WorldFrame
---@param scene WorldScene
function update(frame, scene)
    local flight = frame.flight
    local height = 0.35 * sin(pi * flight)
    local deck = scene:surface("deck", { 0, height, -9 + 4 * flight })
    local spire_at = frame.mobile and 0.55 or 0.3
    for _, side in ipairs(SIDES) do
        local id = side < 0 and "west" or "east"
        local x = side * (1.7 + height)
        deck:prop(id, "tower.glb", { x, -0.3, 0 })
        -- Stream the spires later on mobile.
        if flight >= spire_at then
            deck:prop(id .. "-roof", "roof.glb", { x, 0.7, 0 })
        else
            scene:remove(id .. "-roof")
        end
    end
end
