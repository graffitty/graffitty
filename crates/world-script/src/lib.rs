//! Each world has a persistent LuaJIT state. Load external packs with
//! [`WorldScript::from_imported_source`]. Trusted scripts can use files and processes.
//!
//! Each world is bounded: startup and every `update` get an instruction
//! budget, and the state has a memory limit. A runaway script fails with an
//! error instead of freezing the window. The JIT stays off, because LuaJIT
//! never runs instruction hooks inside compiled loops.
//!
//! Known limits of the LuaJIT hook:
//! - A budget error ends the coroutine it hits. LuaJIT cannot yield from a
//!   hook, so a task resumed once per frame stays dead after that frame.
//! - One long C call (a string pattern over a huge string, blocking `io` or
//!   `os`) runs to completion; only Lua instructions are counted.
//! - The memory limit counts garbage. LuaJIT has no emergency collection, so
//!   a world whose live data nears half the limit can fail on churn.
use graffitty_world_core::{Command, Frame, settings::{Value as Setting, Values}};
use mlua::{Error, Function, HookTriggers, Lua, LuaSerdeExt, Result, Table, VmState, chunk::ChunkMode};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

mod world_files;

/// Snapshot supplied by the frontend before Lua runs. Validation may run without a window.
#[derive(Clone, Debug, Default)]
pub struct Device {
    pub mobile: bool,
    pub model: Option<String>,
    pub tablet: Option<bool>,
    pub viewport: Option<[u32; 2]>,
    pub display: Option<[u32; 2]>,
    pub scale: Option<f32>,
    /// The world's declared settings, read as `world.settings`.
    pub settings: Values,
}

impl Device {
    pub fn new(mobile: bool) -> Self {
        Self { mobile, ..Self::default() }
    }

    fn install(&self, lua: &Lua, env: &Table) -> Result<()> {
        let device = lua.create_table()?;
        device.raw_set("platform", std::env::consts::OS)?;
        device.raw_set("arch", std::env::consts::ARCH)?;
        device.raw_set("mobile", self.mobile)?;
        device.raw_set("model", self.model.as_deref())?;
        let form = match (self.mobile, self.tablet) {
            (false, _) => "desktop",
            (true, Some(true)) => "tablet",
            (true, Some(false)) => "phone",
            (true, None) => "mobile",
        };
        device.raw_set("form_factor", form)?;
        device.raw_set("scale", self.scale)?;
        for (name, dimensions) in [("viewport", self.viewport), ("display", self.display)] {
            if let Some([width, height]) = dimensions {
                let size = lua.create_table()?;
                size.raw_set("width", width)?;
                size.raw_set("height", height)?;
                device.raw_set(name, size)?;
            }
        }
        env.raw_get::<Table>("world")?.raw_set("device", device)
    }
}

/// How much work one world may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Lua instructions for `world.lua` and the world's top-level code.
    pub startup_instructions: u64,
    /// Lua instructions for one `update` call.
    pub update_instructions: u64,
    /// Bytes the Lua state may hold.
    pub memory_bytes: usize,
}

impl Default for Limits {
    /// Far above what a world needs per frame, low enough that a runaway
    /// loop fails within about a second even on a phone.
    fn default() -> Self {
        Self { startup_instructions: 250_000_000, update_instructions: 25_000_000, memory_bytes: 128 << 20 }
    }
}

/// Instructions between budget checks.
const STEP: u32 = 1_000;

/// Installed before any other code: interrupted work stays interrupted.
/// `pcall`, `xpcall` and `coroutine.resume` re-raise a spent budget instead
/// of returning it as a value; their other results pass through unchanged.
/// `jit.on` keeps the JIT off instead of failing a world that asks for it.
const GUARD: &str = r#"
local exhausted = ...
local raw_pcall, raw_xpcall, raw_resume, raw_error = pcall, xpcall, coroutine.resume, error
local function checked(ok, ...)
    if not ok and exhausted() then raw_error((...), 0) end
    return ok, ...
end
pcall = function(...) return checked(raw_pcall(...)) end
xpcall = function(...) return checked(raw_xpcall(...)) end
coroutine.resume = function(...) return checked(raw_resume(...)) end
jit.off()
jit.on = function() end
"#;

/// No fallback to the VM globals. Keep the string method lookup on the
/// same allowlist as direct calls. Each imported world has its own VM.
const IMPORT_ENV: &str = r#"
local strings = {
    byte=string.byte, char=string.char, len=string.len, lower=string.lower,
    reverse=string.reverse, sub=string.sub, upper=string.upper,
}
getmetatable("").__index = strings
return {
    world=world, assert=assert, error=error, ipairs=ipairs, pairs=pairs,
    next=next, select=select, tonumber=tonumber, tostring=tostring, type=type,
    string=strings,
    table={insert=table.insert, remove=table.remove, concat=table.concat},
    math={
        abs=math.abs, acos=math.acos, asin=math.asin, atan=math.atan,
        atan2=math.atan2, ceil=math.ceil, cos=math.cos, cosh=math.cosh,
        deg=math.deg, exp=math.exp, floor=math.floor, fmod=math.fmod,
        huge=math.huge, log=math.log, log10=math.log10, max=math.max,
        min=math.min, modf=math.modf, pi=math.pi, pow=math.pow, rad=math.rad,
        random=math.random, sin=math.sin, sinh=math.sinh, sqrt=math.sqrt,
        tan=math.tan, tanh=math.tanh,
    },
}
"#;

