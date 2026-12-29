//! A flat world's own `[worlds.<id>]` table (`flat-2d` or `flat-3d`), read and
//! checked: an invalid table is skipped with a warning, never clamped. View-menu
//! transition choices are remembered in it. Its `terminal` table overrides the
//! user's [terminal] while the world is active. A personal landscape (any world ID
//! besides `flat-2d`, `flat-3d` and `bistro`) also takes optional weather,
//! lighting and surface_order, checked by graffitty_world_core's landscape
//! settings. The scenery worlds (`bistro` and every personal landscape) take
//! WorldSettings' render_scale, motion_render_scale, [sheet] and [window] as well.
//! A world can declare more settings of its own in `world.json`.
use super::*;
use std::borrow::Cow;
use graffitty_client_config::config::{self as client_config, Settings, TerminalSection, WindowSection};
use graffitty_world_core::scenery::LandscapeSettings;
use graffitty_world_core::settings::{Settings as Declared, Value as Setting, Values};
use serde::Deserialize as _;

/// Scene backdrop settings (`[worlds.<id>.backdrop]`), mirroring
/// `[scene.world]` (`mode`, `wallpaper`, `color`) plus optional `opacity`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BackdropSettings {
    pub mode: Option<String>,
    pub wallpaper: Option<String>,
    pub color: Option<String>,
    pub opacity: Option<f64>,
}

/// FlatWorldSettings: the world's terminal window and switch effects.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FlatWorld {
    /// The active world fell back to defaults after rejecting its table.
    ignored_table: bool,
    pub tab_switch: tab_transition::Mode,
    pub session_switch: session_transition::Mode,
    /// `[worlds.<id>.session_switch]` as checked, for the flight's tuning.
    pub session_table: Value,
    /// WorldAppearance.corner_radius.
    pub corner_radius: f32,
    /// WorldAppearance.blur_radius: the glass blur behind translucent panes,
    /// in framebuffer pixels.
    pub blur_radius: f32,
    /// WorldAppearance.padding: left, top, right, bottom in logical pixels
    /// around the terminal.
    pub padding: [f32; 4],
    /// `[worlds.<id>.backdrop]` mode, wallpaper image, color and opacity.
    pub backdrop: BackdropSettings,
    /// `[worlds.<id>.terminal]` as written, over the user's [terminal].
    pub terminal_overlay: Option<toml::Table>,
    /// The user's own [terminal], before the overlay.
    pub user_terminal: Option<TerminalSection>,
    /// The user's own [window], before any world overlay.
    pub user_window: Option<WindowSection>,
    /// Whether `user_window` has been captured from `Settings::window`.
    has_user_window: bool,
    /// A personal landscape's weather, lighting and surface_order; defaults elsewhere.
    pub landscape: LandscapeSettings,
    /// WorldSettings' scenery keys; their defaults outside scenery worlds.
    pub scenery: Scenery,
    /// The settings `world.json` declares, each with its value.
    pub declared: Values,
}

/// WorldSettings.Sheet: the terminal sheet in a scenery world.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct Sheet {
    pub padding: f32,
    pub content_gloss: f32,
    pub corner_radius: f32,
    pub edge_blur: f32,
}

impl Default for Sheet {
    fn default() -> Self {
        Self { padding: 24., content_gloss: 0., corner_radius: 18., edge_blur: 32. }
    }
}

/// Render scales and `[window]` overrides take effect while a scenery world is
/// active. Sheet settings are validated here and still follow the app's
/// presentation.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct Scenery {
    pub render_scale: f32,
    /// Scenery scale while the camera moves; at or above render_scale it is off.
    pub motion_render_scale: f32,
    /// Apply thin-lens depth of field to the external 3D scenery backdrop.
    pub backdrop_dof: bool,
    pub sheet: Sheet,
    /// `[worlds.<id>.window]` as written, checked as client.toml's [window].
    pub window: Option<toml::Table>,
}

impl Default for Scenery {
    fn default() -> Self {
        Self { render_scale: 1., motion_render_scale: 1., backdrop_dof: true, sheet: Sheet::default(), window: None }
    }
}

/// The flat worlds, whose settings are FlatWorldSettings.
const FLAT: [&str; 2] = ["flat-2d", "flat-3d"];

/// The catalog's scenery world, which keeps its own authored views.
const BISTRO: &str = "bistro";

/// A personal landscape: any world ID that is neither flat nor Bistro. Its
/// table may also hold [`LandscapeSettings`].
fn personal(id: &str) -> bool {
    !FLAT.contains(&id) && id != BISTRO
}

/// Worlds whose settings are WorldSettings, not FlatWorldSettings.
fn is_scenery(id: &str) -> bool {
    !FLAT.contains(&id)
}

/// WorldSettings' top-level numbers.
const RENDER_SCALES: [&str; 2] = ["render_scale", "motion_render_scale"];

/// WorldSettings.validate's ranges, after its tables applied.
fn scenery_errors(scenery: &Scenery) -> Vec<String> {
    let sheet = &scenery.sheet;
    let rules: [(&str, f32, &str, &str); 6] = [
        ("render_scale", scenery.render_scale, "0.25", "1.0"),
        ("motion_render_scale", scenery.motion_render_scale, "0.25", "1.0"),
        ("sheet.padding", sheet.padding, "0", "10000"),
        ("sheet.content_gloss", sheet.content_gloss, "0", "1"),
        ("sheet.corner_radius", sheet.corner_radius, "0", "10000"),
        ("sheet.edge_blur", sheet.edge_blur, "0", "10000"),
    ];
    rules
        .into_iter()
        .filter(|(_, value, low, high)| {
            !value.is_finite() || *value < low.parse::<f32>().unwrap() || *value > high.parse::<f32>().unwrap()
        })
        .map(|(name, _, low, high)| format!("{name} must be between {low} and {high}"))
        .collect()
}

/// FlatWorldSettings' groups, each a table of values.
const GROUPS: [&str; 5] = ["terminal", "terminal_window", "tab_switch", "session_switch", "backdrop"];

/// A personal landscape's optional groups.
const LANDSCAPE_GROUPS: [&str; 2] = ["weather", "lighting"];

impl FlatWorld {
    fn applied_table<'a>(&self, settings: &'a Settings, id: &str) -> Option<Cow<'a, toml::Value>> {
        let table = settings.worlds.as_ref().and_then(|worlds| worlds.get(id)).filter(|_| !self.ignored_table);
        if self.declared.is_empty() {
            return table.map(Cow::Borrowed);
        }
        let table = table.cloned().unwrap_or_else(|| toml::Value::Table(Default::default()));
        Some(Cow::Owned(with_declared(table, &self.declared)))
    }

    /// The user's un-overridden `[window]` table, before any active world overlay.
    pub(super) fn user_window<'a>(&'a self, settings: &'a Settings) -> Option<&'a WindowSection> {
        if self.has_user_window {
            self.user_window.as_ref()
        } else {
            settings.window.as_ref()
        }
    }

    /// Resolves this world's `[worlds.<id>.backdrop]` into a runtime [`backdrop::Backdrop`].
    pub(super) fn backdrop_config(&self, world_id: &str) -> crate::backdrop::Backdrop {
        if is_scenery(world_id) && self.backdrop == BackdropSettings::default() {
            return crate::backdrop::Backdrop::default();
        }
        crate::backdrop::Backdrop::from_settings(
            self.backdrop.mode.clone(),
            self.backdrop.wallpaper.clone(),
            self.backdrop.color.clone(),
            self.backdrop.opacity,
        )
    }

    /// Restores the user's `[terminal]` and `[window]` onto `settings` so a
    /// newly spawned window does not inherit this window's active world overlay
    /// as its user baseline.
    pub(super) fn restore_user_overrides(&self, settings: &mut Settings) {
        settings.terminal = restore_terminal(settings.terminal.take(), self);
        if self.has_user_window {
            settings.window = self.user_window.clone();
        }
    }
}

impl Default for FlatWorld {
    fn default() -> Self {
        Self {
            ignored_table: false,
            tab_switch: tab_transition::Mode::PushPull,
            // Match FlatWorldSettings for both flat worlds.
            session_switch: session_transition::Mode::FlyAway,
            session_table: Value::Null,
            corner_radius: 12.,
            blur_radius: 0.,
            padding: [8., 8., 8., 8.],
            backdrop: BackdropSettings::default(),
            terminal_overlay: None,
            user_terminal: None,
            user_window: None,
            has_user_window: false,
            landscape: LandscapeSettings::default(),
            scenery: Scenery::default(),
            declared: Values::new(),
        }
    }
}

fn declared_value(value: &toml::Value) -> Option<Setting> {
    Some(match value {
        toml::Value::Boolean(value) => Setting::Boolean(*value),
        toml::Value::Integer(value) => Setting::Integer(*value),
        toml::Value::Float(value) => Setting::Number(*value),
        toml::Value::String(value) => Setting::String(value.clone()),
        _ => return None,
    })
}

/// Reads `key`, a declared setting or a table of them, into `values`.
fn read_declared(declared: &Declared, id: &str, key: &str, value: &toml::Value, values: &mut Values, errors: &mut Vec<String>) {
    if let Some(setting) = declared.get(key) {
        let checked = declared_value(value).map_or_else(|| Err("must be a single value".to_owned()), |value| setting.accept(&value));
        match checked {
            Ok(value) => {
                values.insert(key.to_owned(), value);
            }
            Err(error) => errors.push(format!("worlds.{id}.{key} {error}")),
        }
    } else if !declared.has_table(key) {
        errors.push(format!("Unknown setting worlds.{id}.{key}"));
    } else if let Some(table) = value.as_table() {
        for (inner, value) in table {
            read_declared(declared, id, &format!("{key}.{inner}"), value, values, errors);
        }
    } else {
        errors.push(format!("worlds.{id}.{key} must be a table"));
    }
}

/// `table` with every declared setting's value written in, defaults included.
fn with_declared(mut table: toml::Value, declared: &Values) -> toml::Value {
    for (key, value) in declared {
        let (groups, name) = key.rsplit_once('.').unwrap_or(("", key));
        let mut target = table.as_table_mut();
        for group in groups.split('.').filter(|group| !group.is_empty()) {
            target = target.and_then(|table| {
                table.entry(group.to_owned()).or_insert_with(|| toml::Value::Table(Default::default())).as_table_mut()
            });
        }
        if let Some(target) = target {
            target.insert(name.to_owned(), match value {
                Setting::Boolean(value) => (*value).into(),
                Setting::Integer(value) => (*value).into(),
                Setting::Number(value) => (*value).into(),
                Setting::String(value) => value.as_str().into(),
            });
        }
    }
    table
}

fn number(value: &toml::Value) -> Option<f64> {
    value.as_float().or_else(|| value.as_integer().map(|v| v as f64))
}

/// `value` as written in decimal, so a default of 1.4 compares equal to 1.4.
fn decimal(value: f32) -> toml::Value {
    toml::Value::Float(value.to_string().parse().unwrap_or(value as f64))
}

/// UserConfig.apply_terminal: `overlay` over the user's [terminal], checked
/// as client.toml's [terminal] is.
fn overlay_terminal(user: Option<&TerminalSection>, overlay: &toml::Table) -> Result<TerminalSection, String> {
    let mut merged = match user.map(toml::Value::try_from).transpose().map_err(|e| e.to_string())? {
        Some(toml::Value::Table(table)) => table,
        _ => toml::Table::new(),
    };
    client_config::merge(&mut merged, overlay.clone());
    let terminal = TerminalSection::deserialize(toml::Value::Table(merged)).map_err(|e| e.to_string())?;
    client_config::validate_resolved_terminal(&terminal)?;
    Ok(terminal)
}

/// The user's [terminal] under `current`: the keys `previous`'s overlay set
/// go back to the user's values; edits to the others are kept.
fn restore_terminal(current: Option<TerminalSection>, previous: &FlatWorld) -> Option<TerminalSection> {
    fn restore(current: &mut toml::Table, user: Option<&toml::Table>, overlay: &toml::Table) {
        for (key, value) in overlay {
            let mine = user.and_then(|user| user.get(key));
            match (value, current.get_mut(key)) {
                (toml::Value::Table(inner), Some(toml::Value::Table(now))) => restore(now, mine.and_then(toml::Value::as_table), inner),
                _ => match mine {
                    Some(mine) => {
                        current.insert(key.clone(), mine.clone());
                    }
                    None => {
                        current.remove(key);
                    }
                },
            }
        }
    }
    let Some(overlay) = &previous.terminal_overlay else { return current };
    let table = |terminal: Option<&TerminalSection>| match terminal.map(toml::Value::try_from) {
        Some(Ok(toml::Value::Table(table))) => Some(table),
        _ => None,
    };
    let mut now = table(current.as_ref()).unwrap_or_default();
    restore(&mut now, table(previous.user_terminal.as_ref()).as_ref(), overlay);
    TerminalSection::deserialize(toml::Value::Table(now)).ok()
}

