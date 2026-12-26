---@alias Vec3 [number, number, number]
---@class WorldFrame
---@field time number Elapsed seconds
---@field dt number Seconds since the previous update
---@field flight number Flight progress from 0 to 1
---@field mobile boolean
---@field ready string[] Loaded node IDs at the start of this frame

---@class SurfacePose
---@field position Vec3
---@field rotation? Vec3 XYZ radians
---@field scale? Vec3

---@class CameraPose
---@field eye Vec3
---@field target Vec3
---@field roll? number
---@field fov_y? number Vertical field of view in radians

---@class CameraPoint
---@field at? number Normalized time. Closed paths repeat after one unit.
---@field eye Vec3
---@field target? Vec3
---@field roll? number
---@field fov_y? number

---@class PathOptions
---@field curve? "linear"|"catmull"
---@field closed? boolean
---@field ease? "linear"|"smoothstep"|"in_out_cubic"|"out_cubic"|"in_out_sine"|fun(t:number):number
---@field bank? number

---@class MovementSample
---@field position Vec3
---@field tangent Vec3
---@field heading number
---@field pitch number

---@class MovementPath
---@field length integer
---@field sample fun(self:MovementPath, t:number):MovementSample

---@class CameraSample: CameraPose
---@field roll number
---@field tangent Vec3

---@class CameraPath
---@field length integer
---@field sample fun(self:CameraPath, t:number):CameraSample

-- Author-facing LuaJIT 5.1 world prelude (`world`) and per-tick entrypoint
-- (`__world_tick(frame)`). Pure Lua math only; returns Command tables directly
-- to the host's mlua serde layer.

local floor = math.floor
local sqrt = math.sqrt
local cos = math.cos
local asin = math.asin
local atan2 = math.atan2
local pi = math.pi
local huge = math.huge
local type = type
local error = error
local select = select
local pairs = pairs
local setmetatable = setmetatable

local function is_finite(x)
    return type(x) == "number" and x == x and x ~= huge and x ~= -huge
end

local function clamp(x, lo, hi)
    if x < lo then
        return lo
    end
    if x > hi then
        return hi
    end
    return x
end

local function lerp(a, b, t)
    return a + (b - a) * t
end

local function vec3(v, name)
    if type(v) ~= "table"
        or #v ~= 3
        or not is_finite(v[1])
        or not is_finite(v[2])
        or not is_finite(v[3])
    then
        error(name .. " must be a finite {x, y, z} table", 3)
    end
    return { v[1], v[2], v[3] }
end

local function mix(a, b, t)
    if type(a) == "table" and type(b) == "table" then
        local p = vec3(a, "a")
        local q = vec3(b, "b")
        return {
            lerp(p[1], q[1], t),
            lerp(p[2], q[2], t),
            lerp(p[3], q[3], t),
        }
    end
    return lerp(a, b, t)
end

local ease = {
    linear = function(t)
        return clamp(t, 0, 1)
    end,
    smoothstep = function(t)
        local u = clamp(t, 0, 1)
        return u * u * (3 - 2 * u)
    end,
    in_out_cubic = function(t)
        local u = clamp(t, 0, 1)
        if u < 0.5 then
            return 4 * u * u * u
        end
        local k = -2 * u + 2
        return 1 - (k * k * k) * 0.5
    end,
    out_cubic = function(t)
        local k = 1 - clamp(t, 0, 1)
        return 1 - k * k * k
    end,
    in_out_sine = function(t)
        return -(cos(pi * clamp(t, 0, 1)) - 1) * 0.5
    end,
}

local function resolve_ease(spec)
    if spec == nil then
        return ease.linear
    end
    if type(spec) == "function" then
        return spec
    end
    if type(spec) == "string" and ease[spec] ~= nil then
        return ease[spec]
    end
    error("unknown ease: " .. tostring(spec), 3)
end

local function catmull(p0, p1, p2, p3, u)
    local u2 = u * u
    local u3 = u2 * u
    ---@type number[]
    local out = { 0, 0, 0 }
    ---@type number[]
    local tan = { 0, 0, 0 }
    for i = 1, 3 do
        local a = 2 * p1[i]
        local b = -p0[i] + p2[i]
        local c = 2 * p0[i] - 5 * p1[i] + 4 * p2[i] - p3[i]
        local d = -p0[i] + 3 * p1[i] - 3 * p2[i] + p3[i]
        out[i] = 0.5 * (a + b * u + c * u2 + d * u3)
        tan[i] = 0.5 * (b + 2 * c * u + 3 * d * u2)
    end
    return out, tan