/// The running call's remaining budget, in hook steps.
#[derive(Default)]
struct Budget {
    steps: AtomicU64,
    update: AtomicBool,
    exhausted: AtomicBool,
}

impl Budget {
    fn start(&self, update: bool, instructions: u64) {
        self.update.store(update, Relaxed);
        self.steps.store(instructions.div_ceil(STEP.into()), Relaxed);
        self.exhausted.store(false, Relaxed);
    }

    fn spend(&self) -> bool {
        self.steps.fetch_update(Relaxed, Relaxed, |steps| steps.checked_sub(1)).is_ok()
    }

    fn fail(&self, message: String) -> Error {
        self.exhausted.store(true, Relaxed);
        Error::runtime(message)
    }

    fn update(&self) -> bool {
        self.update.load(Relaxed)
    }
}

/// Snapshot raw entries only. Limit expanded size too, since many table
/// entries can reference the same string or subtree in Lua.
fn config_json(
    lua: &Lua,
    value: mlua::Value,
    path: &mut Vec<*const std::ffi::c_void>,
    left: &mut usize,
) -> Result<serde_json::Value> {
    use mlua::Value;
    use serde_json::Value as Json;
    fn charge(left: &mut usize, n: usize) -> Result<()> {
        *left = left
            .checked_sub(n)
            .ok_or_else(|| Error::runtime("world configuration too large"))?;
        Ok(())
    }
    charge(left, 64)?;
    match value {
        Value::Boolean(b) => Ok(Json::Bool(b)),
        Value::Integer(i) => Ok(i.into()),
        Value::Number(n) if n.is_finite() => Ok(n.into()),
        Value::LightUserData(ptr) if ptr.0.is_null() => Ok(Json::Null),
        Value::String(s) => {
            charge(left, s.as_bytes().len())?;
            Ok(Json::String(s.to_str()?.to_string()))
        }
        Value::Table(t) => {
            let id = t.to_pointer();
            if path.len() >= 48 || path.contains(&id) {
                return Err(Error::runtime(
                    "cyclic or deeply nested world configuration",
                ));
            }
            path.push(id);
            let len = t.raw_len();
            let array = match t.metatable() {
                None => len > 0,
                Some(mt) if mt.to_pointer() == lua.array_metatable().to_pointer() => true,
                Some(_) => return Err(Error::runtime("world configuration must use plain tables")),
            };
            let mut members = serde_json::Map::new();
            let mut items = Vec::new();
            for pair in t.pairs::<Value, Value>() {
                let (key, v) = pair?;
                match key {
                    Value::Integer(i) if array && i > 0 && i as usize <= len => {
                        let item = t.raw_get::<Value>(items.len() + 1)?;
                        items.push(config_json(lua, item, path, left)?);
                    }
                    Value::String(k) if !array => {
                        charge(left, k.as_bytes().len())?;
                        members.insert(k.to_str()?.to_string(), config_json(lua, v, path, left)?);
                    }
                    _ => {
                        return Err(Error::runtime(
                            "world configuration requires objects or dense arrays",
                        ));
                    }
                }
            }
            path.pop();
            if array && items.len() != len {
                return Err(Error::runtime("sparse array in world configuration"));
            }
            Ok(if array {
                Json::Array(items)
            } else {
                Json::Object(members)
            })
        }
        _ => Err(Error::runtime("invalid JSON value in world configuration")),
    }
}

/// Writes `fog.density` as `settings.fog.density`.
fn store_setting(lua: &Lua, settings: &Table, key: &str, value: &Setting) -> Result<()> {
    let mut table = settings.clone();
    let (groups, name) = key.rsplit_once('.').unwrap_or(("", key));
    for group in groups.split('.').filter(|group| !group.is_empty()) {
        table = match table.raw_get::<mlua::Value>(group)? {
            mlua::Value::Table(inner) => inner,
            _ => {
                let inner = lua.create_table()?;
                table.raw_set(group, &inner)?;
                inner
            }
        };
    }
    match value {
        Setting::Boolean(value) => table.raw_set(name, *value),
        Setting::Integer(value) => table.raw_set(name, *value),
        Setting::Number(value) => table.raw_set(name, *value),
        Setting::String(value) => table.raw_set(name, value.as_str()),
    }
}

enum SourceFiles<'a> {
    Folder(&'a std::path::Path),
    Embedded(fn(&str) -> Option<Vec<u8>>),
}

pub struct WorldScript {
    config: Option<serde_json::Value>,
    lua: Lua,
    tick: Function,
    budget: Arc<Budget>,
    limits: Limits,
    /// Where the script's globals live.
    env: Table,
    /// `world.settings`, kept in place so a script can hold on to it.
    settings: Table,
    values: Values,
    /// Values for the next tick.
    chosen: Option<Values>,
}

impl WorldScript {
    /// Loading runs top-level code immediately, within [`Limits::default`].
    /// No sandbox is installed: the source must be trusted.
    pub fn from_trusted_source(source: &str) -> Result<Self> {
        Self::from_trusted_source_with(source, Limits::default())
    }

    /// Run a standalone script with the renderer's mobile profile.
    pub fn from_trusted_source_on(source: &str, mobile: bool) -> Result<Self> {
        Self::load(source, Limits::default(), None, false, &Device::new(mobile))
    }