/// world_config `apply` + FlatWorldSettings.validate over one table,
/// its `terminal` override over the user's [terminal]. `declared`: what the
/// world's `world.json` adds.
fn check(table: &toml::Value, id: &str, user: Option<&TerminalSection>, declared: &Declared) -> Result<FlatWorld, Vec<String>> {
    let mut world = FlatWorld { user_terminal: user.cloned(), ..FlatWorld::default() };
    let mut errors = Vec::new();
    let mut chosen = Values::new();
    let Some(table) = table.as_table() else {
        return Err(vec![format!("worlds.{id} must be a table")]);
    };
    let landscape = personal(id);
    let scenery = is_scenery(id);
    for (key, value) in table {
        let name = format!("worlds.{id}.{key}");
        if scenery && RENDER_SCALES.contains(&key.as_str()) {
            match number(value) {
                Some(scale) if key == "render_scale" => world.scenery.render_scale = scale as f32,
                Some(scale) => world.scenery.motion_render_scale = scale as f32,
                None => errors.push(format!("Invalid type for {name}")),
            }
            continue;
        }
        if scenery && key == "backdrop_dof" {
            match value.as_bool() {
                Some(enabled) => world.scenery.backdrop_dof = enabled,
                None => errors.push(format!("Invalid type for {name}")),
            }
            continue;
        }
        if scenery && key == "window" {
            // Config.WindowSettings, checked as client.toml's [window].
            match value.as_table() {
                Some(window) => {
                    let document = toml::Table::from_iter([("window".to_owned(), toml::Value::Table(window.clone()))]);
                    match client_config::validate_document(&document) {
                        Ok(()) => world.scenery.window = Some(window.clone()),
                        Err(error) => errors.push(format!("{name}: {error}")),
                    }
                }
                None => errors.push(format!("{name} must be a table")),
            }
            continue;
        }
        if landscape && key == "surface_order" {
            // Array[int]: every item an integer.
            match value.as_array().map(|a| a.iter().map(toml::Value::as_integer).collect::<Option<Vec<_>>>()) {
                Some(Some(order)) => world.landscape.surface_order = order,
                _ => errors.push(format!("Invalid type for {name}")),
            }
            continue;
        }
        if !GROUPS.contains(&key.as_str())
            && !(landscape && LANDSCAPE_GROUPS.contains(&key.as_str()))
            && !(scenery && key == "sheet")
        {
            read_declared(declared, id, key, value, &mut chosen, &mut errors);
            continue;
        }
        let Some(group) = value.as_table() else {
            errors.push(format!("{name} must be a table"));
            continue;
        };
        for (field, value) in group {
            let name = format!("{name}.{field}");
            let invalid = || format!("Invalid type for {name}");
            match (key.as_str(), field.as_str()) {
                // A world's [terminal] override is checked as [terminal] below.
                ("terminal", _) => {}
                ("terminal_window", "blur_radius") => match number(value) {
                    Some(radius) if radius.is_finite() && (0. ..=32.).contains(&radius) => world.blur_radius = radius as f32,
                    Some(_) => errors.push("terminal_window.blur_radius must be between 0 and 32 pixels".into()),
                    None => errors.push(invalid()),
                },
                ("terminal_window", "corner_radius") => match value.as_integer() {
                    Some(radius) if (0..=64).contains(&radius) => world.corner_radius = radius as f32,
                    Some(_) => errors.push("terminal_window.corner_radius must be between 0 and 64 pixels".into()),
                    None => errors.push(invalid()),
                },
                ("terminal_window", "padding") => match value.as_array().filter(|a| a.len() == 4).map(|a| a.iter().map(number).collect::<Option<Vec<_>>>()) {
                    Some(Some(values)) if values.iter().all(|v| v.is_finite() && (0. ..=128.).contains(v)) => {
                        world.padding = [values[0] as f32, values[1] as f32, values[2] as f32, values[3] as f32];
                    }
                    Some(Some(_)) => errors.push("terminal_window.padding values must be between 0 and 128 pixels".into()),
                    _ => errors.push(invalid()),
                },
                ("tab_switch", "effect") => match value.as_str() {
                    Some("none") => world.tab_switch = tab_transition::Mode::None,
                    Some("push_pull") => world.tab_switch = tab_transition::Mode::PushPull,
                    Some(_) => errors.push("tab_switch.effect must be none or push_pull".into()),
                    None => errors.push(invalid()),
                },
                ("session_switch", "effect") => match value.as_str().and_then(session_transition::Mode::named) {
                    Some(mode) => world.session_switch = mode,
                    None if value.is_str() => errors.push("session_switch.effect must be none, fly_away_and_in or fly_away".into()),
                    None => errors.push(invalid()),
                },
                ("session_switch", "fly_ratio_sparse" | "fly_ratio_dense") => match number(value) {
                    Some(ratio) if ratio.is_finite() && (0. ..=1.).contains(&ratio) => {}
                    Some(_) => errors.push(format!("session_switch.{field} must be between 0 and 1")),
                    None => errors.push(invalid()),
                },
                ("session_switch", "fly_dense_count") => match value.as_integer() {
                    Some(count) if (1..=1_000_000).contains(&count) => {}
                    Some(_) => errors.push("session_switch.fly_dense_count must be between 1 and 1000000".into()),
                    None => errors.push(invalid()),
                },
                ("backdrop", "mode") => match value.as_str() {
                    Some("color" | "wallpaper" | "transparent" | "3d") => {
                        world.backdrop.mode = Some(value.as_str().unwrap().to_owned());
                    }
                    Some(_) => errors.push("backdrop.mode must be color, wallpaper, transparent or 3d".into()),
                    None => errors.push(invalid()),
                },
                ("backdrop", "wallpaper") => match value.as_str() {
                    Some(path) => world.backdrop.wallpaper = (!path.is_empty()).then(|| path.to_owned()),
                    None => errors.push(invalid()),
                },
                ("backdrop", "color") => match value.as_str() {
                    Some("") => world.backdrop.color = None,
                    Some(color)
                        if serde_json::from_value::<client_config::Color>(serde_json::json!(color)).is_ok() =>
                    {
                        world.backdrop.color = Some(color.to_owned());
                    }
                    Some(_) => errors.push("backdrop.color must be a valid color or empty".into()),
                    None => errors.push(invalid()),
                },
                ("backdrop", "opacity") => match number(value) {
                    Some(opacity) if opacity.is_finite() && (0. ..=1.).contains(&opacity) => {
                        world.backdrop.opacity = Some(opacity);
                    }
                    Some(_) => errors.push("backdrop.opacity must be between 0 and 1".into()),
                    None => errors.push(invalid()),
                },
                ("sheet", "padding" | "content_gloss" | "corner_radius" | "edge_blur") => {
                    let sheet = &mut world.scenery.sheet;
                    let target = match field.as_str() {
                        "padding" => &mut sheet.padding,
                        "content_gloss" => &mut sheet.content_gloss,
                        "corner_radius" => &mut sheet.corner_radius,
                        _ => &mut sheet.edge_blur,
                    };
                    match number(value) {
                        Some(number) => *target = number as f32,
                        None => errors.push(invalid()),
                    }
                }
                ("weather", "kind") => match value.as_str() {
                    Some(kind) => world.landscape.weather.kind = kind.to_owned(),
                    None => errors.push(invalid()),
                },
                ("weather" | "lighting", _) => {
                    let settings = &mut world.landscape;
                    let target = match (key.as_str(), field.as_str()) {
                        ("weather", "intensity") => &mut settings.weather.intensity,
                        ("weather", "opacity") => &mut settings.weather.opacity,
                        ("lighting", "strength") => &mut settings.lighting.strength,
                        ("lighting", "minimum") => &mut settings.lighting.minimum,
                        ("lighting", "maximum") => &mut settings.lighting.maximum,
                        _ => {
                            errors.push(format!("Unknown setting {name}"));
                            continue;
                        }
                    };
                    match number(value) {
                        Some(number) => *target = number as f32,
                        None => errors.push(invalid()),
                    }
                }
                _ => errors.push(format!("Unknown setting {name}")),
            }
        }
    }
    // world_config validates only a table that applied cleanly:
    // WorldSettings' ranges, then the landscape's own.
    if scenery && errors.is_empty() {
        errors.extend(scenery_errors(&world.scenery));
    }
    if landscape && errors.is_empty() {
        errors.extend(world.landscape.validate());
    }
    if let Some(overlay) = table.get("terminal").and_then(toml::Value::as_table) {
        match overlay_terminal(user, overlay) {
            Ok(_) => world.terminal_overlay = Some(overlay.clone()),
            Err(error) => errors.push(format!("worlds.{id}.terminal: {error}")),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    world.declared = declared.resolve(&chosen);
    world.session_table = table.get("session_switch").and_then(|t| serde_json::to_value(t).ok()).unwrap_or(Value::Null);
    Ok(world)
}

/// `[worlds.<id>]` for `world` over the user's [terminal] `user`, and the
/// warning when it was skipped.
fn load(settings: &Settings, world: framing::World, user: Option<&TerminalSection>, declared: &Declared) -> (FlatWorld, Option<String>) {
    let id = world.path();
    let unset = || FlatWorld { user_terminal: user.cloned(), declared: declared.resolve(&Values::new()), ..FlatWorld::default() };
    let Some(table) = settings.worlds.as_ref().and_then(|worlds| worlds.get(id)) else {
        return (unset(), None);
    };
    match check(table, id, user, declared) {
        Ok(world) => (world, None),
        Err(errors) => (FlatWorld { ignored_table: true, ..unset() }, Some(format!("Invalid [worlds.{id}] settings; keeping earlier settings: {}", errors.join("; ")))),
    }
}

/// The user's `[window]` under `current`: once `configure` has captured the
/// user's `[window]` baseline, leaving or switching worlds restores it verbatim.
fn restore_window(current: Option<WindowSection>, previous: &FlatWorld) -> Option<WindowSection> {
    if previous.has_user_window {
        previous.user_window.clone()
    } else {
        current
    }
}

/// Effective `[window]` for `id`: flat worlds keep the user's `[window]`
/// verbatim; scenery worlds (Bistro and personal landscapes) inherit the user's
/// `[window]`, overridden by any explicit `[worlds.<id>.window]` keys.
fn effective_window(
    user: Option<&WindowSection>,
    overlay: Option<&toml::Table>,
    id: &str,
) -> Option<WindowSection> {
    if !is_scenery(id) {
        return user.cloned();
    }
    let mut merged = match user.map(toml::Value::try_from) {
        Some(Ok(toml::Value::Table(table))) => table,
        _ => toml::Table::new(),
    };
    merged
        .entry("background_blur".to_owned())
        .or_insert(toml::Value::Boolean(false));
    if let Some(overlay) = overlay {
        client_config::merge(&mut merged, overlay.clone());
    }
    WindowSection::deserialize(toml::Value::Table(merged)).ok()
}

/// FlatTerminalSpaceWorld.configure_terminal / TerminalWorld3D.configure_terminal:
/// `world`'s table over the user's `[terminal]` and `[window]` in `settings`,
/// which then holds the world's effective sections. `previous` is the world in
/// effect until now.
pub(super) fn configure(settings: &mut Settings, previous: &FlatWorld, world: framing::World) -> (FlatWorld, Option<String>) {
    let user = restore_terminal(settings.terminal.take(), previous);
    let user_window = restore_window(settings.window.take(), previous);
    let id = world.path();
    let (mut world, warning) = load(settings, world, user.as_ref(), &world.declared_settings());
    world.user_window = user_window.clone();
    world.has_user_window = true;
    // The 3D worlds fly away and in unless their table says otherwise.
    world.session_switch = session_transition::Mode::configured(id, &world.session_table);
    settings.terminal = match &world.terminal_overlay {
        Some(overlay) => overlay_terminal(user.as_ref(), overlay).ok(),
        None => user,
    };
    settings.window = effective_window(user_window.as_ref(), world.scenery.window.as_ref(), id);
    (world, warning)
}

/// A `SetWorldSetting` menu entry: `setting` (dotted, such as
/// "tab_switch.effect") of `[worlds.<world>]` becomes `value`.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = view, no_json)]
pub(crate) struct SetWorldSetting {
    pub world: String,
    pub setting: String,
    pub value: toml::Value,
}

/// The setting's current value: the table's, else the default of `world`'s
/// settings class. A setting the class lacks has none, so another world's
/// entry is never ticked.
fn setting_value(table: Option<&toml::Value>, world: &str, setting: &str) -> Option<toml::Value> {
    let mut current = table;
    for part in setting.split('.') {
        current = current.and_then(|t| t.get(part));
    }
    if let Some(value) = current {
        return Some(value.clone());
    }
    let defaults = FlatWorld::default();
    let (weather, lighting) = (&defaults.landscape.weather, &defaults.landscape.lighting);
    if personal(world) && let Some(value) = match setting {
        "weather.kind" => Some(weather.kind.as_str().into()),
        "weather.intensity" => Some(decimal(weather.intensity)),
        "weather.opacity" => Some(decimal(weather.opacity)),
        "lighting.strength" => Some(decimal(lighting.strength)),
        "lighting.minimum" => Some(decimal(lighting.minimum)),
        "lighting.maximum" => Some(decimal(lighting.maximum)),
        "surface_order" => Some(toml::Value::Array(Vec::new())),
        _ => None,
    } {
        return Some(value);
    }
    if is_scenery(world) {
        let scenery = Scenery::default();
        let value = match setting {
            "render_scale" => Some(decimal(scenery.render_scale)),
            "motion_render_scale" => Some(decimal(scenery.motion_render_scale)),
            "backdrop_dof" => Some(toml::Value::Boolean(scenery.backdrop_dof)),
            "sheet.padding" => Some(decimal(scenery.sheet.padding)),
            "sheet.content_gloss" => Some(decimal(scenery.sheet.content_gloss)),
            "sheet.corner_radius" => Some(decimal(scenery.sheet.corner_radius)),
            "sheet.edge_blur" => Some(decimal(scenery.sheet.edge_blur)),
            "window.decorations" => Some("client".into()),
            "window.ui_scale" => Some("auto".into()),
            "window.max_fps" => Some(toml::Value::Integer(120)),
            "window.inactive_max_fps" => Some(toml::Value::Integer(30)),
            "window.background_blur" => Some(toml::Value::Boolean(false)),
            "window.macos.blur_radius" => Some(toml::Value::Integer(20)),
            "window.windows.blur_material" => Some("acrylic".into()),
            _ => None,
        };
        if let Some(value) = value {
            return Some(value);
        }
    }
    Some(match setting {
        "tab_switch.effect" => defaults.tab_switch.name().into(),
        "session_switch.effect" => session_transition::Mode::world_default(world).name().into(),
        "terminal_window.corner_radius" => toml::Value::Integer(defaults.corner_radius as i64),
        "terminal_window.blur_radius" => toml::Value::Float(defaults.blur_radius as f64),
        "terminal_window.padding" => toml::Value::Array(
            defaults.padding.iter().map(|&v| toml::Value::Float(v as f64)).collect(),
        ),
        "backdrop.mode" => if is_scenery(world) { "3d".into() } else { "color".into() },
        "backdrop.wallpaper" => "".into(),
        "backdrop.color" => "".into(),
        _ => return None,
    })
}

/// world_config setting_is: the setting equals `value` as its type.
pub(super) fn setting_is(table: Option<&toml::Value>, world: &str, setting: &str, value: &toml::Value) -> bool {
    match (setting_value(table, world, setting), value) {
        (Some(current), value) if number(&current).is_some() => number(&current) == number(value),
        (Some(toml::Value::Array(a)), toml::Value::Array(b)) if a.len() == b.len() => {
            a.iter().zip(b).all(|(x, y)| match (number(x), number(y)) {
                (Some(nx), Some(ny)) => nx == ny,
                _ => x == y,
            })
        }
        (Some(current), value) => current == *value,
        (None, _) => false,
    }
}

/// world_config set_setting over `[worlds.<id>]`: the table with the
/// setting changed, or why it was refused (the table is then unchanged).
fn set_setting(
    table: Option<&toml::Value>, id: &str, setting: &str, value: &toml::Value, user: Option<&TerminalSection>, declared: &Declared,
) -> Result<toml::Value, String> {
    let parts: Vec<&str> = setting.split('.').collect();
    let unknown = || format!("Unknown setting {setting}");
    // FlatWorldSettings' own fields are groups; a value lives inside one.
    // A personal landscape adds two groups and one top-level list.
    let landscape = personal(id);
    let scenery = is_scenery(id);
    let known = match parts.as_slice() {
        ["surface_order"] => landscape,
        [key] => scenery && (RENDER_SCALES.contains(key) || *key == "backdrop_dof"),
        [group, _, ..] => {
            GROUPS.contains(group)
                || (landscape && LANDSCAPE_GROUPS.contains(group))
                || (scenery && ["sheet", "window"].contains(group))
        }
        _ => false,
    };
    if !known && declared.get(setting).is_none() {
        return Err(unknown());
    }
    let mut changed = table.cloned().unwrap_or_else(|| toml::Value::Table(Default::default()));
    let mut target = &mut changed;
    for part in &parts[..parts.len() - 1] {
        let toml::Value::Table(group) = target else { return Err(unknown()) };
        target = group.entry(part.to_string()).or_insert_with(|| toml::Value::Table(Default::default()));
    }
    let toml::Value::Table(group) = target else { return Err(unknown()) };
    group.insert(parts[parts.len() - 1].to_owned(), value.clone());
    check(&changed, id, user, declared).map_err(|errors| errors.join("; "))?;
    Ok(changed)
}

/// Effective `[worlds.<id>]` table for menu ticks: for scenery worlds,
/// inherits global `[window]` values overridden by explicit `[worlds.<id>.window]`
/// keys. Flat worlds return only their raw table.
pub(super) fn menu_table(
    table: Option<&toml::Value>,
    user_window: Option<&WindowSection>,
    world: &str,
) -> Option<toml::Value> {
    if !is_scenery(world) {
        return table.cloned();
    }
    let user_window = match user_window.map(toml::Value::try_from) {
        Some(Ok(toml::Value::Table(window))) if !window.is_empty() => window,
        _ => return table.cloned(),
    };
    let mut merged = table
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    let mut window = user_window;
    if let Some(explicit) = merged.get("window").and_then(toml::Value::as_table).cloned() {
        client_config::merge(&mut window, explicit);
    }
    merged.insert("window".to_owned(), toml::Value::Table(window));
    Some(toml::Value::Table(merged))
}

impl Desktop {
    /// The active world's own `[worlds.<id>]` table.
    pub(super) fn world_table(&self) -> Option<Cow<'_, toml::Value>> {
        self.world_settings.applied_table(&self.settings.settings, self.world.path())
    }

    /// The active world's table for palette/menu ticks, with global `[window]`
    /// inherited beneath explicit `[worlds.<id>.window]` keys for scenery worlds.
    pub(super) fn menu_world_table(&self) -> Option<toml::Value> {
        menu_table(
            self.world_table().as_deref(),
            self.world_settings.user_window(&self.settings.settings),
            self.world.path(),
        )
    }

    /// WorldAppearance.padding: `[left, top, right, bottom]` in logical pixels.
    #[allow(dead_code)]
    pub(super) fn pane_padding(&self) -> [f32; 4] {
        self.world_settings.padding
    }

    /// TerminalHost.set_world_setting: only the active world's setting; a
    /// refused value keeps the old one and warns; a change is remembered
    /// for the next launch and applied at once.
    pub(super) fn set_world_setting(&mut self, entry: &SetWorldSetting, cx: &mut Context<Self>) {
        let id = self.world.path();
        if entry.world != id {
            return;
        }
        let changed = match set_setting(
            self.world_table().as_deref(), id, &entry.setting, &entry.value,
            self.world_settings.user_terminal.as_ref(), &self.world.declared_settings(),
        ) {
            Ok(changed) => changed,
            Err(error) => {
                self.messages.warn(format!("[worlds.{id}] {} = {} was not applied: {error}", entry.setting, entry.value));
                cx.notify();
                return;
            }
        };
        self.settings.settings.worlds.get_or_insert_default().insert(id.to_owned(), changed);
        self.apply_world_settings();
        // Remember the value as written, nested under its tables.
        let parts: Vec<&str> = entry.setting.split('.').collect();
        let mut choice = toml::Table::from_iter([(parts[parts.len() - 1].to_owned(), entry.value.clone())]);
        for part in parts[..parts.len() - 1].iter().rev() {
            choice = toml::Table::from_iter([(part.to_string(), toml::Value::Table(choice))]);
        }
        if parts[0] != "terminal"
            && let Some(path) = &cx.global::<commands::RememberedFile>().0
            && let Err(error) = graffitty_client_config::remembered::remember(
                path,
                toml::Table::from_iter([("worlds".to_owned(), toml::Value::Table(toml::Table::from_iter([(id.to_owned(), toml::Value::Table(choice))])))]),
            )
        {
            self.messages.warn(error);
        }
        self.sync_view_menu(cx);
        cx.notify();
    }

    /// The active world's table took effect: its transitions, pane corners,
    /// glass, terminal override and effective `[window]` overrides.
    pub(super) fn apply_world_settings(&mut self) {
        let before = self.settings.settings.terminal.clone();
        let before_window = self.settings.settings.window.clone();
        let (world, warning) = configure(&mut self.settings.settings, &self.world_settings, self.world);
        if let Some(warning) = warning {
            self.messages.warn(warning);
        }
        self.tab_effect = self.launch_options.tab_effect(world.tab_switch);
        self.session_effect = world.session_switch;
        self.pane_radius = world.corner_radius;
        let was_translucent = self.backdrop.translucent();
        self.backdrop = crate::backdrop::Backdrop::merge(
            &world.backdrop_config(self.world.path()),
            &self.launch_options.backdrop,
        );
        if self.backdrop.translucent() != was_translucent {
            self.sync_background = true;
        }
        self.world_settings = world;
        if self.settings.settings.window != before_window {
            self.sync_background = true;
            self.sync_window = true;
        }
        if self.settings.settings.terminal != before {
            let terminal = self.settings.settings.terminal.as_ref();
            self.mouse_bindings = mouse_bindings::initial(terminal);
            self.key_bindings = commands::terminal_key_bindings(&self.settings);
            match link_menu::patterns(&self.settings.settings.terminal) {
                Ok(patterns) => self.link_patterns = patterns,
                Err(error) => self.messages.warn(error.to_string()),
            }
            self.scroll_multiplier = terminal
                .and_then(|t| t.scroll_multiplier)
                .unwrap_or(1.)
                .clamp(0., 100.);
            self.copy_on_select = selection::configured(terminal.and_then(|t| t.copy_on_select));
            self.selection_word_boundaries = terminal
                .and_then(|t| t.selection_word_boundaries.as_deref())
                .map(|s| s.chars().collect());
            for mirror in self.mirrors.values_mut() {
                crate::terminal::apply_tools(mirror, terminal);
            }
            // As the Appearance form: the pane background and every theme.
            let background = terminal.and_then(|t| t.background.clone()).unwrap_or_default();
            if background != self.background {
                self.background = background;
                let fill = terminal_background(&self.background);
                self.sync_background |= (fill.a < 1.) != (self.pane_fill.a < 1.);
                self.pane_fill = fill;
            }
            if let Err(error) = self.reapply_terminal_themes() {
                self.messages.warn(error.to_string());
            }
        }
    }

    /// TerminalWorld._build_ink_view: terminal_window.blur_radius blurs what
    /// is behind a translucent pane at `rect` (window px, `radius` corners).
    pub(super) fn pane_glass(&self, rect: [f32; 4], radius: f32) -> Option<AnyElement> {
        let blur = self.world_settings.blur_radius;
        if !dock::BACKDROP_BLUR || blur <= 0. || self.pane_fill.a >= 1. {
            return None;
        }
        Some(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    // The 5×5 Gaussian steps half the radius: about the spread of
                    // a backdrop at half the radius.
                    win.paint_layer(bounds, |win| {
                        dock::paint_rounded_backdrop(
                            bounds.origin,
                            width,
                            height,
                            radius,
                            0.,
                            gpui::transparent_black().into(),
                            blur * 0.5,
                            false,
                            win,
                        );
                    });
                },
            )
            .absolute()
            .left(px(rect[0]))
            .top(px(rect[1]))
            .w(px(rect[2]))
            .h(px(rect[3]))
            .into_any_element(),
        )
    }

    /// TerminalHost.set_tab_transition_effect / set_session_transition_effect:
    /// the choice is kept in this world's table and remembered for the next
    /// launch, below the user's own `[worlds.<id>]` keys.
    pub(super) fn remember_transition(&mut self, group: &str, effect: &str, cx: &App) {
        let id = self.world.path();
        let choice = toml::Table::from_iter([(
            group.to_owned(),
            toml::Value::Table(toml::Table::from_iter([("effect".to_owned(), effect.into())])),
        )]);
        let worlds = self.settings.settings.worlds.get_or_insert_default();
        let table = worlds.entry(id.to_owned()).or_insert_with(|| toml::Value::Table(Default::default()));
        if self.world_settings.ignored_table {
            *table = toml::Value::Table(Default::default());
            self.world_settings.ignored_table = false;
        }
        if let Some(table) = table.as_table_mut() {
            let section = table.entry(group.to_owned()).or_insert_with(|| toml::Value::Table(Default::default()));
            if let Some(section) = section.as_table_mut() {
                section.insert("effect".into(), effect.into());
            }
        }
        if let Some(path) = &cx.global::<commands::RememberedFile>().0
            && let Err(error) = graffitty_client_config::remembered::remember(
                path,
                toml::Table::from_iter([("worlds".to_owned(), toml::Value::Table(toml::Table::from_iter([(id.to_owned(), toml::Value::Table(choice))])))]),
            )
        {
            self.messages.warn(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Declared, FlatWorld, Scenery, Setting, Sheet, configure, effective_window, menu_table, setting_is};
    use graffitty_client_config::config::{
        BlurMaterial, MacosWindow, Settings, TerminalSection, UiScale, WindowDecorations,
        WindowSection, WindowsWindow,
    };
    use graffitty_world_core::scenery::{Lighting, Weather};

    /// A world that declares no settings of its own.
    fn check(table: &toml::Value, id: &str, user: Option<&TerminalSection>) -> Result<FlatWorld, Vec<String>> {
        super::check(table, id, user, &Declared::default())
    }

    fn set_setting(table: Option<&toml::Value>, id: &str, setting: &str, value: &toml::Value, user: Option<&TerminalSection>) -> Result<toml::Value, String> {
        super::set_setting(table, id, setting, value, user, &Declared::default())
    }

    #[test]
    fn a_world_checks_the_settings_it_declares() {
        let declared: Declared = serde_json::from_value(serde_json::json!({
            "fog.density": {"type": "number", "default": 0.3, "min": 0, "max": 1},
            "time": {"type": "string", "default": "day", "choices": ["day", "night"]},
        })).unwrap();
        let read = |source: &str| super::check(&table(source), HILL, None, &declared);
        let world = read("[fog]\ndensity = 1").unwrap();
        assert_eq!(world.declared["fog.density"], Setting::Number(1.));
        assert_eq!(world.declared["time"], Setting::String("day".into()));
        for (source, error) in [
            ("[fog]\ndensity = 2", "worlds.snowy-hill.fog.density must be between 0 and 1"),
            ("[fog]\ncolor = 'red'", "Unknown setting worlds.snowy-hill.fog.color"),
            ("fog = 1", "worlds.snowy-hill.fog must be a table"),
            ("time = 'dusk'", "worlds.snowy-hill.time must be one of \"day\", \"night\""),
            ("time = ['day']", "worlds.snowy-hill.time must be a single value"),
            ("clouds = true", "Unknown setting worlds.snowy-hill.clouds"),
        ] {
            assert_eq!(read(source).err().unwrap(), [error], "{source}");
        }

        // A menu entry is ticked at the default, changes the value, and is refused as the file is.
        let applied = |table: Option<&toml::Value>| {
            let mut settings = Settings::default();
            settings.worlds.get_or_insert_default().extend(table.map(|table| (HILL.to_owned(), table.clone())));
            let world = super::check(table.unwrap_or(&toml::Value::Table(Default::default())), HILL, None, &declared).unwrap();
            world.applied_table(&settings, HILL).unwrap().into_owned()
        };
        let set = |table: &toml::Value, setting: &str, value: toml::Value| super::set_setting(Some(table), HILL, setting, &value, None, &declared);
        let start = applied(None);
        assert!(setting_is(Some(&start), HILL, "time", &"day".into()));
        let night = applied(Some(&set(&start, "time", "night".into()).unwrap()));
        assert!(setting_is(Some(&night), HILL, "time", &"night".into()));
        assert!(setting_is(Some(&night), HILL, "fog.density", &0.3.into()));
        assert_eq!(set(&night, "time", 3.into()).unwrap_err(), "worlds.snowy-hill.time must be a string");
        assert_eq!(set(&night, "fog.color", "red".into()).unwrap_err(), "Unknown setting fog.color");
        assert_eq!(set(&night, "fog", 1.into()).unwrap_err(), "Unknown setting fog");
    }

    /// A fictional personal landscape.
    const HILL: &str = "snowy-hill";

    fn table(source: &str) -> toml::Value {
        toml::Value::Table(source.parse().unwrap())
    }

    #[test]
    fn flat_3d_defaults_to_fly_away_without_an_effect_override() {
        let (world, warning) = configure(&mut Settings::default(), &FlatWorld::default(), super::framing::World::Flat3D);
        assert!(warning.is_none());
        assert_eq!(world.session_switch, super::session_transition::Mode::FlyAway);
    }

    #[test]
    fn three_d_worlds_default_to_fly_away_and_in_and_keep_overrides() {
        for id in [HILL, "bistro"] {
            assert!(setting_is(None, id, "session_switch.effect", &"fly_away_and_in".into()));
            let flat = set_setting(None, id, "session_switch.effect", &"fly_away".into(), None).unwrap();
            assert!(setting_is(Some(&flat), id, "session_switch.effect", &"fly_away".into()));
        }
        assert!(setting_is(None, "flat-2d", "session_switch.effect", &"fly_away".into()));
        assert!(setting_is(None, "flat-3d", "session_switch.effect", &"fly_away".into()));
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn landscapes_and_bistro_configure_fly_away_and_in_unless_set() {
        use super::{framing::World, session_transition::Mode};
        for (world, id) in [(World::Custom(HILL), HILL), (World::Bistro, "bistro")] {
            let mut settings = Settings::default();
            assert_eq!(configure(&mut settings, &FlatWorld::default(), world).0.session_switch, Mode::FlyAwayAndIn);
            settings.worlds.get_or_insert_default().insert(id.into(), table("[session_switch]\neffect = 'none'"));
            assert_eq!(configure(&mut settings, &FlatWorld::default(), world).0.session_switch, Mode::None);
            // A rejected table keeps the world's default.
            settings.worlds.as_mut().unwrap().insert(id.into(), table("[session_switch]\nmax_blocks = 4"));
            assert_eq!(configure(&mut settings, &FlatWorld::default(), world).0.session_switch, Mode::FlyAwayAndIn);
        }
    }

    #[test]
    fn a_valid_table_sets_the_world() {
        let world = check(&table("[tab_switch]\neffect = 'none'\n[session_switch]\neffect = 'fly_away_and_in'\nfly_dense_count = 9\n[terminal_window]\ncorner_radius = 0\nblur_radius = 4.5"), "flat-3d", None).unwrap();
        assert_eq!(world.tab_switch, super::tab_transition::Mode::None);
        assert_eq!(world.session_switch, super::session_transition::Mode::FlyAwayAndIn);
        assert_eq!(world.corner_radius, 0.);
        assert_eq!(world.session_table["fly_dense_count"], 9);
    }

    #[test]
    fn flat_session_flight_limits_reject_invalid_ratios_and_density_without_leaking_between_worlds() {
        for key in ["fly_ratio_sparse", "fly_ratio_dense"] {
            for bad in ["-0.1", "1.1", "nan", "inf"] {
                let input = table(&format!("[session_switch]\n{key} = {bad}"));
                assert!(check(&input, "flat-3d", None).is_err(), "{key}={bad}");
            }
        }
        for count in [0, -1, 1_000_001] {
            let input = table(&format!("[session_switch]\nfly_dense_count = {count}"));
            assert!(check(&input, "flat-3d", None).is_err(), "{count}");
        }
        let custom = check(&table("[session_switch]
fly_ratio_sparse = 0.7
fly_ratio_dense = 0.2
fly_dense_count = 500
[terminal_window]
padding = [1, 2, 3, 4]"), "flat-3d", None).unwrap();
        assert_eq!(custom.session_table["fly_ratio_sparse"], 0.7);
        assert_eq!(custom.session_table["fly_ratio_dense"], 0.2);
        assert_eq!(custom.session_table["fly_dense_count"], 500);
        assert_eq!(custom.padding, [1., 2., 3., 4.]);
        let other = check(&table(""), "flat-2d", None).unwrap();
        assert!(other.session_table.get("fly_dense_count").is_none());
        assert_eq!(other.padding, [8.; 4]);
    }

    #[test]
    fn an_invalid_table_is_rejected_not_clamped() {
        assert!(check(&table("[terminal_window]\ncorner_radius = 99"), "flat-2d", None).is_err());
        assert!(check(&table("[terminal_window]\ncorner_radius = 1.5"), "flat-2d", None).is_err());
        assert!(check(&table("[tab_switch]\neffect = 'spin'"), "flat-2d", None).is_err());
        assert!(check(&table("[session_switch]\nmax_blocks = 4"), "flat-2d", None).is_err());
        assert!(check(&table("weather = 'rain'"), "flat-2d", None).is_err());
    }

    #[test]
    fn empty_world_groups_still_require_a_known_name() {
        assert!(check(&table("[session_switch]"), "flat-2d", None).is_ok());
        assert_eq!(
            check(&table("[session_swtich]"), "flat-2d", None).err().unwrap(),
            ["Unknown setting worlds.flat-2d.session_swtich"]
        );
    }

    #[test]
    fn menu_edits_start_from_the_world_that_was_applied() {
        let id = "flat-2d";
        let mut settings = Settings::default();
        settings.worlds.get_or_insert_default().insert(id.into(), table("[terminal_window]\ncorner_radius = 99"));
        let (world, warning) = configure(&mut settings, &FlatWorld::default(), super::framing::World::Flat2D);
        assert!(warning.is_some());
        let active = world.applied_table(&settings, id);
        let active = active.as_deref();
        assert!(setting_is(active, id, "terminal_window.corner_radius", &12.into()));
        let changed = set_setting(active, id, "tab_switch.effect", &"none".into(), None).unwrap();
        settings.worlds.as_mut().unwrap().insert(id.into(), changed);
        let (edited, warning) = configure(&mut settings, &world, super::framing::World::Flat2D);
        assert!(warning.is_none());
        assert_eq!(edited.tab_switch, super::tab_transition::Mode::None);
        assert_eq!(edited.corner_radius, 12.);
    }

    #[test]
    fn a_world_setting_is_checked_set_and_refused_as_world_config() {
        let none = toml::Value::from("none");
        assert!(setting_is(None, "flat-2d", "tab_switch.effect", &"push_pull".into()));
        assert!(!setting_is(None, "flat-2d", "tab_switch.effect", &none));
        assert!(setting_is(None, "flat-2d", "terminal_window.corner_radius", &toml::Value::Float(12.)));
        let changed = set_setting(None, "flat-2d", "tab_switch.effect", &none, None).unwrap();
        assert!(setting_is(Some(&changed), "flat-2d", "tab_switch.effect", &none));
        let again = set_setting(Some(&changed), "flat-2d", "terminal_window.corner_radius", &toml::Value::Integer(0), None).unwrap();
        assert!(setting_is(Some(&again), "flat-2d", "tab_switch.effect", &none));
        assert!(set_setting(Some(&changed), "flat-2d", "tab_switch.effect", &"spin".into(), None).is_err());
        assert!(set_setting(None, "flat-2d", "weather.kind", &"rain".into(), None).unwrap_err().starts_with("Unknown setting"));
        assert!(set_setting(None, "flat-2d", "tab_switch", &none, None).is_err());
    }

    #[test]
    fn world_style_fonts_require_a_regular_font_after_merging() {
        let style = table("[terminal]\nfont_bold_path = 'Bold.ttf'");
        assert!(check(&style, "flat-2d", None).is_err());
        let user = TerminalSection {
            font_regular_path: Some("Regular.ttf".into()),
            font_bold_path: Some("Bold.ttf".into()),
            ..Default::default()
        };
        assert!(check(&style, "flat-2d", Some(&user)).is_ok());
        let clear = table("[terminal]\nfont_regular_path = ''");
        assert!(check(&clear, "flat-2d", Some(&user)).is_err());
    }

    #[test]
    fn a_world_terminal_table_overrides_the_users_and_is_checked_as_terminal() {
        let user = TerminalSection { font_size: Some(14), ligatures: Some(true), ..Default::default() };
        let world = check(&table("[terminal]\nfont_size = 18\n[terminal_window]\nblur_radius = 8"), "flat-2d", Some(&user)).unwrap();
        assert_eq!(world.blur_radius, 8.);
        assert!(world.terminal_overlay.is_some());
        assert!(check(&table("[terminal]\nfont_size = 'big'"), "flat-2d", Some(&user)).is_err());
        assert!(check(&table("[terminal]\nweather = 1"), "flat-2d", Some(&user)).is_err());
        assert!(check(&table("terminal = 3"), "flat-2d", Some(&user)).is_err());
    }

    #[test]
    fn switching_worlds_restores_the_users_terminal_and_keeps_edits() {
        let mut settings = Settings { terminal: Some(TerminalSection { font_size: Some(14), ..Default::default() }), ..Default::default() };
        let worlds = settings.worlds.get_or_insert_default();
        worlds.insert("flat-2d".into(), table("[terminal]\nfont_size = 18"));
        let (flat, warning) = configure(&mut settings, &FlatWorld::default(), super::framing::World::Flat2D);
        assert!(warning.is_none());
        assert_eq!(settings.terminal.as_ref().unwrap().font_size, Some(18));
        // An edit while the world is active outlives it; the override does not.
        settings.terminal.as_mut().unwrap().ligatures = Some(false);
        let (_, _) = configure(&mut settings, &flat, super::framing::World::Flat3D);
        let terminal = settings.terminal.unwrap();
        assert_eq!((terminal.font_size, terminal.ligatures), (Some(14), Some(false)));
    }

    #[test]
    fn terminal_window_padding_and_blur_defaults_are_stored_and_queried() {
        assert_eq!(FlatWorld::default().padding, [8., 8., 8., 8.]);
        assert!(setting_is(None, "flat-2d", "terminal_window.blur_radius", &toml::Value::Integer(0)));
        assert!(setting_is(
            None,
            "flat-2d",
            "terminal_window.padding",
            &toml::Value::Array(vec![toml::Value::Integer(8); 4]),
        ));
        let world = check(&table("[terminal_window]\npadding = [4, 12.5, 4, 16]"), "flat-2d", None).unwrap();
        assert_eq!(world.padding, [4., 12.5, 4., 16.]);
        assert!(check(&table("[terminal_window]\npadding = [-1, 8, 8, 8]"), "flat-2d", None).is_err());
        assert!(check(&table("[terminal_window]\npadding = [8, 8]"), "flat-2d", None).is_err());
    }

    #[test]
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    fn a_personal_landscape_defaults_to_the_landscape_settings() {
        let (world, warning) = configure(&mut Settings::default(), &FlatWorld::default(), super::framing::World::Custom(HILL));
        assert!(warning.is_none());
        assert_eq!(world.landscape, super::LandscapeSettings::default());
        assert!(setting_is(None, HILL, "weather.kind", &"snow".into()));
        assert!(setting_is(None, HILL, "weather.intensity", &toml::Value::Float(1.4)));
        assert!(setting_is(None, HILL, "weather.opacity", &toml::Value::Float(0.4)));
        assert!(setting_is(None, HILL, "lighting.strength", &toml::Value::Float(0.6)));
        assert!(setting_is(None, HILL, "lighting.minimum", &toml::Value::Integer(0)));
        assert!(setting_is(None, HILL, "lighting.maximum", &toml::Value::Float(1.4)));
        assert!(setting_is(None, HILL, "surface_order", &toml::Value::Array(Vec::new())));
    }

    #[test]
    fn a_landscape_table_sets_weather_lighting_and_surface_order() {
        // Any personal ID takes the same settings; none is a named exception.
        for id in [HILL, "quiet-meadow"] {
            let world = check(
                &table("surface_order = [3, 1]\n[weather]\nkind = 'rain'\nintensity = 3\n[lighting]\nminimum = 0.2\nmaximum = 2\n[tab_switch]\neffect = 'none'"),
                id,
                None,
            )
            .unwrap();
            assert_eq!(world.landscape.weather, Weather { kind: "rain".into(), intensity: 3., opacity: 0.4 }, "{id}");
            assert_eq!(world.landscape.lighting, Lighting { strength: 0.6, minimum: 0.2, maximum: 2. }, "{id}");
            assert_eq!(world.landscape.surface_order, [3, 1], "{id}");
            assert_eq!(world.landscape.ordered_space_indices(4), [2, 0, 1, 3], "{id}");
            assert_eq!(world.tab_switch, super::tab_transition::Mode::None, "{id}");
        }
        // Every group is optional: an empty table keeps the defaults.
        assert_eq!(check(&table(""), HILL, None).unwrap().landscape, super::LandscapeSettings::default());
    }

    #[test]
    fn an_invalid_landscape_table_is_rejected_with_references_messages() {
        let errors = |source: &str| check(&table(source), HILL, None).err().unwrap();
        assert_eq!(errors("[weather]\nkind = 1"), ["Invalid type for worlds.snowy-hill.weather.kind"]);
        assert_eq!(errors("[lighting]\nstrength = 'bright'"), ["Invalid type for worlds.snowy-hill.lighting.strength"]);
        assert_eq!(errors("surface_order = [1, 1.5]"), ["Invalid type for worlds.snowy-hill.surface_order"]);
        assert_eq!(errors("weather = 'rain'"), ["worlds.snowy-hill.weather must be a table"]);
        assert_eq!(errors("[weather]\ndepth = 1"), ["Unknown setting worlds.snowy-hill.weather.depth"]);
        assert_eq!(errors("[sky]\nkind = 'rain'"), ["Unknown setting worlds.snowy-hill.sky"]);
        assert_eq!(errors("[weather]\nkind = 'hail'\nopacity = 2"), ["weather.opacity must be between 0 and 1", "Invalid weather.kind"]);
        assert_eq!(errors("[lighting]\nminimum = 1.5"), ["lighting.minimum must be between 0 and 1.4"]);
        assert_eq!(errors("surface_order = [0, 2, 2]"), ["surface_order entries must be between 1 and 10", "surface_order must not repeat a space"]);
        // Landscape keys stay unknown to the flat worlds.
        assert!(check(&table("surface_order = [1]"), "flat-3d", None).is_err());
        assert!(check(&table("[lighting]\nstrength = 1"), "flat-2d", None).is_err());
    }

    #[test]
    fn landscape_menu_settings_are_checked_set_and_refused() {
        let none = toml::Value::from("none");
        let changed = set_setting(None, HILL, "weather.kind", &none, None).unwrap();
        assert!(setting_is(Some(&changed), HILL, "weather.kind", &none));
        assert!(!setting_is(Some(&changed), HILL, "weather.kind", &"snow".into()));
        let changed = set_setting(Some(&changed), HILL, "weather.intensity", &toml::Value::Integer(3), None).unwrap();
        assert!(setting_is(Some(&changed), HILL, "weather.intensity", &toml::Value::Float(3.)));
        assert!(setting_is(Some(&changed), HILL, "weather.kind", &none));
        let order = toml::Value::Array(vec![toml::Value::Integer(2)]);
        let changed = set_setting(Some(&changed), HILL, "surface_order", &order, None).unwrap();
        assert!(setting_is(Some(&changed), HILL, "surface_order", &order));
        assert_eq!(check(&changed, HILL, None).unwrap().landscape.weather, Weather { kind: "none".into(), intensity: 3., opacity: 0.4 });
        assert!(set_setting(Some(&changed), HILL, "weather.kind", &"hail".into(), None).unwrap_err().contains("Invalid weather.kind"));
        assert!(set_setting(Some(&changed), HILL, "weather.intensity", &toml::Value::Integer(99), None).is_err());
        assert!(set_setting(Some(&changed), HILL, "weather.kind", &toml::Value::Integer(1), None).unwrap_err().starts_with("Invalid type"));
        assert!(set_setting(Some(&changed), HILL, "surface_order", &toml::Value::Array(vec![toml::Value::Integer(11)]), None).is_err());
        assert!(set_setting(None, HILL, "weather.depth", &toml::Value::Integer(1), None).unwrap_err().starts_with("Unknown setting"));
        assert!(set_setting(None, HILL, "weather", &none, None).unwrap_err().starts_with("Unknown setting"));
        assert!(set_setting(None, "flat-2d", "surface_order", &order, None).unwrap_err().starts_with("Unknown setting"));
    }

    #[test]
    fn reference_world_settings_keys_keep_weather_and_transitions() {
        let source = "render_scale = 0.6\nmotion_render_scale = 0.5\n\
            [sheet]\npadding = 24\ncontent_gloss = 0.3\ncorner_radius = 12.5\nedge_blur = 0\n\
            [window]\nmax_fps = 60\ninactive_max_fps = 20\nbackground_blur = false\n[window.macos]\nblur_radius = 10\n\
            [tab_switch]\neffect = 'none'\n[session_switch]\neffect = 'none'\n";
        for id in ["bistro", HILL] {
            let world = check(&table(source), id, None).unwrap();
            assert_eq!((world.scenery.render_scale, world.scenery.motion_render_scale), (0.6, 0.5), "{id}");
            assert_eq!(world.scenery.sheet, Sheet { padding: 24., content_gloss: 0.3, corner_radius: 12.5, edge_blur: 0. });
            assert_eq!(world.scenery.window.as_ref().unwrap()["max_fps"].as_integer(), Some(60));
            assert_eq!(world.tab_switch, super::tab_transition::Mode::None);
            assert_eq!(world.session_switch, super::session_transition::Mode::None);
        }
        // The report's case: a render scale no longer costs a landscape its rain.
        let world = check(&table("render_scale = 0.6\n[weather]\nkind = 'rain'"), HILL, None).unwrap();
        assert_eq!(world.landscape.weather.kind, "rain");
    }

    #[test]
    fn scenery_defaults_follow_each_worlds_settings_class() {
        assert_eq!((Scenery::default().render_scale, Scenery::default().motion_render_scale), (1., 1.));
        assert_eq!(Scenery::default().sheet, Sheet { padding: 24., content_gloss: 0., corner_radius: 18., edge_blur: 32. });
        // Bistro and personal landscapes share WorldSettings' defaults; an
        // empty or partial table keeps them.
        for id in ["bistro", HILL] {
            assert_eq!(check(&table(""), id, None).unwrap().scenery, Scenery::default(), "{id}");
        }
        let world = check(&table("[weather]\nkind = 'none'"), HILL, None).unwrap();
        assert_eq!(world.scenery, Scenery::default());
        let world = check(&table("render_scale = 0.5"), HILL, None).unwrap();
        assert_eq!((world.scenery.render_scale, world.scenery.motion_render_scale), (0.5, 1.));
    }

    #[test]
    fn scenery_keys_are_checked_with_references_messages() {
        let errors = |source: &str| check(&table(source), "bistro", None).err().unwrap();
        assert_eq!(errors("render_scale = 0.1"), ["render_scale must be between 0.25 and 1.0"]);
        assert_eq!(errors("motion_render_scale = 2"), ["motion_render_scale must be between 0.25 and 1.0"]);
        assert_eq!(errors("render_scale = nan"), ["render_scale must be between 0.25 and 1.0"]);
        assert_eq!(errors("[sheet]\npadding = -1\ncontent_gloss = 2"), ["sheet.padding must be between 0 and 10000", "sheet.content_gloss must be between 0 and 1"]);
        assert_eq!(errors("[sheet]\nedge_blur = 10001"), ["sheet.edge_blur must be between 0 and 10000"]);
        assert_eq!(errors("render_scale = 'half'"), ["Invalid type for worlds.bistro.render_scale"]);
        assert_eq!(errors("[sheet]\ncorner_radius = '8'"), ["Invalid type for worlds.bistro.sheet.corner_radius"]);
        assert_eq!(errors("[sheet]\ndepth = 1"), ["Unknown setting worlds.bistro.sheet.depth"]);
        assert_eq!(errors("sheet = 3"), ["worlds.bistro.sheet must be a table"]);
        assert_eq!(errors("window = 3"), ["worlds.bistro.window must be a table"]);
        assert_eq!(errors("[window]\nmax_fps = 0"), ["worlds.bistro.window: window.max_fps must be between 1 and 240"]);
        assert!(errors("[window]\nopacity = 1")[0].starts_with("worlds.bistro.window: "));
        assert!(errors("[window.windows]\nblur_material = 'glass'")[0].starts_with("worlds.bistro.window: "));
        // Weather belongs to personal landscapes; Bistro still rejects it.
        assert_eq!(errors("[weather]\nkind = 'rain'"), ["Unknown setting worlds.bistro.weather"]);
        // WorldSettings' ranges come before the landscape's, as validate() runs them.
        assert_eq!(
            check(&table("render_scale = 2\n[weather]\nintensity = 1"), HILL, None).err().unwrap(),
            ["render_scale must be between 0.25 and 1.0"],
        );
    }

    #[test]
    fn flat_worlds_still_reject_scenery_keys() {
        for source in ["render_scale = 0.5", "motion_render_scale = 0.5", "[sheet]\npadding = 1", "[window]\nmax_fps = 60"] {
            for id in ["flat-2d", "flat-3d"] {
                let errors = check(&table(source), id, None).err().unwrap();
                assert!(errors[0].starts_with(&format!("Unknown setting worlds.{id}.")), "{id}: {source}: {errors:?}");
            }
        }
    }

    #[test]
    fn scenery_settings_are_set_and_refused_from_the_menu() {
        let changed = set_setting(None, "bistro", "render_scale", &toml::Value::Float(0.5), None).unwrap();
        assert!(setting_is(Some(&changed), "bistro", "render_scale", &toml::Value::Float(0.5)));
        let changed = set_setting(Some(&changed), "bistro", "sheet.padding", &toml::Value::Integer(12), None).unwrap();
        assert_eq!(check(&changed, "bistro", None).unwrap().scenery.sheet.padding, 12.);
        assert_eq!(
            set_setting(Some(&changed), "bistro", "render_scale", &toml::Value::Float(0.1), None).unwrap_err(),
            "render_scale must be between 0.25 and 1.0",
        );
        assert!(set_setting(None, HILL, "window.max_fps", &toml::Value::Integer(60), None).is_ok());
        assert!(set_setting(None, "flat-2d", "render_scale", &toml::Value::Float(0.5), None).unwrap_err().starts_with("Unknown setting"));
        assert!(set_setting(None, "bistro", "sheet", &toml::Value::Integer(1), None).unwrap_err().starts_with("Unknown setting"));
    }

    #[test]
    fn setting_defaults_belong_to_the_world_that_has_them() {
        let snow = toml::Value::from("snow");
        assert!(setting_is(None, HILL, "weather.kind", &snow));
        for id in ["flat-2d", "flat-3d", "bistro"] {
            // Landscape settings are not another world's, so their entries never tick.
            assert!(!setting_is(None, id, "weather.kind", &snow), "{id}");
            assert!(!setting_is(None, id, "lighting.strength", &toml::Value::Float(0.6)), "{id}");
            assert!(!setting_is(None, id, "surface_order", &toml::Value::Array(Vec::new())), "{id}");
        }
        // WorldSettings' defaults, by each world's class.
        assert!(setting_is(None, HILL, "render_scale", &toml::Value::Integer(1)));
        assert!(setting_is(None, HILL, "motion_render_scale", &toml::Value::Integer(1)));
        assert!(setting_is(None, "bistro", "render_scale", &toml::Value::Integer(1)));
        assert!(setting_is(None, "bistro", "sheet.padding", &toml::Value::Integer(24)));
        assert!(setting_is(None, "bistro", "sheet.content_gloss", &toml::Value::Integer(0)));
        for id in ["flat-2d", "flat-3d"] {
            assert!(!setting_is(None, id, "render_scale", &toml::Value::Integer(1)), "{id}");
            assert!(!setting_is(None, id, "sheet.padding", &toml::Value::Integer(24)), "{id}");
        }
        // Shared FlatWorldSettings groups keep their defaults everywhere.
        for id in ["flat-2d", "bistro", HILL] {
            assert!(setting_is(None, id, "tab_switch.effect", &"push_pull".into()), "{id}");
            assert!(setting_is(None, id, "terminal_window.corner_radius", &toml::Value::Integer(12)), "{id}");
        }
        // A written value still wins over the default.
        let table = table("render_scale = 0.6");
        assert!(setting_is(Some(&table), HILL, "render_scale", &toml::Value::Float(0.6)));
    }

    #[test]
    fn scenery_menu_table_inherits_global_window_values_overridden_by_world() {
        let global = WindowSection {
            decorations: Some(WindowDecorations::System),
            ui_scale: Some(UiScale::Fixed(1.5)),
            max_fps: Some(60),
            inactive_max_fps: Some(15),
            background_blur: Some(true),
            macos: Some(MacosWindow { blur_radius: Some(12) }),
            windows: Some(WindowsWindow { blur_material: Some(BlurMaterial::Mica) }),
        };

        for id in [HILL, "bistro"] {
            // Without any [worlds.<id>] table, scenery worlds inherit global [window] values.
            let inherited = menu_table(None, Some(&global), id);
            assert!(setting_is(inherited.as_ref(), id, "window.decorations", &"system".into()), "{id}");
            assert!(setting_is(inherited.as_ref(), id, "window.ui_scale", &toml::Value::Float(1.5)), "{id}");
            assert!(setting_is(inherited.as_ref(), id, "window.max_fps", &toml::Value::Integer(60)), "{id}");
            assert!(setting_is(inherited.as_ref(), id, "window.inactive_max_fps", &toml::Value::Integer(15)), "{id}");
            assert!(setting_is(inherited.as_ref(), id, "window.background_blur", &toml::Value::Boolean(true)), "{id}");
            assert!(setting_is(inherited.as_ref(), id, "window.macos.blur_radius", &toml::Value::Integer(12)), "{id}");
            assert!(setting_is(inherited.as_ref(), id, "window.windows.blur_material", &"mica".into()), "{id}");

            // Explicit world [window] keys override global values while siblings remain inherited.
            let raw = table("render_scale = 0.7\n[window]\nmax_fps = 90\nbackground_blur = false\n[window.macos]\nblur_radius = 40");
            let merged = menu_table(Some(&raw), Some(&global), id);
            assert!(setting_is(merged.as_ref(), id, "render_scale", &toml::Value::Float(0.7)), "{id}");
            assert!(setting_is(merged.as_ref(), id, "window.max_fps", &toml::Value::Integer(90)), "{id}");
            assert!(!setting_is(merged.as_ref(), id, "window.max_fps", &toml::Value::Integer(60)), "{id}");
            assert!(setting_is(merged.as_ref(), id, "window.background_blur", &toml::Value::Boolean(false)), "{id}");
            assert!(setting_is(merged.as_ref(), id, "window.macos.blur_radius", &toml::Value::Integer(40)), "{id}");
            assert!(setting_is(merged.as_ref(), id, "window.inactive_max_fps", &toml::Value::Integer(15)), "{id}");
            assert!(setting_is(merged.as_ref(), id, "window.decorations", &"system".into()), "{id}");
            assert!(setting_is(merged.as_ref(), id, "window.windows.blur_material", &"mica".into()), "{id}");

            // Raw writes still start from the raw world table without leaking global [window] keys.
            let written = set_setting(None, id, "window.max_fps", &toml::Value::Integer(90), None).unwrap();
            let written_window = written["window"].as_table().unwrap();
            assert_eq!(written_window.len(), 1);
            assert_eq!(written_window["max_fps"].as_integer(), Some(90));
            let after_write = menu_table(Some(&written), Some(&global), id);
            assert!(setting_is(after_write.as_ref(), id, "window.max_fps", &toml::Value::Integer(90)), "{id}");
            assert!(setting_is(after_write.as_ref(), id, "window.inactive_max_fps", &toml::Value::Integer(15)), "{id}");

            // Unset global and world keys fall back to WorldSettings defaults.
            let empty_window = WindowSection::default();
            assert_eq!(menu_table(None, Some(&empty_window), id), None);
            assert!(setting_is(None, id, "window.decorations", &"client".into()), "{id}");
            assert!(setting_is(None, id, "window.ui_scale", &"auto".into()), "{id}");
            assert!(setting_is(None, id, "window.max_fps", &toml::Value::Integer(120)), "{id}");
            assert!(setting_is(None, id, "window.inactive_max_fps", &toml::Value::Integer(30)), "{id}");
            assert!(setting_is(None, id, "window.background_blur", &toml::Value::Boolean(false)), "{id}");
            assert!(setting_is(None, id, "window.macos.blur_radius", &toml::Value::Integer(20)), "{id}");
            assert!(setting_is(None, id, "window.windows.blur_material", &"acrylic".into()), "{id}");
        }

        // Flat worlds never inherit global [window] values or defaults.
        for id in ["flat-2d", "flat-3d"] {
            let raw = table("[tab_switch]\neffect = 'none'");
            assert_eq!(menu_table(None, Some(&global), id), None);
            assert_eq!(menu_table(Some(&raw), Some(&global), id), Some(raw.clone()));
            assert!(!setting_is(menu_table(None, Some(&global), id).as_ref(), id, "window.max_fps", &toml::Value::Integer(60)), "{id}");
            assert!(!setting_is(None, id, "window.max_fps", &toml::Value::Integer(120)), "{id}");
        }
    }

    #[test]
    fn effective_window_respects_user_defaults_and_scenery_overrides() {
        let user_without_blur = WindowSection {
            max_fps: Some(75),
            inactive_max_fps: Some(20),
            macos: Some(MacosWindow { blur_radius: Some(14) }),
            windows: Some(WindowsWindow { blur_material: Some(BlurMaterial::Mica) }),
            ..Default::default()
        };
        let user_with_blur = WindowSection {
            background_blur: Some(true),
            ..user_without_blur.clone()
        };

        // Flat worlds always preserve the user's [window] verbatim.
        for id in ["flat-2d", "flat-3d"] {
            assert_eq!(effective_window(None, None, id), None, "{id}");
            assert_eq!(
                effective_window(Some(&user_without_blur), None, id),
                Some(user_without_blur.clone()),
                "{id}"
            );
        }

        // Scenery worlds default unset background_blur to false (WorldSettings._init),
        // preserve explicit user [window] values, and let world overrides win.
        for id in [HILL, "bistro"] {
            assert_eq!(
                effective_window(None, None, id),
                Some(WindowSection { background_blur: Some(false), ..Default::default() }),
                "{id}"
            );
            assert_eq!(
                effective_window(Some(&user_without_blur), None, id),
                Some(WindowSection { background_blur: Some(false), ..user_without_blur.clone() }),
                "{id}"
            );
            assert_eq!(
                effective_window(Some(&user_with_blur), None, id),
                Some(user_with_blur.clone()),
                "{id}"
            );

            let overlay = table("max_fps = 90\nbackground_blur = true\nui_scale = 1.5\ndecorations = 'system'\n[macos]\nblur_radius = 40")
                .as_table()
                .cloned()
                .unwrap();
            let merged = effective_window(Some(&user_without_blur), Some(&overlay), id).unwrap();
            assert_eq!(merged.max_fps, Some(90), "{id}");
            assert_eq!(merged.inactive_max_fps, Some(20), "{id}");
            assert_eq!(merged.background_blur, Some(true), "{id}");
            assert_eq!(merged.ui_scale, Some(UiScale::Fixed(1.5)), "{id}");
            assert_eq!(merged.decorations, Some(WindowDecorations::System), "{id}");
            assert_eq!(merged.macos, Some(MacosWindow { blur_radius: Some(40) }), "{id}");
            assert_eq!(merged.windows, Some(WindowsWindow { blur_material: Some(BlurMaterial::Mica) }), "{id}");
        }
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn entering_and_leaving_scenery_worlds_applies_and_restores_window_overrides() {
        use super::framing::World;

        let user_window = WindowSection {
            decorations: Some(WindowDecorations::Client),
            ui_scale: Some(UiScale::Fixed(1.25)),
            max_fps: Some(75),
            inactive_max_fps: Some(25),
            macos: Some(MacosWindow { blur_radius: Some(16) }),
            windows: Some(WindowsWindow { blur_material: Some(BlurMaterial::Mica) }),
            background_blur: None,
        };
        let mut settings = Settings {
            window: Some(user_window.clone()),
            terminal: Some(TerminalSection { font_size: Some(14), ..Default::default() }),
            ..Default::default()
        };
        let worlds = settings.worlds.get_or_insert_default();
        worlds.insert(
            HILL.into(),
            table("[window]\nmax_fps = 90\nbackground_blur = true\nui_scale = 'auto'\n[window.macos]\nblur_radius = 36\n[terminal]\nfont_size = 18"),
        );
        worlds.insert(
            "bistro".into(),
            table("[window]\ninactive_max_fps = 15\n[window.windows]\nblur_material = 'tabbed'"),
        );

        // Start in Flat2D: user [window] stays untouched.
        let (flat, warning) = configure(&mut settings, &FlatWorld::default(), World::Flat2D);
        assert!(warning.is_none());
        assert_eq!(settings.window, Some(user_window.clone()));

        // Enter the landscape: its overrides apply on top of user [window].
        let (hill, warning) = configure(&mut settings, &flat, World::Custom(HILL));
        assert!(warning.is_none());
        let active = settings.window.as_ref().unwrap();
        assert_eq!(active.max_fps, Some(90));
        assert_eq!(active.inactive_max_fps, Some(25));
        assert_eq!(active.background_blur, Some(true));
        assert_eq!(active.ui_scale, Some(UiScale::Auto));
        assert_eq!(active.macos, Some(MacosWindow { blur_radius: Some(36) }));
        assert_eq!(active.windows, Some(WindowsWindow { blur_material: Some(BlurMaterial::Mica) }));
        assert_eq!(hill.user_window(&settings), Some(&user_window));

        // Menu table still inherits the true user baseline, not the landscape's active overlay.
        let hill_menu = menu_table(hill.applied_table(&settings, HILL).as_deref(), hill.user_window(&settings), HILL);
        assert!(setting_is(hill_menu.as_ref(), HILL, "window.max_fps", &toml::Value::Integer(90)));
        assert!(setting_is(hill_menu.as_ref(), HILL, "window.inactive_max_fps", &toml::Value::Integer(25)));

        // Spawning another desktop window restores clean user [window] and [terminal].
        let mut child_settings = settings.clone();
        child_settings.terminal.as_mut().unwrap().ligatures = Some(false);
        hill.restore_user_overrides(&mut child_settings);
        assert_eq!(child_settings.window, Some(user_window.clone()));
        assert_eq!(child_settings.terminal.as_ref().unwrap().font_size, Some(14));
        assert_eq!(child_settings.terminal.as_ref().unwrap().ligatures, Some(false));

        // Switch landscape -> Bistro: its overrides do not leak; unset background_blur defaults false.
        let (bistro, warning) = configure(&mut settings, &hill, World::Bistro);
        assert!(warning.is_none());
        let active = settings.window.as_ref().unwrap();
        assert_eq!(active.max_fps, Some(75));
        assert_eq!(active.inactive_max_fps, Some(15));
        assert_eq!(active.background_blur, Some(false));
        assert_eq!(active.ui_scale, Some(UiScale::Fixed(1.25)));
        assert_eq!(active.macos, Some(MacosWindow { blur_radius: Some(16) }));
        assert_eq!(active.windows, Some(WindowsWindow { blur_material: Some(BlurMaterial::Tabbed) }));

        // Live edit in Bistro updates effective window while preserving user baseline.
        let edited = set_setting(bistro.applied_table(&settings, "bistro").as_deref(), "bistro", "window.max_fps", &toml::Value::Integer(45), bistro.user_terminal.as_ref()).unwrap();
        settings.worlds.as_mut().unwrap().insert("bistro".into(), edited);
        let (bistro_edited, warning) = configure(&mut settings, &bistro, World::Bistro);
        assert!(warning.is_none());
        assert_eq!(settings.window.as_ref().unwrap().max_fps, Some(45));
        assert_eq!(bistro_edited.user_window(&settings), Some(&user_window));

        // Invalid Bistro table falls back to user baseline + WorldSettings background_blur = false.
        settings.worlds.as_mut().unwrap().insert("bistro".into(), table("[window]\nmax_fps = 0"));
        let (bistro_fallback, warning) = configure(&mut settings, &bistro_edited, World::Bistro);
        assert!(warning.is_some());
        assert_eq!(settings.window.as_ref().unwrap().max_fps, Some(75));
        assert_eq!(settings.window.as_ref().unwrap().background_blur, Some(false));

        // Leave Bistro -> Flat3D: user [window] is restored verbatim (including background_blur = None).
        let (_, warning) = configure(&mut settings, &bistro_fallback, World::Flat3D);
        assert!(warning.is_none());
        assert_eq!(settings.window, Some(user_window));

        // Entering a landscape when user has no [window] at all applies background_blur = false,
        // and leaving restores None.
        let mut bare = Settings::default();
        let (bare_hill, warning) = configure(&mut bare, &FlatWorld::default(), World::Custom(HILL));
        assert!(warning.is_none());
        assert_eq!(bare.window, Some(WindowSection { background_blur: Some(false), ..Default::default() }));
        let (_, warning) = configure(&mut bare, &bare_hill, World::Flat2D);
        assert!(warning.is_none());
        assert_eq!(bare.window, None);
    }

    #[test]
    fn backdrop_and_backdrop_dof_settings_validate_and_apply() {
        // Flat worlds accept [backdrop] settings and reject scenery-only backdrop_dof.
        let flat = check(
            &table("[backdrop]\nmode = 'wallpaper'\nwallpaper = '/tmp/bg.png'\ncolor = '#07111a'\nopacity = 0.75"),
            "flat-2d",
            None,
        )
        .unwrap();
        assert_eq!(flat.backdrop.mode.as_deref(), Some("wallpaper"));
        assert_eq!(flat.backdrop.wallpaper.as_deref(), Some("/tmp/bg.png"));
        assert_eq!(flat.backdrop.color.as_deref(), Some("#07111a"));
        assert_eq!(flat.backdrop.opacity, Some(0.75));
        assert!(check(&table("backdrop_dof = false"), "flat-2d", None).is_err());

        // Validation rejects bad modes, colors, and out-of-range opacity.
        assert!(check(&table("[backdrop]\nmode = 'video'"), "flat-2d", None).is_err());
        assert!(check(&table("[backdrop]\ncolor = 'not-a-color'"), "flat-2d", None).is_err());
        assert!(check(&table("[backdrop]\nopacity = 1.5"), "flat-2d", None).is_err());

        // Scenery worlds default backdrop_dof = true and allow disabling it.
        assert!(setting_is(None, "bistro", "backdrop_dof", &toml::Value::Boolean(true)));
        assert!(setting_is(None, HILL, "backdrop_dof", &toml::Value::Boolean(true)));
        assert!(!setting_is(None, "flat-2d", "backdrop_dof", &toml::Value::Boolean(true)));
        let disabled = set_setting(None, "bistro", "backdrop_dof", &toml::Value::Boolean(false), None).unwrap();
        assert!(!check(&disabled, "bistro", None).unwrap().scenery.backdrop_dof);
        assert!(setting_is(Some(&disabled), "bistro", "backdrop_dof", &toml::Value::Boolean(false)));

        // SetWorldSetting works for backdrop keys.
        let changed = set_setting(None, "flat-2d", "backdrop.mode", &"transparent".into(), None).unwrap();
        assert!(setting_is(Some(&changed), "flat-2d", "backdrop.mode", &"transparent".into()));
        let changed = set_setting(Some(&changed), "flat-2d", "backdrop.color", &"#102030".into(), None).unwrap();
        assert!(setting_is(Some(&changed), "flat-2d", "backdrop.color", &"#102030".into()));
    }

    #[test]
    fn world_terminal_overlay_updates_and_restores_key_bindings() {
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use graffitty_client_core::key_bindings::{Decision, KeyChord};
        use std::path::Path;

        let doc = parse(
            r#"
            [terminal]
            leader = "Space"
            key_sequences = [{ keys = ["Leader", "F"], action = "search" }]
            [worlds.flat-2d.terminal]
            leader = "Ctrl+G"
            key_sequences = [{ keys = ["Leader", "T"], action = "activate_key_table:nav" }]
            [worlds.flat-2d.terminal.key_tables.nav]
            bindings = [{ key = "J", action = "scroll_page_down" }]
            [worlds.flat-2d.terminal.modal_key_bindings]
            quick_select = [{ key = "Q", action = "cancel" }]
            "#,
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let mut resolved = resolve_documents(vec![doc], Platform::Macos).unwrap();
        let (flat2d, warning) = configure(&mut resolved.settings, &FlatWorld::default(), super::framing::World::Flat2D);
        assert!(warning.is_none());
        let mut kb = super::commands::terminal_key_bindings_for(&resolved, Platform::Macos);
        assert_eq!(kb.press(&KeyChord::new("G", true, false, false, false), "g", false, Some(1)), Decision::Consume);
        assert_eq!(
            kb.press(&KeyChord::new("T", false, false, false, false), "t", false, Some(1)),
            Decision::Action("activate_key_table:nav".into())
        );
        assert!(kb.action("activate_key_table:nav", Some(1)));
        assert_eq!(kb.active_table(), Some("nav"));
        assert_eq!(kb.modal_action("quick_select", &KeyChord::new("Q", false, false, false, false)), Some("cancel"));

        let (_, warning) = configure(&mut resolved.settings, &flat2d, super::framing::World::Flat3D);
        assert!(warning.is_none());
        let mut restored = super::commands::terminal_key_bindings_for(&resolved, Platform::Macos);
        assert_eq!(restored.press(&KeyChord::new("Space", false, false, false, false), "space", false, Some(1)), Decision::Consume);
        assert_eq!(
            restored.press(&KeyChord::new("F", false, false, false, false), "f", false, Some(1)),
            Decision::Action("search".into())
        );
        assert_eq!(restored.modal_action("quick_select", &KeyChord::new("Escape", false, false, false, false)), Some("cancel"));
    }

    #[test]
    fn world_terminal_overlay_updates_and_restores_tool_options() {
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use std::path::Path;

        let doc = parse(
            r#"
            [worlds.flat-2d.terminal]
            iskeyword = ["@", "48-57", "_", "192-255", "-"]
            quick_select_patterns = ["ISSUE-\\d+"]
            quick_select_defaults = false
            quick_select_alphabet = "xy"
            "#,
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let mut resolved = resolve_documents(vec![doc], Platform::Macos).unwrap();
        let mut mirror =
            graffitty_client_core::mirror::Mirror::new(20, 4, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"foo-bar\r\n");
        let yank_word = |mirror: &mut graffitty_client_core::mirror::Mirror| -> Option<String> {
            mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
            let mut copied = None;
            for key in ["g", "g", "y", "i", "w"] {
                let (_, effect) = mirror
                    .tools
                    .key(&mut mirror.vt, &serde_json::json!({"action": "key", "key": key}))
                    .unwrap();
                if effect.copy.is_some() {
                    copied = effect.copy;
                }
            }
            copied
        };

        let (flat2d, warning) = configure(&mut resolved.settings, &FlatWorld::default(), super::framing::World::Flat2D);
        assert!(warning.is_none());
        crate::terminal::apply_tools(&mut mirror, resolved.settings.terminal.as_ref());
        assert_eq!(yank_word(&mut mirror).as_deref(), Some("foo-bar"));
        assert_eq!(mirror.tools.quick_preferences.patterns, vec!["ISSUE-\\d+".to_owned()]);
        assert!(!mirror.tools.quick_preferences.defaults);
        assert_eq!(mirror.tools.quick_preferences.alphabet, "xy");

        let (_, warning) = configure(&mut resolved.settings, &flat2d, super::framing::World::Flat3D);
        assert!(warning.is_none());
        crate::terminal::apply_tools(&mut mirror, resolved.settings.terminal.as_ref());
        assert_eq!(yank_word(&mut mirror).as_deref(), Some("foo"));
        assert_eq!(mirror.tools.quick_preferences, Default::default());
    }

    #[test]
    fn bistro_terminal_window_blur_radius_parses_validates_and_reaches_configured_world() {
        // Config path: `[worlds.bistro.terminal_window] blur_radius = 8` must parse,
        // round-trip, reject out-of-range values without clamping, and configure
        // World::Bistro.
        assert!(setting_is(None, "bistro", "terminal_window.blur_radius", &toml::Value::Integer(0)));

        let parsed = check(&table("[terminal_window]\nblur_radius = 8"), "bistro", None).unwrap();
        assert_eq!(parsed.blur_radius, 8.);

        let updated = set_setting(None, "bistro", "terminal_window.blur_radius", &toml::Value::Integer(8), None).unwrap();
        assert!(setting_is(Some(&updated), "bistro", "terminal_window.blur_radius", &toml::Value::Integer(8)));
        assert_eq!(check(&updated, "bistro", None).unwrap().blur_radius, 8.);

        // `dock_slide::live_world` keeps backdrop sampling live whenever glass blur
        // is enabled behind a translucent pane, and disables it for opaque panes or blur == 0.
        assert!(!crate::dock_slide::live_world(crate::framing::World::Flat2D, 0., 0.85));
        assert!(crate::dock_slide::live_world(crate::framing::World::Flat2D, parsed.blur_radius, 0.85));
        assert!(!crate::dock_slide::live_world(crate::framing::World::Flat2D, parsed.blur_radius, 1.0));

        for bad in [
            "[terminal_window]\nblur_radius = -1",
            "[terminal_window]\nblur_radius = 33",
            "[terminal_window]\nblur_radius = nan",
        ] {
            assert_eq!(
                check(&table(bad), "bistro", None).err().unwrap(),
                ["terminal_window.blur_radius must be between 0 and 32 pixels"],
                "{bad}"
            );
        }
        assert_eq!(
            check(&table("[terminal_window]\nblur_radius = '8'"), "bistro", None).err().unwrap(),
            ["Invalid type for worlds.bistro.terminal_window.blur_radius"],
        );

        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        {
            use super::framing::World;
            let mut settings = Settings::default();
            settings
                .worlds
                .get_or_insert_default()
                .insert("bistro".into(), table("[terminal_window]\nblur_radius = 8"));
            settings.worlds.as_mut().unwrap().insert(
                HILL.into(),
                table("render_scale = 0.75\nbackdrop_dof = true\n[weather]\nkind = 'rain'\n[terminal_window]\nblur_radius = 8"),
            );

            // Bistro and its presets receive `[worlds.bistro.terminal_window] blur_radius = 8`.
            let (bistro, warning) = configure(&mut settings, &FlatWorld::default(), World::Bistro);
            assert!(warning.is_none());
            assert_eq!(bistro.blur_radius, 8.);
            assert!(crate::dock_slide::live_world(World::Bistro, bistro.blur_radius, 0.85));
            let (bistro_preset, warning) = configure(&mut settings, &bistro, World::Preset("bistro", "night"));
            assert!(warning.is_none());
            assert_eq!(bistro_preset.blur_radius, 8.);

            // Personal landscapes and their presets preserve blur_radius alongside scenery/weather keys.
            let (hill, warning) = configure(&mut settings, &bistro_preset, World::Custom(HILL));
            assert!(warning.is_none());
            assert_eq!(hill.blur_radius, 8.);
            assert!(crate::dock_slide::live_world(World::Custom(HILL), hill.blur_radius, 0.85));
            assert_eq!(hill.scenery.render_scale, 0.75);
            assert_eq!(hill.landscape.weather.kind, "rain");
            let (hill_preset, warning) = configure(&mut settings, &hill, World::Preset(HILL, "night"));
            assert!(warning.is_none());
            assert_eq!(hill_preset.blur_radius, 8.);

            // Leaving external landscapes for Flat 2D / Flat 3D must not leak landscape blur_radius.
            let (flat2d, warning) = configure(&mut settings, &hill_preset, World::Flat2D);
            assert!(warning.is_none());
            assert_eq!(flat2d.blur_radius, 0.);
            assert!(!crate::dock_slide::live_world(World::Flat2D, flat2d.blur_radius, 0.85));
            let (flat3d, warning) = configure(&mut settings, &flat2d, World::Flat3D);
            assert!(warning.is_none());
            assert_eq!(flat3d.blur_radius, 0.);

            settings
                .worlds
                .as_mut()
                .unwrap()
                .insert("bistro".into(), table("[terminal_window]\nblur_radius = 33"));
            let (fallback, warning) = configure(&mut settings, &flat3d, World::Bistro);
            assert!(warning.is_some());
            assert_eq!(fallback.blur_radius, 0.);
        }
    }

    #[test]
    fn flat_3d_and_bistro_blur_radius_load_per_world_and_preserve_terminal_alpha() {
        // Config assertions: blur_radius defaults to 0, rejects -1 and 33 on flat-3d, loads 4 for
        // flat-3d and 8 for bistro from client.toml, and preserves user terminal.background.alpha
        // = 0.85.
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use std::path::Path;

        assert_eq!(FlatWorld::default().blur_radius, 0.);
        assert!(setting_is(None, "flat-3d", "terminal_window.blur_radius", &toml::Value::Integer(0)));
        assert!(check(&table("[terminal_window]\nblur_radius = -1"), "flat-3d", None).is_err());
        assert!(check(&table("[terminal_window]\nblur_radius = 33"), "flat-3d", None).is_err());

        let doc = parse(
            r#"
            [terminal.background]
            alpha = 0.85
            [worlds.flat-3d.terminal_window]
            blur_radius = 4
            [worlds.bistro.terminal_window]
            blur_radius = 8
            "#,
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let mut settings = resolve_documents(vec![doc], Platform::Macos).unwrap().settings;
        let alpha = |s: &Settings| s.terminal.as_ref().and_then(|t| t.background.as_ref()).and_then(|b| b.alpha);
        assert_eq!(alpha(&settings), Some(0.85));

        let (flat3d, warning) = configure(&mut settings, &FlatWorld::default(), super::framing::World::Flat3D);
        assert!(warning.is_none());
        assert_eq!(flat3d.blur_radius, 4.);
        assert_eq!(alpha(&settings), Some(0.85));

        let bistro_table = settings.worlds.as_ref().unwrap().get("bistro").unwrap();
        let checked_bistro = check(bistro_table, "bistro", settings.terminal.as_ref()).unwrap();
        assert_eq!(checked_bistro.blur_radius, 8.);
        assert_eq!(alpha(&settings), Some(0.85));

        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        {
            let (bistro, warning) = configure(&mut settings, &flat3d, super::framing::World::Bistro);
            assert!(warning.is_none());
            assert_eq!(bistro.blur_radius, 8.);
            assert_eq!(alpha(&settings), Some(0.85));
        }
    }

    /// Persistence and reload precedence: `setting_value` reads defaults and
    /// updated values (and `None` for missing keys), `set_setting` +
    /// `remembered::remember` persists choices for the next launch while refusing
    /// `[worlds.<id>.terminal]`, and `client.toml` keys win over remembered
    /// choices while preserving remembered siblings.
    #[test]
    fn remembered_world_setting_survives_reload_below_client_toml() {
        use super::setting_value;
        use graffitty_client_config::{bindings::Platform, config::Dirs, remembered};

        assert_eq!(setting_value(None, HILL, "weather.kind"), Some("snow".into()));
        assert_eq!(setting_value(None, HILL, "weather.intensity"), Some(toml::Value::Float(1.4)));
        assert_eq!(setting_value(None, HILL, "weather"), None);
        assert_eq!(setting_value(None, HILL, "weather.depth"), None);

        let dir = tempfile::tempdir().unwrap();
        let remembered_path = dir.path().join("remembered.toml");
        let client_empty = dir.path().join("empty.toml");
        let client_pinned = dir.path().join("pinned.toml");
        std::fs::write(&client_empty, "[terminal]\nfont_size = 14\n").unwrap();
        std::fs::write(
            &client_pinned,
            format!(
                "[worlds.{HILL}.weather]\nkind = 'rain'\n[worlds.flat-2d.tab_switch]\neffect = 'push_pull'\n"
            ),
        )
        .unwrap();

        let hill_table = set_setting(None, HILL, "weather.kind", &"none".into(), None).unwrap();
        assert_eq!(setting_value(Some(&hill_table), HILL, "weather.kind"), Some("none".into()));
        assert_eq!(setting_value(Some(&hill_table), HILL, "weather.depth"), None);
        let hill_table = set_setting(
            Some(&hill_table),
            HILL,
            "weather.intensity",
            &toml::Value::Integer(3),
            None,
        )
        .unwrap();

        // Rejected edits fail without altering the prior valid table.
        assert!(set_setting(Some(&hill_table), HILL, "weather.kind", &"hail".into(), None).is_err());
        assert!(set_setting(Some(&hill_table), HILL, "weather.intensity", &toml::Value::Integer(99), None).is_err());
        assert!(set_setting(Some(&hill_table), HILL, "weather.kind", &toml::Value::Integer(1), None).is_err());
        assert!(
            set_setting(Some(&hill_table), HILL, "weather.depth", &toml::Value::Integer(1), None)
                .unwrap_err()
                .starts_with("Unknown setting")
        );
        assert!(
            set_setting(Some(&hill_table), HILL, "weather", &"none".into(), None)
                .unwrap_err()
                .starts_with("Unknown setting")
        );
        assert_eq!(
            check(&hill_table, HILL, None).unwrap().landscape.weather,
            Weather { kind: "none".into(), intensity: 3., opacity: 0.4 }
        );

        let flat_table = set_setting(None, "flat-2d", "tab_switch.effect", &"none".into(), None).unwrap();
        let flat_table = set_setting(
            Some(&flat_table),
            "flat-2d",
            "terminal_window.corner_radius",
            &toml::Value::Integer(4),
            None,
        )
        .unwrap();
        let mut worlds = toml::Table::new();
        worlds.insert(HILL.into(), hill_table);
        worlds.insert("flat-2d".into(), flat_table);
        let mut root = toml::Table::new();
        root.insert("worlds".into(), toml::Value::Table(worlds));
        remembered::remember(&remembered_path, root).unwrap();

        // Terminal overrides are user-owned and never accepted into remembered.toml.
        let terminal_only: toml::Table = "[worlds.flat-2d.terminal]\nfont_size = 21\n".parse().unwrap();
        assert!(remembered::remember(&remembered_path, terminal_only).is_err());

        // Next launch without world overrides loads the remembered choices.
        let mut next = remembered::load(
            &[client_empty],
            Some(remembered_path.as_path()),
            Platform::Linux,
            &Dirs::default(),
        )
        .unwrap()
        .settings;
        let loaded_hill = check(
            next.worlds.as_ref().unwrap().get(HILL).unwrap(),
            HILL,
            next.terminal.as_ref(),
        )
        .unwrap();
        assert_eq!(loaded_hill.landscape.weather.kind, "none");
        assert_eq!(loaded_hill.landscape.weather.intensity, 3.);
        let (loaded_flat, warning) = configure(&mut next, &FlatWorld::default(), super::framing::World::Flat2D);
        assert!(warning.is_none());
        assert_eq!(loaded_flat.tab_switch, super::tab_transition::Mode::None);
        assert_eq!(loaded_flat.corner_radius, 4.);

        // Next launch with pinned client.toml keys lets client.toml win per key
        // while keeping remembered sibling keys intact.
        let mut pinned = remembered::load(
            &[client_pinned],
            Some(remembered_path.as_path()),
            Platform::Linux,
            &Dirs::default(),
        )
        .unwrap()
        .settings;
        let merged_hill = check(
            pinned.worlds.as_ref().unwrap().get(HILL).unwrap(),
            HILL,
            pinned.terminal.as_ref(),
        )
        .unwrap();
        assert_eq!(merged_hill.landscape.weather.kind, "rain");
        assert_eq!(merged_hill.landscape.weather.intensity, 3.);
        let (pinned_flat, warning) = configure(&mut pinned, &FlatWorld::default(), super::framing::World::Flat2D);
        assert!(warning.is_none());
        assert_eq!(pinned_flat.tab_switch, super::tab_transition::Mode::PushPull);
        assert_eq!(pinned_flat.corner_radius, 4.);

        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        {
            let (pinned_hill, warning) =
                configure(&mut pinned, &pinned_flat, super::framing::World::Custom(HILL));
            assert!(warning.is_none());
            assert_eq!(pinned_hill.landscape.weather.kind, "rain");
            assert_eq!(pinned_hill.landscape.weather.intensity, 3.);
        }
    }

    /// Missing boundary, typed-conversion, combined sheet + session_switch
    /// tuning, and multi-document layering + caller-terminal isolation
    /// assertions.
    #[test]
    fn scenery_rejects_nan_padding_zero_render_scales_and_keeps_session_tuning_with_sheet() {
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use std::path::Path;

        assert_eq!(
            check(&table("[sheet]\npadding = nan"), "bistro", None).err().unwrap(),
            ["sheet.padding must be between 0 and 10000"],
        );
        assert_eq!(
            check(&table("[sheet]\npadding = 'wide'"), "bistro", None).err().unwrap(),
            ["Invalid type for worlds.bistro.sheet.padding"],
        );
        assert_eq!(
            check(&table("[sheet]\npaddng = 1"), "bistro", None).err().unwrap(),
            ["Unknown setting worlds.bistro.sheet.paddng"],
        );
        assert_eq!(
            check(&table("render_scale = 0"), "bistro", None).err().unwrap(),
            ["render_scale must be between 0.25 and 1.0"],
        );
        assert_eq!(
            check(&table("motion_render_scale = 0"), "bistro", None).err().unwrap(),
            ["motion_render_scale must be between 0.25 and 1.0"],
        );
        assert_eq!(
            check(&table("motion_render_scale = nan"), "bistro", None).err().unwrap(),
            ["motion_render_scale must be between 0.25 and 1.0"],
        );
        assert_eq!(
            check(&table("[session_switch]\nfly_ratio_dense = nan"), "bistro", None).err().unwrap(),
            ["session_switch.fly_ratio_dense must be between 0 and 1"],
        );
        assert_eq!(
            check(&table("[session_switch]\nfly_dense_count = 2.5"), "bistro", None).err().unwrap(),
            ["Invalid type for worlds.bistro.session_switch.fly_dense_count"],
        );
        assert_eq!(
            check(&table("surface_order = ['3']"), HILL, None).err().unwrap(),
            ["Invalid type for worlds.snowy-hill.surface_order"],
        );

        // Sheet corner_radius and shared session_switch tuning coexist cleanly.
        for id in ["bistro", HILL] {
            let combined = check(
                &table(
                    "[sheet]\ncorner_radius = 31\n\
                     [session_switch]\nfly_ratio_sparse = 0.8\nfly_ratio_dense = 0.25\nfly_dense_count = 400",
                ),
                id,
                None,
            )
            .unwrap();
            assert_eq!(combined.scenery.sheet.corner_radius, 31., "{id}");
            assert_eq!(combined.session_table["fly_ratio_sparse"], 0.8, "{id}");
            assert_eq!(combined.session_table["fly_ratio_dense"], 0.25, "{id}");
            assert_eq!(combined.session_table["fly_dense_count"], 400, "{id}");
            assert_eq!(
                super::session_transition::Mode::configured(id, &combined.session_table),
                super::session_transition::Mode::FlyAwayAndIn,
                "{id}"
            );
        }

        // Layered client.toml world tables merge key-by-key and isolate caller terminal state.
        let base = parse(
            "[terminal]\nfont_size = 23\n[worlds.bistro]\nsheet.padding = 42\nterminal.font_size = 27\n",
            Path::new("/cfg/base.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let specific = parse(
            "[worlds.bistro.terminal.background]\nalpha = 0.4\n",
            Path::new("/cfg/specific.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let resolved = resolve_documents(vec![base, specific], Platform::Linux).unwrap();
        let user = resolved.settings.terminal.as_ref().unwrap();
        assert_eq!(user.font_size, Some(23));
        let bistro = check(
            resolved.settings.worlds.as_ref().unwrap().get("bistro").unwrap(),
            "bistro",
            Some(user),
        )
        .unwrap();
        assert_eq!(bistro.scenery.sheet.padding, 42.);
        let effective =
            super::overlay_terminal(Some(user), bistro.terminal_overlay.as_ref().unwrap()).unwrap();
        assert_eq!(effective.font_size, Some(27));
        assert!((effective.background.as_ref().unwrap().alpha.unwrap() - 0.4).abs() < 1e-6);
        assert_eq!(
            user.font_size,
            Some(23),
            "checking a world table must not mutate caller terminal settings"
        );
    }

    #[test]
    fn flying_share_set_setting_accepts_valid_values_and_preserves_table_on_rejection() {
        let mut current: Option<toml::Value> = None;
        for (setting, field, valid, invalid) in [
            ("session_switch.fly_ratio_sparse", "fly_ratio_sparse", toml::Value::Float(0.25), toml::Value::Float(1.1)),
            ("session_switch.fly_ratio_dense", "fly_ratio_dense", toml::Value::Float(0.25), toml::Value::Float(1.1)),
            ("session_switch.fly_dense_count", "fly_dense_count", toml::Value::Integer(500), toml::Value::Integer(0)),
        ] {
            let updated = set_setting(current.as_ref(), "flat-3d", setting, &valid, None).unwrap();
            assert!(set_setting(Some(&updated), "flat-3d", setting, &invalid, None).is_err(), "{setting} should reject {invalid}");
            let checked = check(&updated, "flat-3d", None).unwrap();
            match &valid {
                toml::Value::Float(v) => assert_eq!(checked.session_table[field], *v),
                toml::Value::Integer(v) => assert_eq!(checked.session_table[field], *v),
                _ => unreachable!(),
            }
            current = Some(updated);
        }
    }
}