end

local function normalize(v, fallback)
    local len = sqrt(v[1] * v[1] + v[2] * v[2] + v[3] * v[3])
    if len > 1e-6 then
        local inv = 1 / len
        return { v[1] * inv, v[2] * inv, v[3] * inv }
    end
    return { fallback[1], fallback[2], fallback[3] }
end

local function eval_curve(points, seg, u, curve, closed)
    local n = #points
    local next_idx = closed and ((seg % n) + 1) or (seg < n and (seg + 1) or n)
    if curve == "linear" or n < 3 then
        local a = points[seg]
        local b = points[next_idx]
        return { lerp(a[1], b[1], u), lerp(a[2], b[2], u), lerp(a[3], b[3], u) },
            { b[1] - a[1], b[2] - a[2], b[3] - a[3] }
    end
    local p0 = closed and points[((seg - 2) % n) + 1] or points[seg > 1 and (seg - 1) or 1]
    local p1 = points[seg]
    local p2 = points[next_idx]
    local p3 = closed and points[((seg + 1) % n) + 1] or points[seg + 2 <= n and (seg + 2) or n]
    return catmull(p0, p1, p2, p3, u)
end

---@class WorldPath
---@field length integer
---@field _closed boolean
---@field _times number[]
---@field _eyes Vec3[]
---@field _targets Vec3[]
---@field _rolls number[]
---@field _fovs number[]
---@field _ease fun(t:number):number
---@field _bank number
---@field _curve string
---@field _is_camera boolean
---@field _has_targets boolean
---@field _has_fov boolean
local Path = {}
local PathMT = { __index = Path }

function Path:sample(raw_t)
    local n = self.length
    local closed = self._closed
    local t0 = closed and (raw_t % 1) or clamp(raw_t, 0, 1)
    local t = self._ease(t0)
    local seg = 1
    ---@type number
    local u = 0
    local times = self._times
    if closed and not self._is_camera then
        local scaled = t * n
        local fl = floor(scaled)
        seg = (fl % n) + 1
        u = scaled - fl
    elseif closed and (t < times[1] or t >= times[n]) then
        -- The last segment can straddle zero when the first key is delayed.
        seg = n
        local first, last = assert(times[1]), assert(times[n])
        local wrapped = t < first and t + 1 or t
        u = (wrapped - last) / (1 + first - last)
    else
        if t <= times[1] then
            seg = 1
            u = 0
        elseif t >= times[n] then
            seg = n - 1
            u = 1
        else
            for i = 1, n - 1 do
                if t <= times[i + 1] then
                    seg = i
                    local a, b = assert(times[i]), assert(times[i + 1])
                    u = (t - a) / (b - a)
                    break
                end
            end
        end
    end

    local eyes = self._eyes
    local curve = self._curve
    local pos, raw_tan = eval_curve(eyes, seg, u, curve, closed)
    local dir = normalize(raw_tan, { 0, 0, -1 })
    if not self._is_camera then
        return {
            position = pos,
            tangent = dir,
            heading = atan2(dir[1], -dir[3]),
            pitch = asin(clamp(dir[2], -1, 1)),
        }
    end

    local next_idx = closed and ((seg % n) + 1) or (seg < n and (seg + 1) or n)
    local target
    if self._has_targets then
        target = eval_curve(self._targets, seg, u, curve, closed)
    else
        target = { pos[1] + dir[1], pos[2] + dir[2], pos[3] + dir[3] }
    end

    local rolls = self._rolls
    local roll = lerp(rolls[seg], rolls[next_idx], u)
    local bank = self._bank
    if bank ~= 0 then
        local _, ahead_tan = eval_curve(eyes, seg, clamp(u + 0.02, 0, 1), curve, closed)
        local dir_ahead = normalize(ahead_tan, dir)
        local turn = dir[1] * dir_ahead[3] - dir[3] * dir_ahead[1]
        roll = clamp(roll + turn * bank * 25, -pi, pi)
    end

    local out = { eye = pos, target = target, roll = roll, tangent = dir }
    if self._has_fov then
        local fovs = self._fovs
        local f0 = fovs[seg] ~= nil and fovs[seg] or fovs[next_idx]
        local f1 = fovs[next_idx] ~= nil and fovs[next_idx] or fovs[seg]
        if f0 ~= nil and f1 ~= nil then
            out.fov_y = lerp(f0, f1, u)
        end
    end
    return out