    /// [`Self::from_trusted_source`] with explicit limits.
    pub fn from_trusted_source_with(source: &str, limits: Limits) -> Result<Self> {
        Self::load(source, limits, None, false, &Device::new(cfg!(any(target_os = "android", target_os = "ios"))))
    }

    /// Execute a text-only pack with the world API and a limited standard
    /// library. The renderer must still validate each requested asset.
    pub fn from_imported_source(source: &str, root: &std::path::Path, profile: &Device) -> Result<Self> {
        Self::load(source, Limits::default(), Some(SourceFiles::Folder(root)), true, profile)
    }

    pub fn from_embedded_source(source: &str, read: fn(&str) -> Option<Vec<u8>>, profile: &Device) -> Result<Self> {
        Self::load(source, Limits::default(), Some(SourceFiles::Embedded(read)), true, profile)
    }

    /// A trusted local world can also read configuration from its folder.
    pub fn from_trusted_folder(source: &str, root: &std::path::Path, profile: &Device) -> Result<Self> {
        Self::load(source, Limits::default(), Some(SourceFiles::Folder(root)), false, profile)
    }

    /// The optional startup snapshot supplied by `world.configure(table)`.
    pub fn config(&self) -> Option<&serde_json::Value> {
        self.config.as_ref()
    }

    fn load(source: &str, limits: Limits, root: Option<SourceFiles<'_>>, imported: bool, profile: &Device) -> Result<Self> {
        let lua = Lua::new();
        let budget = Arc::new(Budget::default());
        // LuaJIT's own allocator (non-GC64 builds) has no hard limit; the
        // hook then checks the heap after a full collection.
        let soft_memory = match lua.set_memory_limit(limits.memory_bytes) {
            Ok(_) => false,
            Err(Error::MemoryControlNotAvailable) => true,
            Err(error) => return Err(error),
        };
        let hook = budget.clone();
        lua.set_global_hook(HookTriggers::new().every_nth_instruction(STEP), move |lua, _| {
            if !hook.spend() {
                let (phase, limit) = match hook.update() {
                    true => ("update", limits.update_instructions),
                    false => ("startup", limits.startup_instructions),
                };
                return Err(hook.fail(format!("world script exceeded its {phase} budget of {limit} instructions")));
            }
            if soft_memory && lua.used_memory() > limits.memory_bytes {
                lua.gc_collect()?;
                if lua.used_memory() > limits.memory_bytes {
                    return Err(hook.fail(format!("world script exceeded its memory limit of {} bytes", limits.memory_bytes)));
                }
            }
            Ok(VmState::Continue)
        })?;
        budget.start(false, limits.startup_instructions);
        let exhausted = budget.clone();
        let exhausted = lua.create_function(move |_, ()| Ok(exhausted.exhausted.load(Relaxed)))?;
        lua.load(GUARD).set_name("@graffitty/guard.lua").call::<()>(exhausted)?;
        lua.load(include_str!("world.lua"))
            .set_name("@graffitty/world.lua")
            .exec()?;
        let tick = lua.globals().get::<Function>("__world_tick")?;
        let env = if imported {
            lua.load(IMPORT_ENV).set_name("@graffitty/import.lua").eval::<Table>()?
        } else {
            lua.globals()
        };
        profile.install(&lua, &env)?;
        let settings = lua.create_table()?;
        for (key, value) in &profile.settings {
            store_setting(&lua, &settings, key, value)?;
        }
        env.raw_get::<Table>("world")?.raw_set("settings", &settings)?;
        match &root {
            Some(SourceFiles::Folder(path)) => world_files::install(&lua, &env, path)?,
            Some(SourceFiles::Embedded(read)) => world_files::embedded(&lua, &env, *read)?,
            None => {}
        }
        let mut config = None;
        lua.scope(|scope| {
            if root.is_some() {
                let configure = scope.create_function_mut(|lua, table: Table| {
                    if config.is_some() {
                        return Err(Error::runtime("world.configure may only run once"));
                    }
                    let mut remaining = 16 << 20;
                    config = Some(config_json(lua, mlua::Value::Table(table.clone()), &mut Vec::new(), &mut remaining)?);
                    Ok(table)
                })?;
                env.raw_get::<Table>("world")?.raw_set("configure", configure)?;
            }
            lua.load(source)
                .set_mode(ChunkMode::Text)
                .set_environment(env.clone())
                .set_name("@init.lua")
                .exec()
        })?;
        // Only the entry point crosses into the prelude's environment.
        let update = env.get::<Function>("update")?;
        if imported {
            lua.globals().set("update", update)?;
        }
        if let Some(mode) = config.as_ref().and_then(|c| c.get("terminal"))
            && !matches!(mode.as_str(), Some("2d" | "3d"))
        {
            return Err(Error::runtime("world.configure terminal must be '2d' or '3d'"));
        }
        Ok(Self { lua, tick, budget, limits, config, env, settings, values: profile.settings.clone(), chosen: None })
    }

    /// Changes `world.settings` at the next tick. Returns whether one is needed.
    pub fn set_settings(&mut self, values: &Values) -> bool {
        self.chosen = (*values != self.values).then(|| values.clone());
        self.chosen.is_some()
    }

