-- Mobile-first world example: a drifting ferry surface carrying mounted props
-- along a custom swooping arrival flight path.
--
-- - Mobile (`frame.mobile == true`) stays within the single-slot streaming queue:
--   loads only the shared hull mesh at departure, brings in a single roof detail
--   closer to arrival, and uses gentler roll with a portrait-friendly vertical FOV.
-- - Paths, easing, surface motion and camera banking live directly in small,
--   readable Lua.

local sin = math.sin

local deck_path = world.path({
    { -1.6, -0.4, -10.5 },
    { 0.0, 0.2, -7.5 },
    { 1.2, 0.0, -5.2 },
}, { curve = "catmull", ease = "in_out_sine" })

local flight_camera = world.path({
    { at = 0.0, eye = { -3.2, 2.4, 1.5 }, target = { -1.2, -0.2, -10.0 }, roll = 0.08 },
    { at = 0.55, eye = { 2.2, 1.4, -1.8 }, target = { 0.0, 0.3, -7.2 }, roll = -0.1 },
    { at = 1.0, eye = { 0.0, 0.7, 0.2 }, target = { 0.8, 0.1, -5.2 }, roll = 0.0 },
}, { curve = "catmull", ease = "smoothstep" })

---@param frame WorldFrame
---@param scene WorldScene
function update(frame, scene)
    local t = frame.flight
    local mobile = frame.mobile
    local bob = sin(frame.time * 1.4) * (mobile and 0.06 or 0.12)
    local deck = deck_path:sample(t)

    -- Moving surface: mounted props ride its position and gentle sway automatically.
    local ferry = scene:surface("ferry", {
        position = { deck.position[1], deck.position[2] + bob, deck.position[3] },
        rotation = { bob * 0.35, deck.heading * 0.25, -bob * 0.5 },
    })

    ferry:prop("hull-west", "tower.glb", { -1.3, -0.2, 0.0 })
    ferry:prop("hull-east", "tower.glb", { 1.3, -0.2, 0.0 })

    local detail_at = mobile and 0.6 or 0.3
    if t >= detail_at then
        ferry:prop("cabin-west", "roof.glb", { -1.3, 0.8, 0.0 })
        if not mobile then
            ferry:prop("cabin-east", "roof.glb", { 1.3, 0.8, 0.0 })
        else
            scene:remove("cabin-east")
        end
    else
        scene:remove("cabin-west")
        scene:remove("cabin-east")
    end

    local cam = flight_camera:sample(t)
    scene:camera({
        eye = cam.eye,
        target = cam.target,
        roll = mobile and cam.roll * 0.5 or cam.roll,
        fov_y = mobile and 0.92 or 0.78,
    })
end