end

local function path(waypoints, opts)
    if type(waypoints) ~= "table" or #waypoints < 2 then
        error("world.path requires at least 2 waypoints", 2)
    end
    opts = opts or {}
    local n = #waypoints
    local closed = opts.closed and true or false
    local curve = opts.curve
    if curve == nil then
        curve = n >= 3 and "catmull" or "linear"
    end
    if curve ~= "catmull" and curve ~= "linear" then
        error("curve must be 'catmull' or 'linear'", 2)
    end
    local ease_fn = resolve_ease(opts.ease)
    local bank = is_finite(opts.bank) and opts.bank or 0

    local first = waypoints[1]
    if type(first) ~= "table" then
        error("world.path waypoints must be tables", 2)
    end
    local is_camera = first.eye ~= nil or first[1] == nil

    local times = {}
    local eyes = {}
    local targets = {}
    local rolls = {}
    local fovs = {}
    local has_targets = false
    local has_fov = false

    for i = 1, n do
        local wp = waypoints[i]
        local default_at = closed and ((i - 1) / n) or ((i - 1) / (n - 1))
        if is_camera then
            if type(wp) ~= "table" or wp[1] ~= nil then
                error("camera path waypoints must be key-value tables", 2)
            end
            times[i] = wp.at ~= nil and wp.at or default_at
            eyes[i] = vec3(wp.eye, "eye")
            if wp.target ~= nil then
                targets[i] = vec3(wp.target, "target")
                has_targets = true
            end
            local r = wp.roll ~= nil and wp.roll or 0
            if not is_finite(r) then
                error("roll must be finite", 2)
            end
            rolls[i] = r
            if wp.fov_y ~= nil then
                if not is_finite(wp.fov_y) then
                    error("fov_y must be finite", 2)
                end
                fovs[i] = wp.fov_y
                has_fov = true
            end
        else
            times[i] = default_at
            eyes[i] = vec3(wp, "waypoint")
        end
        if not is_finite(times[i]) or (i > 1 and times[i] <= times[i - 1]) then
            error("waypoint times must be strictly ascending", 2)
        end
    end

    if closed and (times[1] < 0 or times[n] > 1 or times[n] - times[1] >= 1) then
        error("closed path times must fit within one cycle and leave time to return", 2)
    end

    if is_camera and has_targets then
        for i = 1, n do
            if targets[i] == nil then
                error("all camera waypoints must specify target when any does", 2)
            end
        end
    end

    return setmetatable({
        length = n,
        _closed = closed,
        _curve = curve,
        _ease = ease_fn,
        _bank = bank,
        _is_camera = is_camera,
        _times = times,
        _eyes = eyes,
        _targets = targets,
        _rolls = rolls,
        _fovs = fovs,
        _has_targets = has_targets,
        _has_fov = has_fov,
    }, PathMT)
end

-- Per-tick scene builder and surface handle.
---@class WorldSurface
---@field id string
---@field _scene WorldScene
local Surface = {}
local SurfaceMT = { __index = Surface }

---@class WorldScene
---@field _list table[]
---@field _ready string[]
local Scene = {}
local SceneMT = { __index = Scene }