    /// Stores every changed value, then calls `settings_changed(key)` for each.
    fn apply_settings(&mut self) -> Result<()> {
        let Some(chosen) = self.chosen.take() else { return Ok(()) };
        let changed: Vec<_> = chosen.iter().filter(|(key, value)| self.values.get(*key) != Some(value)).collect();
        for (key, value) in &changed {
            store_setting(&self.lua, &self.settings, key, value)?;
        }
        let changed: Vec<_> = changed.into_iter().map(|(key, _)| key.clone()).collect();
        // Before the callback, which may fail: the table already holds them.
        self.values = chosen;
        if let Some(callback) = self.env.get::<Option<Function>>("settings_changed")? {
            for key in changed {
                callback.call::<()>(key)?;
            }
        }
        Ok(())
    }

    /// Lua tables cross directly into the shared command schema. Each call
    /// gets a fresh update budget; a call that spends it fails alone.
    pub fn tick(&mut self, frame: &Frame) -> Result<Vec<Command>> {
        self.budget.start(true, self.limits.update_instructions);
        let result = self.apply_settings().and_then(|()| self.lua.to_value(frame)).and_then(|frame| {
            let commands: Table = self.tick.call(frame)?;
            self.lua.from_value(mlua::Value::Table(commands))
        });
        // LuaJIT has no emergency collection: free the failed frame's garbage
        // now so a frame that hit the memory limit does not starve the next.
        if result.is_err() {
            let _ = self.lua.gc_collect();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luajit_world_preserves_state_per_instance() -> Result<()> {
        let source = r#"
            assert(jit.version:match("^LuaJIT 2"))
            assert(type(io.open) == "function" and type(os.execute) == "function")
            local count = 0
            function update(frame, scene)
                count = count + 1
                assert(frame.mobile and frame.ready[1] == "tower.glb")
                return {{op="place", id="tower", position={frame.time,frame.dt,count+frame.flight}}}
            end
        "#;
        let frame = Frame {
            time: 4.,
            dt: 0.25,
            flight: 0.5,
            mobile: true,
            ready: vec!["tower.glb".into()],
        };
        let mut first = WorldScript::from_trusted_source(source)?;
        let mut second = WorldScript::from_trusted_source(source)?;
        for (script, n) in [(&mut first, 1.), (&mut second, 1.)] {
            assert_eq!(
                script.tick(&frame)?,
                [Command::Place {
                    id: "tower".into(),
                    position: [4., 0.25, n + 0.5]
                }]
            );
        }
        assert_eq!(
            first.tick(&frame)?,
            [Command::Place {
                id: "tower".into(),
                position: [4., 0.25, 2.5]
            }]
        );
        Ok(())
    }

    #[test]
    fn declared_settings_are_read_at_startup_and_change_live() -> Result<()> {
        let values = |density: f64, time: &str| Values::from([
            ("fog.density".into(), Setting::Number(density)),
            ("fog.near".into(), Setting::Integer(3)),
            ("time".into(), Setting::String(time.into())),
        ]);
        let source = r#"
            local settings = world.settings
            assert(settings.fog.density == 0.25 and settings.fog.near == 3 and settings.time == "day")
            world.configure({terminal = settings.time == "day" and "2d" or "3d"})
            local calls = {}
            function settings_changed(key)
                calls[#calls + 1] = key .. "=" .. tostring(settings.fog.density) .. settings.time
            end
            function update(frame, scene)
                scene:load(table.concat(calls, ","), "a.glb")
            end
        "#;
        let mut script = WorldScript::from_imported_source(source, std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
            &Device { settings: values(0.25, "day"), ..Device::default() })?;
        assert_eq!(script.config().unwrap()["terminal"], "2d");
        let mut calls = |values: Values, changed: bool| -> Result<String> {
            assert_eq!(script.set_settings(&values), changed);
            match script.tick(&Frame::default())?.remove(0) {
                Command::Load { id, .. } => Ok(id),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(calls(values(0.25, "day"), false)?, "");
        assert_eq!(calls(values(0.5, "night"), true)?, "fog.density=0.5night,time=0.5night");
        assert_eq!(calls(values(0.5, "night"), false)?, "fog.density=0.5night,time=0.5night");
        Ok(())
    }

    #[test]
    fn a_failing_or_endless_settings_callback_fails_the_frame() -> Result<()> {
        for body in ["error('bad setting')", "while true do end"] {
            let source = format!("function settings_changed() {body} end\nfunction update() end");
            let mut script = import(&source)?;
            script.tick(&Frame::default())?;
            assert!(script.set_settings(&Values::from([("on".into(), Setting::Boolean(true))])));
            assert!(script.tick(&Frame::default()).is_err(), "{body}");
        }
        // Without a callback the values still change.
        let mut script = import("function update() assert(world.settings.on == nil or world.settings.on == true) end")?;
        script.set_settings(&Values::from([("on".into(), Setting::Boolean(true))]));
        script.tick(&Frame::default()).map(drop)
    }

    fn import(source: &str) -> Result<WorldScript> {
        WorldScript::from_imported_source(source, std::path::Path::new(env!("CARGO_MANIFEST_DIR")), &Device::default())
    }

    #[test]
    fn device_is_available_before_configuration_in_every_pack() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let source = r#"
            local d = world.device
            assert(d.model == "Sample" and d.scale == 2)
            assert(d.viewport.width == 800 and d.display.height == 1200)
            assert(d.form_factor == (d.mobile and "tablet" or "desktop"))
            world.configure({
                platform = d.platform, arch = d.arch,
                terminal = d.mobile and "2d" or "3d",
                terrain = {mobile_texture_size = d.mobile and 256 or 512}
            })
            function update(f) assert(f.mobile == d.mobile) end
        "#;
        for mobile in [false, true] {
            let profile = Device {
                mobile, tablet: Some(true), model: Some("Sample".into()),
                viewport: Some([800, 1200]), display: Some([1600, 1200]), scale: Some(2.),
                settings: Values::new(),
            };
            for mut script in [
                WorldScript::from_imported_source(source, root, &profile)?,
                WorldScript::from_trusted_folder(source, root, &profile)?,
                WorldScript::from_embedded_source(source, |_| None, &profile)?,
            ] {
                let config = script.config().unwrap();
                assert_eq!(config["platform"], std::env::consts::OS);
                assert_eq!(config["arch"], std::env::consts::ARCH);
                assert_eq!(config["terminal"], if mobile { "2d" } else { "3d" });
                assert_eq!(config["terrain"]["mobile_texture_size"], if mobile { 256 } else { 512 });
                script.tick(&Frame { mobile, ..Frame::default() })?;
            }
        }
        for value in ["false", "42", "'flat'", "'3D'"] {
            assert!(import(&format!("world.configure({{terminal={value}}}) function update() end")).is_err());
        }
        Ok(())
    }

    #[test]
    fn imported_world_keeps_the_prelude_and_state() -> Result<()> {
        let mut script = import(r#"
            local ids = {}
            function update(f, scene)
                assert(io == nil and os == nil and __world_tick == nil)
                table.insert(ids, ("TOWER"):lower())
                scene:place(ids[1], {world.clamp(5,0,1), math.sqrt(4), #ids})
            end
        "#)?;
        for count in [1., 2.] {
            assert_eq!(script.tick(&Frame::default())?, [Command::Place {
                id: "tower".into(), position: [1., 2., count],
            }]);
        }
        Ok(())
    }

    #[test]
    fn logarithms_match_in_every_pack() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let source = r#"
            assert(math.abs(math.log10(100) - 2) < 1e-12)
            assert(math.abs(math.log(math.exp(2)) - 2) < 1e-12)
            function update() end
        "#;
        import(source)?;
        WorldScript::from_embedded_source(source, |_| None, &Device::default())?;
        WorldScript::from_trusted_folder(source, root, &Device::default())?;
        Ok(())
    }

    #[test]
    fn imported_world_has_no_host_or_code_loading_access() -> Result<()> {
        import(r#"
            assert(not io and not os and not package and not require and not debug)
            assert(not ffi and not jit and not load and not loadstring and not dofile and not loadfile)
            assert(not _G and not getfenv and not setfenv and not getmetatable and not setmetatable)
            assert(not coroutine and not pcall and not xpcall and not collectgarbage)
            assert(not string.dump and not ("").dump and not ("").rep and not ("").match)
            function update() end
        "#)?;
        for unavailable in ["io.open", "os.execute", "package.loadlib", "debug.getregistry"] {
            let source = format!("local f = {unavailable} function update() end");
            assert!(import(&source).is_err());
        }
        assert!(import("\x1bLJ\x02").is_err());
        Ok(())
    }

    #[test]
    fn imported_world_keeps_instruction_limits() -> Result<()> {
        let mut script = WorldScript::load("function update() while true do end end", tight(), Some(SourceFiles::Folder(std::path::Path::new(env!("CARGO_MANIFEST_DIR")))), true, &Device::default())?;
        assert!(script.tick(&Frame::default()).unwrap_err().to_string().contains("update budget"));
        Ok(())
    }

    #[test]
    fn folder_configuration_is_a_single_startup_snapshot() -> Result<()> {
        let source = r#"
            local settings = {eye={1,2,3}, name="sky", active=true}
            assert(world.configure(settings) == settings)
            settings.eye[1] = 5
            function update() world.configure({}) end
        "#;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for mut script in [import(source)?, WorldScript::from_trusted_folder(source, root, &Device::default())?] {
            assert_eq!(script.config(), Some(&serde_json::json!({"eye":[1,2,3],"name":"sky","active":true})));
            assert!(script.tick(&Frame::default()).is_err());
        }
        assert!(import("function update() end")?.config().is_none());
        Ok(())
    }

    #[test]
    fn imported_config_rejects_cycles_sparse_mixed_and_non_json_tables() {
        for body in [
            "local t={} t.self=t world.configure(t)",
            "world.configure({[2]=1})",
            "world.configure({1, x=2})",
            "world.configure({value=math.huge})",
            "world.configure({value=math.sin})",
            "world.configure({}) world.configure({})",
        ] {
            assert!(import(&format!("{body} function update() end")).is_err(), "{body}");
        }
    }

    /// Small budgets keep the runaway tests fast.
    fn tight() -> Limits {
        Limits { startup_instructions: 1_000_000, update_instructions: 1_000_000, ..Limits::default() }
    }

    fn startup_error(source: &str, limits: Limits) -> String {
        WorldScript::from_trusted_source_with(source, limits)
            .err()
            .unwrap_or_else(|| panic!("{source} started"))
            .to_string()
    }

    #[test]
    fn runaway_startup_fails_within_its_budget() {
        for source in [
            "while true do end",
            // Hot numeric loops would be compiled; the JIT is off.
            "for i = 1, 1e15 do end function update() end",
            "local function spin() return spin() end spin()",
            "local co = coroutine.wrap(function() while true do end end) co()",
            "while true do pcall(function() while true do end end) end",
            "xpcall(function() while true do end end, function(e) return e end) function update() end",
            "repeat coroutine.resume(coroutine.create(function() while true do end end)) until false",
        ] {
            let error = startup_error(source, tight());
            assert!(error.contains("startup budget of 1000000 instructions"), "{source}: {error}");
        }
    }

    #[test]
    fn runaway_update_fails_alone_and_the_next_frame_runs() -> Result<()> {
        for body in [
            "while true do end",
            "pcall(function() while true do end end)",
            "local ok = coroutine.resume(coroutine.create(function() while true do end end)) assert(not ok)",
        ] {
            let source = format!(
                "local frames = 0 function update(f) if f.time == 0 then {body} end frames = frames + 1 return {{{{op='remove', id=tostring(frames)}}}} end"
            );
            let mut script = WorldScript::from_trusted_source_with(&source, tight())?;
            let error = script.tick(&Frame::default()).unwrap_err().to_string();
            assert!(error.contains("update budget of 1000000 instructions"), "{body}: {error}");
            for frame in 1..=3 {
                let commands = script.tick(&Frame { time: frame as f32, ..Frame::default() })?;
                assert_eq!(commands, [Command::Remove { id: frame.to_string() }], "{body}");
            }
        }
        Ok(())
    }

    #[test]
    fn startup_and_update_budgets_are_separate() -> Result<()> {
        let limits = Limits { startup_instructions: 4_000_000, update_instructions: 1_000_000, ..Limits::default() };
        // About two million instructions: over one update, under startup.
        let work = "local n = 0 for i = 1, 1000000 do n = n + i end";
        let mut script =
            WorldScript::from_trusted_source_with(&format!("{work} function update() {work} end"), limits)?;
        let error = script.tick(&Frame::default()).unwrap_err().to_string();
        assert!(error.contains("update budget"), "{error}");
        Ok(())
    }

    #[test]
    fn the_jit_stays_off_so_hooks_can_interrupt() -> Result<()> {
        WorldScript::from_trusted_source("assert(jit.status() == false) function update() end")?;
        // A world asking for the JIT still loads, and stays interruptible.
        let error = startup_error("jit.on() assert(jit.status() == false) while true do end", tight());
        assert!(error.contains("startup budget"), "{error}");
        Ok(())
    }

    #[test]
    fn a_caught_error_never_leaves_the_budget_spent() -> Result<()> {
        // Every frame catches its own error, then does real work.
        let source = r#"
            local frames = 0
            function update(f)
                if f.time == 0 then while true do end end
                local ok, e = pcall(error, "mine", 0)
                assert(not ok and e == "mine", "a caught error was re-raised")
                local n = 0
                for i = 1, 200000 do n = n + i end
                frames = frames + 1
                return {{op = "remove", id = tostring(frames)}}
            end
        "#;
        let mut script = WorldScript::from_trusted_source_with(source, tight())?;
        for frame in 1..=20 {
            let commands = script.tick(&Frame { time: frame as f32, ..Frame::default() })?;
            assert_eq!(commands, [Command::Remove { id: frame.to_string() }]);
        }
        // A spent budget does not leak into the frames after it.
        assert!(script.tick(&Frame::default()).unwrap_err().to_string().contains("update budget"));
        let commands = script.tick(&Frame { time: 1., ..Frame::default() })?;
        assert_eq!(commands, [Command::Remove { id: "21".into() }]);
        Ok(())
    }

    #[test]
    fn hooks_keep_firing_after_caught_and_coroutine_budget_errors() -> Result<()> {
        let source = r#"
            function update(f)
                if f.time == 1 then pcall(function() while true do end end) end
                if f.time == 2 then coroutine.resume(coroutine.create(function() while true do end end)) end
                if f.time == 3 then coroutine.wrap(function() while true do end end)() end
                if f.time == 4 then while true do end end
            end
        "#;
        let mut script = WorldScript::from_trusted_source_with(source, tight())?;
        for runaway in [1., 2., 3., 4., 1., 4.] {
            let error = script.tick(&Frame { time: runaway, ..Frame::default() }).unwrap_err().to_string();
            assert!(error.contains("update budget"), "frame {runaway}: {error}");
            assert!(script.tick(&Frame::default())?.is_empty(), "after frame {runaway}");
        }
        Ok(())
    }

    #[test]
    fn coroutine_updates_get_a_fresh_budget_every_frame() -> Result<()> {
        // Each resume does about 0.6 of a frame's budget; ten frames do six.
        let source = r#"
            local done = false
            local task = coroutine.create(function()
                for _ = 1, 10 do
                    local n = 0
                    for i = 1, 300000 do n = n + i end
                    coroutine.yield()
                end
                done = true
            end)
            function update()
                if coroutine.status(task) ~= "dead" then
                    local ok, e = coroutine.resume(task)
                    if not ok then error(e, 0) end
                end
                if done then return {{op = "remove", id = "built"}} end
            end
        "#;
        let mut script = WorldScript::from_trusted_source_with(source, tight())?;
        for _ in 0..10 {
            assert!(script.tick(&Frame::default())?.is_empty());
        }
        assert_eq!(script.tick(&Frame::default())?, [Command::Remove { id: "built".into() }]);
        Ok(())
    }

    #[test]
    fn coroutines_yield_inside_pcall_across_frames() -> Result<()> {
        let source = r#"
            local result
            local task = coroutine.create(function()
                local ok, e = pcall(function()
                    for _ = 1, 3 do coroutine.yield() end
                    error("late", 0)
                end)
                result = (not ok and e == "late") and "caught" or "lost"
            end)
            function update()
                if coroutine.status(task) ~= "dead" then assert(coroutine.resume(task)) end
                if result then return {{op = "remove", id = result}} end
            end
        "#;
        let mut script = WorldScript::from_trusted_source_with(source, tight())?;
        for _ in 0..3 {
            assert!(script.tick(&Frame::default())?.is_empty());
        }
        assert_eq!(script.tick(&Frame::default())?, [Command::Remove { id: "caught".into() }]);
        Ok(())
    }

    #[test]
    fn guarded_calls_return_the_same_values() -> Result<()> {
        WorldScript::from_trusted_source_with(
            r##"
            assert(select("#", pcall(function() return nil, nil end)) == 3)
            local problem = {}
            local ok, e = pcall(error, problem)
            assert(not ok and e == problem)
            local ok, e = xpcall(function() error("x", 0) end, function(m) return m .. "!" end)
            assert(not ok and e == "x!")
            local co = coroutine.create(function(a) local b = coroutine.yield(a + 1) return b * 2 end)
            local ok, v = coroutine.resume(co, 1)
            assert(ok and v == 2)
            local ok, v = coroutine.resume(co, 5)
            assert(ok and v == 10 and coroutine.status(co) == "dead")
            local ok, e = coroutine.resume(co)
            assert(not ok and e:match("dead"))
            function update() end
            "##,
            tight(),
        )?;
        Ok(())
    }

    #[test]
    fn runaway_allocation_hits_the_memory_limit() -> Result<()> {
        let limits = Limits { memory_bytes: 16 << 20, ..Limits::default() };
        let grow = "local t = {} while true do t[#t + 1] = string.rep('x', 65536) .. #t end";
        let error = startup_error(grow, limits);
        assert!(error.contains("memory"), "{error}");
        let mut script = WorldScript::from_trusted_source_with(
            &format!("function update(f) if f.time == 0 then {grow} end end"),
            limits,
        )?;
        let error = script.tick(&Frame::default()).unwrap_err().to_string();
        assert!(error.contains("memory"), "{error}");
        // The table was local to the failed frame; the next frame has room.
        assert!(script.tick(&Frame { time: 1., ..Frame::default() })?.is_empty());
        Ok(())
    }

    #[test]
    fn script_errors_inside_pcall_stay_catchable() -> Result<()> {
        let mut script = WorldScript::from_trusted_source_with(
            "function update() local ok, e = pcall(error, 'mine', 0) assert(not ok and e == 'mine') return {} end",
            tight(),
        )?;
        assert!(script.tick(&Frame::default())?.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_missing_update_and_javascript() {
        for src in ["", "update = 1", "function update(frame) { return []; }"] {
            assert!(WorldScript::from_trusted_source(src).is_err());
        }
    }

    #[test]
    fn script_errors_report_source_and_recover_next_frame() -> Result<()> {
        let mut script = WorldScript::from_trusted_source(
            "function update(f, scene) if f.time == 0 then error('bad time') end end",
        )?;
        let err = script.tick(&Frame::default()).unwrap_err().to_string();
        assert!(
            err.contains("init.lua:1") && err.contains("bad time"),
            "{err}"
        );
        assert!(
            script
                .tick(&Frame {
                    time: 1.,
                    ..Frame::default()
                })?
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn builder_and_returned_commands_share_one_ordered_frame() -> Result<()> {
        let mut script = WorldScript::from_trusted_source(
            r#"
            local route = world.path({{0,0,0}, {0,0,-4}}, {closed=true})
            function update(frame, scene)
                scene:load("tower", "tower.glb")
                return {{op="place", id="tower", position=route:sample(frame.time).position}}
            end
            "#,
        )?;
        for time in [0.25, 0.75, 1.25] {
            let commands = script.tick(&Frame {
                time,
                ..Frame::default()
            })?;
            assert_eq!(
                commands,
                [
                    Command::Load {
                        id: "tower".into(),
                        asset: "tower.glb".into()
                    },
                    Command::Place {
                        id: "tower".into(),
                        position: [0., 0., -2.]
                    },
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn closed_camera_respects_authored_times_across_the_loop_boundary() -> Result<()> {
        let mut script = WorldScript::from_trusted_source(
            r#"
            local camera = world.path({
                {at=0.125, eye={0,0,0}, target={0,0,-4}, roll=0, fov_y=0.75},
                {at=0.375, eye={2,0,0}, target={2,0,-4}, roll=0.25, fov_y=1},
                {at=0.875, eye={4,0,0}, target={4,0,-4}, roll=0.5, fov_y=1.25},
            }, {closed=true, curve="linear"})
            function update(frame, scene)
                scene:camera(camera:sample(frame.time))
            end
            "#,
        )?;
        for (time, x) in [
            (0.125, 0.),
            (0.25, 1.),
            (0.625, 3.),
            (-0.125, 4.),
            (0., 2.),
            (1., 2.),
        ] {
            let commands = script.tick(&Frame {
                time,
                ..Frame::default()
            })?;
            assert_eq!(
                commands,
                [Command::Camera {
                    eye: [x, 0., 0.],
                    target: [x, 0., -4.],
                    roll: x / 8.,
                    fov_y: Some(0.75 + x / 8.),
                }],
                "time {time}"
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_sparse_or_named_command_lists() -> Result<()> {
        for list in ["{[2]={op='remove',id='x'}}", "{op='remove',id='x'}"] {
            let mut script =
                WorldScript::from_trusted_source(&format!("function update() return {list} end"))?;
            assert!(script.tick(&Frame::default()).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_unknown_commands_and_fields() -> Result<()> {
        for cmd in [
            "{op='bad'}",
            "{op='remove',id='a',extra=true}",
            "{op='place',id='p',position={1,2}}",
        ] {
            let mut script = WorldScript::from_trusted_source(&format!(
                "function update() return {{{cmd}}} end"
            ))?;
            assert!(script.tick(&Frame::default()).is_err());
        }
        Ok(())
    }

    /// Packaged worlds' generated script (`world_preview::script` in GPUI)
    /// for a representative view.
    fn packaged(mesh: &str, eye: [f32; 3], target: [f32; 3], fov_y: f32) -> String {
        let [x, y, z] = eye;
        let [tx, ty, tz] = target;
        format!(
            r#"
local eye = {{ {x}, {y}, {z} }}
local target = {{ {tx}, {ty}, {tz} }}
function update(frame, scene)
    scene:load("landscape", "{mesh}")
    local t = 1 - frame.flight
    local position = {{}}
    for i = 1, 3 do
        position[i] = eye[i] + (eye[i] - target[i]) * 0.12 * t * t
    end
    scene:camera({{eye = position, target = target, fov_y = {fov_y} }})
end
"#
        )
    }

    /// A Lua-authored hill town: four tab desks orbiting and a closed camera tour.
    const TOWN_TOUR: &str = r#"
local tour = world.path({
    {at = 0, eye = {0, 6, 24}, target = {0, 4, 0}, roll = 0, fov_y = 0.9},
    {at = 0.25, eye = {18, 7, 12}, target = {0, 4, 0}, roll = 0, fov_y = 0.85},
    {at = 0.5, eye = {0, 9, -20}, target = {0, 4, 0}, roll = 0, fov_y = 0.8},
    {at = 0.75, eye = {-18, 7, 12}, target = {0, 4, 0}, roll = 0, fov_y = 0.85},
}, {closed = true})
local desks = {"tab-1", "tab-2", "tab-3", "tab-4"}
local cos, sin, pi = math.cos, math.sin, math.pi
function update(frame, scene)
    scene:load("landscape", "harbor-town.mesh")
    for i, id in ipairs(desks) do
        local a = (i - 1) * pi / 2 + frame.time * 0.05
        scene:surface(id, {cos(a) * 6, 3 + 0.2 * sin(frame.time + i), sin(a) * 6})
    end
    scene:camera(tour:sample((frame.time / 40) % 1))
end
"#;

    /// Tick time of a large personal world and Bistro scripts at 60 fps, with the real
    /// budget hook and JIT off. Inputs are fixed and the command checksum is
    /// printed, so runs compare across builds. Nothing is timed against a
    /// threshold. Run:
    /// `cargo test --release -p graffitty-world-script tick_benchmark -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark; run with --ignored --nocapture"]
    fn tick_benchmark_personal_world_and_bistro_at_60fps() -> Result<()> {
        use std::hash::{Hash, Hasher};
        use std::time::{Duration, Instant};
        const WARMUP: usize = 600;
        const FRAMES: usize = 12_000;
        const DT: f32 = 1. / 60.;
        let workloads = [
            ("town", packaged("harbor-town.mesh", [0., 18., 42.], [0., 8., 0.], 0.9), "harbor-town.mesh"),
            ("bistro", packaged("bistro.mesh", [-6., 1.7, 9.], [0., 1.5, 0.], 1.1), "bistro.mesh"),
            ("town-tour", TOWN_TOUR.to_owned(), "harbor-town.mesh"),
        ];
        for (name, source, mesh) in workloads {
            // Flight lands over 1.5 s; the landscape is ready after 2 s.
            let frames: Vec<Frame> = (0..WARMUP + FRAMES)
                .map(|i| {
                    let time = i as f32 * DT;
                    Frame {
                        time,
                        dt: DT,
                        flight: (time / 1.5).min(1.),
                        mobile: false,
                        ready: if time >= 2. { vec![mesh.to_owned()] } else { Vec::new() },
                    }
                })
                .collect();
            let mut script = WorldScript::from_trusted_source(&source)?;
            let mut times = Vec::with_capacity(FRAMES);
            let mut checksum = std::collections::hash_map::DefaultHasher::new();
            for (i, frame) in frames.iter().enumerate() {
                let start = Instant::now();
                let commands = script.tick(frame)?;
                let elapsed = start.elapsed();
                assert!(matches!(commands.last(), Some(Command::Camera { .. })), "{name} frame {i}: {commands:?}");
                format!("{commands:?}").hash(&mut checksum);
                if i >= WARMUP {
                    times.push(elapsed);
                }
            }
            times.sort_unstable();
            let total: Duration = times.iter().sum();
            let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize].as_secs_f64() * 1e6;
            let mean = total.as_secs_f64() * 1e6 / times.len() as f64;
            println!(
                "{name}: {} frames, mean {mean:.1} us, p50 {:.1} us, p95 {:.1} us, p99 {:.1} us, max {:.1} us, \
                 {:.3}% of a 60 fps frame at the mean, checksum {:016x}",
                times.len(),
                at(0.5),
                at(0.95),
                at(0.99),
                at(1.),
                mean / (1e6 / 60.) * 100.,
                checksum.finish(),
            );
        }
        Ok(())
    }
}
