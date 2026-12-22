-- Resume once per frame. The host keeps rendering while the tower loads.
---@async
---@param frame WorldFrame
---@param scene WorldScene
local function build(frame, scene)
    scene:prop("tower", "tower.glb", { 0, 0, -8 })
    repeat
        -- Every frame has a fresh command list.
        frame, scene = coroutine.yield()
    until scene:ready("tower") and frame.flight >= 0.6
    scene:prop("roof", "roof.glb", { 0, 1, -8 })
end

local task = coroutine.create(build)

---@param frame WorldFrame
---@param scene WorldScene
function update(frame, scene)
    if coroutine.status(task) ~= "dead" then
        local ok, err = coroutine.resume(task, frame, scene)
        if not ok then error(err) end
    end
end