local function emit(scene, cmd)
    local list = scene._list
    list[#list + 1] = cmd
end

---@param prop_id string
---@param asset string
---@param offset Vec3?
---@return WorldSurface
function Surface:prop(prop_id, asset, offset)
    emit(self._scene, { op = "load", id = prop_id, asset = asset })
    emit(self._scene, { op = "mount", id = prop_id, surface = self.id, offset = offset })
    return self
end

---@param prop_id string
---@param offset Vec3?
---@return WorldSurface
function Surface:mount(prop_id, offset)
    emit(self._scene, { op = "mount", id = prop_id, surface = self.id, offset = offset })
    return self
end

---@param id string
---@param asset string
---@return WorldScene
function Scene:load(id, asset)
    emit(self, { op = "load", id = id, asset = asset })
    return self
end

---@param id string
---@param position Vec3
---@return WorldScene
function Scene:place(id, position)
    emit(self, { op = "place", id = id, position = position })
    return self
end

---@param id string
---@param asset string
---@param position Vec3?
---@return WorldScene
function Scene:prop(id, asset, position)
    emit(self, { op = "load", id = id, asset = asset })
    if position ~= nil then
        emit(self, { op = "place", id = id, position = position })
    end
    return self
end

---@param id string
---@param pose Vec3|SurfacePose
---@return WorldSurface
function Scene:surface(id, pose)
    if type(pose) ~= "table" then
        error("surface pose must be a {x, y, z} or { position = ... } table", 2)
    end
    local cmd
    if pose[1] ~= nil then
        cmd = { op = "surface", id = id, position = pose }
    else
        cmd = {
            op = "surface",
            id = id,
            position = pose.position,
            rotation = pose.rotation,
            scale = pose.scale,
        }
    end
    emit(self, cmd)
    return setmetatable({ id = id, _scene = self }, SurfaceMT)
end

---@param id string
---@param surface string
---@param offset Vec3?
---@return WorldScene
function Scene:mount(id, surface, offset)
    emit(self, { op = "mount", id = id, surface = surface, offset = offset })
    return self
end

---@param pose CameraPose
---@return WorldScene
function Scene:camera(pose)
    if type(pose) ~= "table" then
        error("camera pose must be a table", 2)
    end
    emit(self, {
        op = "camera",
        eye = pose.eye,
        target = pose.target,
        roll = pose.roll,
        fov_y = pose.fov_y,
    })
    return self
end

---@param id string
---@return WorldScene
function Scene:remove(id)
    emit(self, { op = "remove", id = id })
    return self
end

---@param ... table
---@return WorldScene
function Scene:push(...)
    for i = 1, select("#", ...) do
        emit(self, select(i, ...))
    end
    return self
end

---@return table[]
function Scene:commands()
    local out = self._list
    self._list = {}
    return out
end

---Check the frame snapshot. Loading continues on the host while Lua yields.
---@param id string
---@return boolean
function Scene:ready(id)
    for _, loaded in ipairs(self._ready) do
        if loaded == id then return true end
    end
    return false
end

---@class WorldPixelSize
---@field width integer
---@field height integer

---@class WorldDevice
---@field model? string Product model or machine identifier
---@field form_factor "desktop"|"phone"|"tablet"|"mobile"
---@field viewport? WorldPixelSize Window at startup
---@field display? WorldPixelSize Display at startup
---@field scale? number Pixels per logical unit
---@field platform string Target OS
---@field arch string Target CPU architecture
---@field mobile boolean Mobile rendering profile

world = {
    ---@type WorldDevice
    device = {},
    ---The settings world.json declares: `settings.fog.density` for `fog.density`.
    ---Define `settings_changed(key)` to hear about changes; the table is already updated.
    ---@type table<string, any>
    settings = {},
    ease = ease,
    clamp = clamp,
    mix = mix,
    ---@type (fun(points:Vec3[], opts?:PathOptions):MovementPath)|(fun(points:CameraPoint[], opts?:PathOptions):CameraPath)
    path = path,
}

---@param frame WorldFrame
function __world_tick(frame)
    local fn = update
    if type(fn) ~= "function" then
        error("world script must define function update(frame, scene)")
    end
    local scene = setmetatable({ _list = {}, _ready = frame.ready }, SceneMT)
    local returned = fn(frame, scene)
    if returned == nil then
        return scene._list
    end
    if type(returned) ~= "table" then
        return returned
    end
    local list = scene._list
    local n = #list
    local rlen = #returned
    local count = 0
    for k in pairs(returned) do
        if type(k) ~= "number" or k < 1 or k > rlen or floor(k) ~= k then
            error("world commands must be an array")
        end
        count = count + 1
    end
    if count ~= rlen then
        error("world commands cannot contain holes")
    end
    for i = 1, rlen do
        n = n + 1
        list[n] = returned[i]
    end
    return list
end
