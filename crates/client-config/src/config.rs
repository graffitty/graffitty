//! The `client.toml` document: schema validation, overlay merging, platform
//! filtering, and resolution for frontends.
//!
//! Value ranges that worlds also enforce on their programmatic settings remain
//! in the frontend's typed settings validators; this layer owns syntax, types,
//! names, enumerations, colors, menus, rules, and bindings.
use crate::bindings::{
    Action, InputConfig, MODAL_ACTIONS, MODAL_MODES, PerOs, Platform, PrefixConfig,
    ResolvedBindings, Shortcuts, default_bindings, parse_chord, valid_terminal_action,
};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "client.toml";

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(transparent)]
pub struct Color(String);

impl Color {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let hex = text.strip_prefix('#').unwrap_or_default();
        if text == "none"
            || ([3, 4, 6, 8].contains(&hex.len()) && hex.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            Ok(Self(text))
        } else {
            Err(D::Error::custom(format!(
                "invalid color {text:?}; expected #RGB, #RGBA, #RRGGBB, #RRGGBBAA, or \"none\""
            )))
        }
    }
}

macro_rules! names {
    ($name:ident { $($variant:ident = $text:literal),* $(,)? }) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
        pub enum $name { $(#[serde(rename = $text)] $variant),* }
    };
}

names!(CursorShape { Auto = "auto", Block = "block", Bar = "bar", Beam = "beam", Underline = "underline", Hollow = "hollow" });
names!(ClipboardRead { Deny = "deny", Ask = "ask", Allow = "allow" });
names!(CopyOnSelect { None = "none", Primary = "primary", Clipboard = "clipboard", Both = "both" });
names!(CursorBlink { Auto = "auto", On = "on", Off = "off" });
names!(WindowDecorations { Client = "client", System = "system" });
names!(BlurMaterial { Acrylic = "acrylic", Mica = "mica", Tabbed = "tabbed" });
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub enum UiScale {
    #[serde(rename = "auto")]
    Auto,
    #[serde(untagged)]
    Fixed(f64),
}
names!(TrailStyle { Smear = "smear", Blaze = "blaze", Lightning = "lightning" });
names!(ParticlePreset { None = "none", Sparks = "sparks", Dots = "dots", Fireworks = "fireworks", Flames = "flames", Glitter = "glitter" });
names!(RuleEvent { AppChanged = "app_changed", FocusChanged = "focus_changed", Active = "active" });

macro_rules! section {
    ($name:ident { $($field:ident : $kind:ty),* $(,)? }) => {
        #[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(#[serde(default, skip_serializing_if = "Option::is_none")] pub $field: Option<$kind>,)*
        }
    };
}

section!(WorldSection {
    path: String,
    runtime_dirs: Vec<String>,
});
section!(MacosWindow { blur_radius: i64 });
section!(WindowsWindow {
    blur_material: BlurMaterial
});
section!(WindowSection {
    decorations: WindowDecorations,
    ui_scale: UiScale,
    max_fps: i64,
    inactive_max_fps: i64,
    background_blur: bool,
    macos: MacosWindow,
    windows: WindowsWindow,
});
// Effect settings and named profiles are inline client.toml tables.
names!(EffectZoomMode { Typing = "typing", Adaptive = "adaptive" });
names!(EffectShape { Flat = "flat", Saddle = "saddle" });
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum EffectGroupLimit { Enabled(bool), Gap(f64) }
section!(EffectCamera {
    zoom: f64, drift_px: f64, drift_speed: f64, shake_px: f64, shake_seconds: f64,
    tilt_limit_deg: f64, dof_blur_amount: f64, dof_blur_tint: Color,
    dof_blur_tint_strength: f64, decay: f64, overscroll: f64,
    left_preserving_cursor_follow_threshold: f64, top_preserving_cursor_follow_threshold: f64,
    zoom_sensitivity: f64, zoom_mode: EffectZoomMode, adaptive_zoom_in_seconds: f64,
    adaptive_zoom_out_seconds: f64, adaptive_group: BTreeMap<String, EffectGroupLimit>,
    graphics_plane_tilt_scale: f64, graphics_plane_lift: f64,
});
section!(EffectSheet {
    ripple: f64, typing_shape: EffectShape, curvature_deg: f64,
    ripple_wavelength: f64, ripple_speed: f64, ripple_falloff: f64,
    edge_margin: f64, corner_radius: f64, edge_blur: f64, edge_shadow: f64,
    edge_shadow_width: f64, content_gloss: f64,
});
section!(EffectLighting { strength: f64, minimum: f64, maximum: f64, color: Color });
section!(EffectSplash { scale: f64, speed: f64, life: f64 });
section!(EffectBehavior { enter_duration: f64, idle_after: f64, leave_duration: f64 });
section!(EffectTuning {
    camera: EffectCamera, sheet: EffectSheet, lighting: EffectLighting,
    splash: EffectSplash, behavior: EffectBehavior,
});

impl EffectTuning {
    /// Renderer assignments normalized once at the Rust configuration boundary.
    pub fn options(&self) -> Vec<(String, String, serde_json::Value)> {
        let value = serde_json::to_value(self).expect("effect settings serialize");
        let mut result = Vec::new();
        for (group, values) in value.as_object().unwrap() {
            for (key, value) in values.as_object().unwrap() {
                let (section, key) = match (group.as_str(), key.as_str()) {
                    ("camera", "zoom" | "drift_px" | "drift_speed" | "shake_px" | "shake_seconds" | "tilt_limit_deg")
                    | ("sheet", "ripple") => ("state.typing".into(), format!("{group}.{key}")),
                    ("splash", _) => ("scene.typing".into(), format!("splash_{key}")),
                    ("behavior", _) => ("behavior".into(), key.clone()),
                    _ => (format!("scene.{group}"), key.clone()),
                };
                result.push((section, key, value.clone()));
            }
        }
        result
    }

    fn validate(&self) -> Result<(), String> {
        for (_, key, value) in self.options() {
            if let Some(number) = value.as_f64() {
                let (min, max) = match key.as_str() {
                    "camera.zoom" => (0.1, 10.0),
                    "camera.tilt_limit_deg" | "curvature_deg" => (0.0, 90.0),
                    "adaptive_zoom_in_seconds" | "adaptive_zoom_out_seconds" | "splash_life" => (0.001, 60.0),
                    "content_gloss" | "edge_shadow" | "left_preserving_cursor_follow_threshold" | "top_preserving_cursor_follow_threshold" => (0.0, 1.0),
                    _ => (0.0, 10000.0),
                };
                if !number.is_finite() || number < min || number > max {
                    return Err(format!("effects.{key} must be finite and between {min} and {max}"));
                }
            }
        }
        if let Some(groups) = self.camera.as_ref().and_then(|c| c.adaptive_group.as_ref()) {
            for (name, limit) in groups {
                if !["main_view", "filetree", "chromium", "spawned", "graph"].contains(&name.as_str()) {
                    return Err(format!("Unknown effects.camera.adaptive_group relation {name}"));
                }
                if let EffectGroupLimit::Gap(gap) = limit {
                    if name == "main_view" || !gap.is_finite() || !(0.0..=1.0).contains(gap) {
                        return Err(format!("Invalid effects.camera.adaptive_group.{name}"));
                    }
                }
            }
        }
        Ok(())
    }
}

section!(EffectProfilesSection {
    terminal: TerminalEffectsSection,
    profile: String,
    profiles: BTreeMap<String, EffectTuning>,
    camera: EffectCamera,
    sheet: EffectSheet,
    lighting: EffectLighting,
    splash: EffectSplash,
    behavior: EffectBehavior,
    // Effects switched off at startup, by effect name (the `ToggleEffect` switches).
    disabled: Vec<String>,
});
/// What the active effects profile replaced, key by key (Godot's
/// EffectProfiles `_replaced`): choosing another profile restores exactly
/// those values, so edits made elsewhere (Effects…) to other keys survive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileOverlay {
    replaced: Vec<(Vec<String>, Option<toml::Value>)>,
}

fn leaves(table: &toml::Table, prefix: &mut Vec<String>, out: &mut Vec<(Vec<String>, toml::Value)>) {
    for (key, value) in table {
        prefix.push(key.clone());
        match value {
            toml::Value::Table(inner) => leaves(inner, prefix, out),
            value => out.push((prefix.clone(), value.clone())),
        }
        prefix.pop();
    }
}

fn leaf<'a>(table: &'a toml::Table, path: &[String]) -> Option<&'a toml::Value> {
    let (last, parents) = path.split_last()?;
    let mut table = table;
    for key in parents {
        table = table.get(key)?.as_table()?;
    }
    table.get(last)
}

fn set_leaf(table: &mut toml::Table, path: &[String], value: Option<toml::Value>) {
    let Some((last, parents)) = path.split_last() else { return };
    let mut table = table;
    for key in parents {
        let entry = table.entry(key.clone()).or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let Some(inner) = entry.as_table_mut() else { return };
        table = inner;
    }
    match value {
        Some(value) => {
            table.insert(last.clone(), value);
        }
        None => {
            table.remove(last);
        }
    }
}

impl EffectProfilesSection {
    /// EffectProfiles.apply: restore what the previous profile replaced, then
    /// overlay `profile` (None for World Default and Off), recording what it
    /// replaces in `overlay`.
    pub fn select_profile(&mut self, overlay: &mut ProfileOverlay, profile: Option<&EffectTuning>) {
        let mut table = toml::Table::try_from(self.tuning()).expect("effect tuning serializes");
        for (path, previous) in overlay.replaced.drain(..).rev() {
            set_leaf(&mut table, &path, previous);
        }
        if let Some(profile) = profile {
            let mut options = Vec::new();
            leaves(&toml::Table::try_from(profile).expect("profile serializes"), &mut Vec::new(), &mut options);
            for (path, value) in options {
                overlay.replaced.push((path.clone(), leaf(&table, &path).cloned()));
                set_leaf(&mut table, &path, Some(value));
            }
        }
        let tuning: EffectTuning = table.try_into().expect("validated effect tuning");
        self.camera = tuning.camera;
        self.sheet = tuning.sheet;
        self.lighting = tuning.lighting;
        self.splash = tuning.splash;
        self.behavior = tuning.behavior;
    }

    pub fn tuning(&self) -> EffectTuning {
        EffectTuning { camera: self.camera.clone(), sheet: self.sheet.clone(),
            lighting: self.lighting.clone(), splash: self.splash.clone(), behavior: self.behavior.clone() }
    }
    pub fn named_profiles(&self) -> BTreeMap<String, EffectTuning> {
        let mut profiles: BTreeMap<String, EffectTuning> = toml::from_str(include_str!("../defaults/effect-profiles.toml"))
            .expect("built-in effect profiles validate");
        profiles.extend(self.profiles.clone().unwrap_or_default());
        profiles
    }

    pub fn profile_options(&self) -> BTreeMap<String, Vec<(String, String, serde_json::Value)>> {
        self.named_profiles().into_iter().map(|(name, tuning)| (name, tuning.options())).collect()
    }
}

section!(TilingSection {
    enabled: bool,
    gap: f64
});
section!(PowerSection {
    enabled: bool,
    battery_world: String,
    external_world: String,
    follow_changes: bool
});
section!(BackgroundSection {
    color: Color,
    alpha: f64
});
section!(SmearTrail { color: Color });
section!(BlazeTrail {
    duration: f64,
    color: Color,
    accent_color: Color
});
section!(LightningTrail {
    duration: f64,
    color: Color,
    glow_color: Color,
    jaggedness: f64,
    core_width: f64,
    glow_width: f64,
});
section!(CursorTrailSection {
    style: TrailStyle,
    delay_ms: i64,
    decay: [f64; 2],
    start_threshold: [f64; 2],
    smear: SmearTrail,
    blaze: BlazeTrail,
    lightning: LightningTrail,
});
section!(TypingParticlesSection {
    preset: ParticlePreset,
    amount: i64,
    scale: f64,
});
section!(TypingPaneZoomSection { scale: f64 });
section!(TerminalEffectsSection {
    cursor_trail: CursorTrailSection,
    typing_particles: TypingParticlesSection,
    typing_pane_zoom: TypingPaneZoomSection,
});

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SymbolMap {
    pub first: u32,
    pub last: u32,
    pub family: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MouseBinding {
    pub button: u32,
    pub modifiers: u32,
    pub action: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KeyBindingEntry {
    pub key: String,
    pub action: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KeySequence {
    pub keys: Vec<String>,
    pub action: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct KeyTable {
    pub bindings: Vec<KeyBindingEntry>,
    pub sequences: Vec<KeySequence>,
    pub one_shot: bool,
    pub timeout_ms: i64,
}

impl Default for KeyTable {
    fn default() -> Self {
        Self {
            bindings: Vec::new(),
            sequences: Vec::new(),
            one_shot: true,
            timeout_ms: 1000,
        }
    }
}

section!(TerminalSection {
    mouse_bindings: Vec<MouseBinding>, mouse_bypass_modifiers: u32,
    modal_key_bindings: BTreeMap<String, Vec<KeyBindingEntry>>,
    leader: String, sequence_timeout_ms: i64,
    key_sequences: Vec<KeySequence>, key_tables: BTreeMap<String, KeyTable>,
    font_family: String, font_fallbacks: Vec<String>,
    font_regular_path: String, font_bold_path: String, font_italic_path: String, font_bold_italic_path: String,
    font_size: i64, ligatures: bool, line_height: f64, column_width: f64,
    font_features: BTreeMap<String, i64>, font_variations: BTreeMap<String, f64>, symbol_maps: Vec<SymbolMap>,
    foreground: Color, palette: Vec<Color>, palette_overrides: BTreeMap<String, Color>,
    selection_foreground: Color, selection_background: Color,
    cursor_color: Color, cursor_shape: CursorShape, cursor_blink: CursorBlink, cursor_blink_interval_ms: i64,
    cursor_beam_thickness: f64, cursor_underline_thickness: f64,
    text_outline: bool, text_outline_width: f64, text_outline_color: Color,
    background: BackgroundSection,
    clipboard_read: ClipboardRead, clipboard_write: bool, open_hyperlinks: bool, hyperlink_patterns: Vec<String>, hyperlink_handler: Vec<String>,
    scroll_multiplier: f64, selection_word_boundaries: String, iskeyword: Vec<String>, copy_on_select: CopyOnSelect,
    quick_select_patterns: Vec<String>, quick_select_defaults: bool, quick_select_alphabet: String,
    audible_bell: bool, visual_bell_duration_ms: i64, visual_bell_color: Color,
});

/// Menu-only commands that are not bindable actions.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
#[serde(untagged)]
pub enum MenuAction {
    Action(Action),
    Special(MenuSpecial),
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub enum MenuSpecial {
    SwitchWorld,
    /// Sets one of the active world's `[worlds.<id>]` settings.
    SetWorldSetting,
    Separator,
}

impl MenuAction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Action(action) => action.name(),
            Self::Special(MenuSpecial::SwitchWorld) => "SwitchWorld",
            Self::Special(MenuSpecial::SetWorldSetting) => "SetWorldSetting",
            Self::Special(MenuSpecial::Separator) => "Separator",
        }
    }
}

impl<'de> Deserialize<'de> for MenuAction {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        match name.as_str() {
            "SwitchWorld" => Ok(Self::Special(MenuSpecial::SwitchWorld)),
            "SetWorldSetting" => Ok(Self::Special(MenuSpecial::SetWorldSetting)),
            "Separator" => Ok(Self::Special(MenuSpecial::Separator)),
            _ => Action::from_name(&name)
                .map(Self::Action)
                .ok_or_else(|| D::Error::custom(format!("unknown menu action {name:?}"))),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    /// Menu path such as "View::World::Bistro".
    pub label: String,
    pub action: MenuAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The panel folder an `OpenPanel` entry toggles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The text a `SendText` entry writes to the focused terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Restricts the entry to these platforms; omitted means all platforms.
    #[serde(default, skip_serializing)]
    pub os: Option<Vec<Platform>>,
    /// Shows the entry only while the world with this manifest id is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    /// The dotted `[worlds.<id>]` key a `SetWorldSetting` entry sets, such as
    /// "weather.kind". The world's settings class owns its type and range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
    /// The value a `SetWorldSetting` entry sets: a string, number or boolean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<toml::Value>,
}

section!(MenuSection { items: Vec<MenuItem> });

names!(TouchKeyName {
    Copy = "copy", Paste = "paste",
    Escape = "escape", Tab = "tab", Ctrl = "ctrl", Alt = "alt", Shift = "shift",
    Left = "left", Down = "down", Up = "up", Right = "right",
    Backspace = "backspace", Delete = "delete",
    Home = "home", End = "end", PageUp = "page_up", PageDown = "page_down"
});
names!(TouchButton { Keyboard = "keyboard", TextSize = "text_size", Microphone = "microphone" });

/// A key on the touch key strip: one of the built-in keys, or a labelled key
/// that taps a registry action. New kinds of control (holds, drags, choosers)
/// are frontend features, not configuration.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(untagged)]
pub enum TouchKey {
    Key(TouchKeyName),
    Action(TouchAction),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TouchAction {
    /// The text the key shows.
    pub label: String,
    pub action: Action,
    /// The text a `SendText` key writes to the focused terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl<'de> Deserialize<'de> for TouchKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match toml::Value::deserialize(deserializer)? {
            toml::Value::String(name) => TouchKeyName::deserialize(toml::Value::String(name.clone()))
                .map(TouchKey::Key)
                .map_err(|_| D::Error::custom(format!(
                    "unknown touch key {name:?}; use copy, paste, escape, tab, ctrl, alt, shift, left, down, up, right, home, end, page_up, page_down, delete, backspace, or {{ label, action }}"
                ))),
            value @ toml::Value::Table(_) => TouchAction::deserialize(value)
                .map(TouchAction::into)
                .map_err(|error| D::Error::custom(format!("touch key: {error}"))),
            other => Err(D::Error::custom(format!(
                "touch key must be a key name or {{ label, action }}, not {}",
                other.type_str()
            ))),
        }
    }
}

impl From<TouchAction> for TouchKey {
    fn from(action: TouchAction) -> Self {
        TouchKey::Action(action)
    }
}

// Touch controls: the key strip above the soft keyboard and the floating
// buttons, in the order they appear. Omitted lists keep the defaults.
// `scroll_fingers` is how many fingers scroll a terminal: 1 (the default)
// or 3, which leaves one finger to select text. View → Terminal Touch
// Scrolling remembers the choice.
section!(TouchSection {
    keys: Vec<TouchKey>,
    buttons: Vec<TouchButton>,
    scroll_fingers: u8
});

/// The shipped key strip, left to right. A narrow screen shows the start and
/// scrolls sideways to the navigation and deletion keys.
pub const DEFAULT_TOUCH_KEYS: [TouchKeyName; 17] = [
    TouchKeyName::Copy, TouchKeyName::Paste,
    TouchKeyName::Escape, TouchKeyName::Tab, TouchKeyName::Ctrl, TouchKeyName::Alt,
    TouchKeyName::Shift, TouchKeyName::Left, TouchKeyName::Down, TouchKeyName::Up,
    TouchKeyName::Right,
    TouchKeyName::Home, TouchKeyName::End, TouchKeyName::PageUp, TouchKeyName::PageDown,
    TouchKeyName::Delete, TouchKeyName::Backspace,
];
/// The shipped floating buttons.
pub const DEFAULT_TOUCH_BUTTONS: [TouchButton; 3] =
    [TouchButton::Keyboard, TouchButton::TextSize, TouchButton::Microphone];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Names {
    One(String),
    Many(Vec<String>),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub enum RuleAction {
    SettleEffects,
    DisableEffects,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub event: RuleEvent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Names>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<Names>,
    pub action: RuleAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Vec<String>>,
}

/// The desktop status button is independent of touch buttons and key bindings.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct DictationSection {
    pub desktop_mic: bool,
}

impl Default for DictationSection {
    fn default() -> Self {
        Self { desktop_mic: true }
    }
}

/// One client.toml document. Every field is optional so files can be layered.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClientFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mods: Option<crate::mods::Registry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sounds: Option<SoundsSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<WorldSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiling: Option<TilingSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<EffectProfilesSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<PowerSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<PrefixConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bindings: Option<BTreeMap<Action, PerOs<Shortcuts>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<MenuSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dictation: Option<DictationSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch: Option<TouchSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<Rule>>,
    /// World-owned tables (`[worlds.<id>]`), opaque to the client like
    /// `[tool.<name>]` in pyproject.toml: only the named world reads one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worlds: Option<BTreeMap<String, toml::Value>>,
}

/// Client-side attention audio. Empty paths use the bundled sound.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SoundsSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<String>,
}

/// Settings without the sections that resolve into bindings, menus, and rules.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sounds: Option<SoundsSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<WorldSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiling: Option<TilingSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<EffectProfilesSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<PowerSection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalSection>,
    /// Always present: configured lists, or the defaults for omitted ones.
    pub touch: TouchSection,
    pub dictation: DictationSection,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worlds: Option<BTreeMap<String, toml::Value>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub mods: crate::mods::Registry,
    pub mod_order: Vec<String>,
    pub settings: Settings,
    pub bindings: ResolvedBindings,
    /// Configured menu entries for this platform; None keeps only built-ins.
    pub menu: Option<Vec<MenuItem>>,
    /// Configured rules; None keeps the frontend's default rules.
    pub rules: Option<Vec<Rule>>,
}

const FONT_PATHS: [&str; 4] = [
    "font_regular_path",
    "font_bold_path",
    "font_italic_path",
    "font_bold_italic_path",
];
const PATH_FIELDS: [(&str, &str); 5] = [
    ("sounds", "blocked"),
    ("sounds", "done"),
    ("world", "path"),
    ("power", "battery_world"),
    ("power", "external_world"),
];

/// Effect profiles every frontend provides. `world` keeps the world's own
/// effects; the others are frontend-owned presets that user profiles cannot replace.
pub const BUILTIN_EFFECT_PROFILES: [&str; 4] = ["world", "off", "mild", "exaggerated"];

/// Base directories that client paths may start from: `~` for home, and
/// `%(config)`, `%(data)`, `%(cache)`, `%(state)` for the app's stdpaths. The
/// frontend supplies its own stdpaths so the config and the app agree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dirs {
    pub home: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub data: Option<PathBuf>,
    pub cache: Option<PathBuf>,
    pub state: Option<PathBuf>,
}

impl Dirs {
    /// Resolve persistent client directories below the platform's private support
    /// folder. The OS can purge the separate cache without losing settings.
    pub fn mobile(home: PathBuf, support: &Path, cache: PathBuf) -> Self {
        Self {
            home: Some(home),
            config: Some(support.join("config")),
            data: Some(support.join("data")),
            state: Some(support.join("state")),
            cache: Some(cache),
        }
    }

    pub fn home(home: impl Into<PathBuf>) -> Self {
        Self { home: Some(home.into()), ..Self::default() }
    }

    /// Expand a leading `~`, `~/`, `%(kind)` or `%(kind)/`; other text is unchanged.
    pub fn expand(&self, text: &str) -> Result<String, String> {
        let (base, rest) = if let Some(placeholder) = text.strip_prefix("%(") {
            let (kind, rest) = placeholder
                .split_once(')')
                .ok_or_else(|| format!("{text:?}: unterminated %( placeholder"))?;
            let base = match kind {
                "config" => &self.config,
                "data" => &self.data,
                "cache" => &self.cache,
                "state" => &self.state,
                _ => {
                    return Err(format!(
                        "{text:?}: unknown placeholder %({kind}); use %(config), %(data), %(cache) or %(state)"
                    ));
                }
            };
            let base = base
                .as_ref()
                .ok_or_else(|| format!("{text:?}: the {kind} directory is unknown"))?;
            (base, rest)
        } else if let Some(rest) = text.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/')) {
            match &self.home {
                Some(home) => (home, rest),
                None => return Ok(text.into()),
            }
        } else {
            return Ok(text.into());
        };
        match rest {
            "" => Ok(base.display().to_string()),
            _ => match rest.strip_prefix('/') {
                // Joined as text: client paths use `/` on every platform, and
                // `Path::join` would put a `\` in the middle of one on Windows.
                Some(rest) if !rest.is_empty() => {
                    Ok(format!("{}/{rest}", base.display().to_string().trim_end_matches(['/', '\\'])))
                }
                _ => Err(format!("{text:?}: a placeholder must be followed by / and a path")),
            },
        }
    }
}

/// A relative `path` placed in `base`; a rooted one unchanged. Joined as
/// text, so the result keeps its `/` on Windows.
fn beside(base: &Path, path: String) -> String {
    let base = base.display().to_string();
    // `/fonts/x.ttf` is rooted on Windows without being absolute there, and
    // `C:fonts` names a drive, so neither belongs under `base`.
    let rooted = matches!(
        Path::new(&path).components().next(),
        Some(std::path::Component::RootDir | std::path::Component::Prefix(_))
    );
    if rooted || base.is_empty() {
        return path;
    }
    format!("{}/{path}", base.trim_end_matches(['/', '\\']))
}

/// A world value with a separator is a folder, placed like any client path,
/// unless the unexpanded value has the `<world>/<preset>` selection shape and
/// no such folder exists beside the config file. A bare value is a world id
/// and stays as written.
fn world_value(base: &Path, raw: &str, expanded: String) -> String {
    if !expanded.contains(['/', '\\']) {
        return expanded;
    }
    if raw == expanded && crate::world_selection_base(raw).is_some() {
        if base.as_os_str().is_empty() {
            return expanded;
        }
        let resolved = beside(base, expanded.clone());
        if !Path::new(&resolved).is_dir() {
            return expanded;
        }
        return resolved;
    }
    beside(base, expanded)
}

/// Resolve relative fonts, mods, world folders and world search directories
/// beside the document, even one named by a bare file name.
/// Expand `~` and `%(kind)` prefixes against `dirs` for all client paths.
pub fn parse(source: &str, path: &Path, dirs: &Dirs) -> Result<toml::Table, String> {
    let label = path.display();
    let mut table: toml::Table = source
        .parse()
        .map_err(|error: toml::de::Error| format!("{label}: {error}"))?;
    let file = ClientFile::deserialize(toml::Value::Table(table.clone()))
        .map_err(|error| format!("{label}: {error}"))?;
    validate_file(&file).map_err(|error| format!("{label}: {error}"))?;
    // `--config=client.toml` has an empty parent; its folder is the
    // working directory, so later lookups do not depend on a changed one.
    let base = if path.has_root() { Some(path.to_path_buf()) } else { std::path::absolute(path).ok() }
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let base = base.as_path();
    let expand =|text: &str| dirs.expand(text).map_err(|error| format!("{label}: {error}"));
    if let Some(terminal) = table
        .get_mut("terminal")
        .and_then(toml::Value::as_table_mut)
    {
        for key in FONT_PATHS {
            if let Some(toml::Value::String(value)) = terminal.get_mut(key) {
                if value.trim().is_empty() {
                    value.clear();
                } else {
                    *value = beside(base, expand(value)?);
                }
            }
        }
    }
    if let Some(toml::Value::Table(mods)) = table.get_mut("mods") {
        for (_, spec) in mods.iter_mut() {
            if let Some(toml::Value::String(value)) = spec.get_mut("entry") {
                if !value.starts_with("res://") {
                    *value = beside(base, expand(value)?);
                }
            }
        }
    }
    if let Some(toml::Value::Array(roots)) =
        table.get_mut("world").and_then(|world| world.get_mut("runtime_dirs"))
    {
        for root in roots {
            if let toml::Value::String(value) = root {
                *value = beside(base, expand(value)?);
            }
        }
    }
    for (section, key) in PATH_FIELDS {
        if let Some(toml::Value::String(value)) =
            table.get_mut(section).and_then(|value| value.get_mut(key))
        {
            let expanded = expand(value)?;
            *value = if section == "sounds" {
                expanded
            } else {
                world_value(base, value, expanded)
            };
        }
    }
    if let Some(toml::Value::Array(items)) =
        table.get_mut("menu").and_then(|menu| menu.get_mut("items"))
    {
        for item in items {
            if let Some(toml::Value::String(value)) = item.get_mut("path") {
                let expanded = expand(value)?;
                *value = world_value(base, value, expanded);
            }
        }
    }
    Ok(table)
}

/// Later tables override earlier ones key by key; arrays and scalars replace.
/// A binding replaces the whole earlier value for that action.
pub fn merge(base: &mut toml::Table, overlay: toml::Table) {
    for (key, value) in overlay {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(existing)), toml::Value::Table(next)) => merge(existing, next),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Load overlays in order. `bindings` merges per action: a later
/// `NewTab = { macos = ... }` replaces the earlier NewTab value entirely.
pub fn resolve_documents(
    documents: Vec<toml::Table>,
    platform: Platform,
) -> Result<Resolved, String> {
    let mut merged = toml::Table::new();
    for document in documents {
        // Per-OS binding maps must not merge with an earlier value for the same action.
        let mut document = document;
        if let Some(toml::Value::Table(next)) = document.remove("bindings") {
            let existing = merged
                .entry("bindings")
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if let toml::Value::Table(existing) = existing {
                existing.extend(next);
            }
        }
        merge(&mut merged, document);
    }
    let file =
        ClientFile::deserialize(toml::Value::Table(merged)).map_err(|error| error.to_string())?;
    validate_file(&file)?;
    if let Some(effects) = &file.effects {
        validate_effect_profile(effects)?;
    }
    if let Some(terminal) = &file.terminal {
        validate_terminal_refs(terminal)?;
    }
    let input = InputConfig {
        prefix: file.prefix.clone().unwrap_or_default(),
        bindings: file.bindings.clone().unwrap_or_default(),
    };
    input.validate()?;
    let bindings = input.resolve(platform, &default_bindings(platform))?;
    let menu = file
        .menu
        .as_ref()
        .and_then(|menu| menu.items.as_ref())
        .map(|items| {
            items
                .iter()
                .filter(|item| item.os.as_ref().is_none_or(|os| os.contains(&platform)))
                .cloned()
                .collect()
        });
    let mods = crate::mods::resolve(file.mods.unwrap_or_default())?;
    let mod_order = crate::mods::order(&mods)?;
    Ok(Resolved {
        mods,
        mod_order,
        settings: Settings {
            sounds: file.sounds,
            language: file.language,
            world: file.world,
            window: file.window,
            tiling: file.tiling,
            effects: file.effects,
            power: file.power,
            terminal: file.terminal,
            dictation: file.dictation.unwrap_or_default(),
            touch: resolve_touch(file.touch.unwrap_or_default()),
            worlds: file.worlds,
        },
        bindings,
        menu,
        rules: file.rules,
    })
}

/// Schema and value checks for one layer, without resolving it.
pub fn validate_document(table: &toml::Table) -> Result<(), String> {
    let file = ClientFile::deserialize(toml::Value::Table(table.clone()))
        .map_err(|error| error.to_string())?;
    validate_file(&file)
}

/// Read and resolve the given files in overlay order.
pub fn load(
    paths: &[PathBuf],
    platform: Platform,
    dirs: &Dirs,
) -> Result<Resolved, String> {
    let mut documents = Vec::new();
    for path in paths {
        let source = crate::terminal_effects_upgrade::read(path, false)?;
        documents.push(parse(&source, path, dirs)?);
    }
    resolve_documents(documents, platform)
}

/// A world input naming a `.pck` file. Worlds are ids or folders; see
/// [`crate::world_folder_id`].
fn names_pck(path: &str) -> bool {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".pck"))
}

fn validate_file(file: &ClientFile) -> Result<(), String> {
    if let Some(window) = &file.window {
        if let Some(UiScale::Fixed(scale)) = window.ui_scale
            && (!(scale as f32).is_finite() || (scale as f32) <= 0.0)
        {
            return Err("window.ui_scale must be \"auto\" or a positive finite scale factor".into());
        }
        if let Some(fps) = window.max_fps
            && !(1..=240).contains(&fps)
        {
            return Err("window.max_fps must be between 1 and 240".into());
        }
        if let Some(fps) = window.inactive_max_fps
            && !(1..=240).contains(&fps)
        {
            return Err("window.inactive_max_fps must be between 1 and 240".into());
        }
        if let Some(radius) = window.macos.as_ref().and_then(|m| m.blur_radius)
            && !(0..=128).contains(&radius)
        {
            return Err("window.macos.blur_radius must be between 0 and 128".into());
        }
    }
    if let Some(gap) = file.tiling.as_ref().and_then(|t| t.gap)
        && (!gap.is_finite() || !(0.0..=128.0).contains(&gap))
    {
        return Err("tiling.gap must be finite and between 0 and 128".into());
    }
    if let Some(mods) = &file.mods { crate::mods::validate(mods)?; }
    if let Some(roots) = file.world.as_ref().and_then(|world| world.runtime_dirs.as_ref()) {
        for (index, root) in roots.iter().enumerate() {
            if root.trim().is_empty() || root.contains('\0') || names_pck(root) {
                return Err(format!("world.runtime_dirs[{index}] must be a directory path"));
            }
        }
    }
    let power = file.power.as_ref();
    for (key, path) in [
        ("world.path", file.world.as_ref().and_then(|world| world.path.as_deref())),
        ("power.battery_world", power.and_then(|power| power.battery_world.as_deref())),
        ("power.external_world", power.and_then(|power| power.external_world.as_deref())),
    ] {
        if path.is_some_and(names_pck) {
            return Err(format!("{key} must be a world id or a world folder, not a .pck file"));
        }
    }
    if file.language.as_ref().is_some_and(String::is_empty) {
        return Err("language must be \"auto\" or a locale code".into());
    }
    if let Some(terminal) = &file.terminal {
        validate_terminal(terminal)?;
    }
    if let Some(effects) = &file.effects {
        validate_effects(effects)?;
    }
    let input = InputConfig {
        prefix: file.prefix.clone().unwrap_or_default(),
        bindings: file.bindings.clone().unwrap_or_default(),
    };
    input.validate_syntax()?;
    if let Some(items) = file.menu.as_ref().and_then(|menu| menu.items.as_ref()) {
        validate_menu(items)?;
    }
    if let Some(touch) = &file.touch {
        validate_touch(touch)?;
    }
    for rule in file.rules.iter().flatten() {
        if rule.event == RuleEvent::Active && rule.action == RuleAction::SettleEffects {
            return Err("rules with event = \"active\" must use DisableEffects".into());
        }
        if rule.event != RuleEvent::Active && rule.action == RuleAction::DisableEffects {
            return Err("DisableEffects rules require event = \"active\"".into());
        }
        // Godot's UserConfig.validate_startup: Effects.validate on each selector.
        for name in rule.include.iter().chain(&rule.exclude).flatten() {
            if !graffitty_protocol::osc::valid_effect(name) {
                return Err(format!("Unknown effect in rules: {name}"));
            }
        }
    }
    Ok(())
}

fn finite_range(v: Option<f64>, min: f64, max: f64, name: &str) -> Result<(), String> {
    if let Some(n) = v
        && (!n.is_finite() || n < min || n > max)
    {
        return Err(format!("{name} must be between {min} and {max}"));
    }
    Ok(())
}

fn int_range(v: Option<i64>, min: i64, max: i64, name: &str) -> Result<(), String> {
    if let Some(n) = v
        && !(min..=max).contains(&n)
    {
        return Err(format!("{name} must be between {min} and {max}"));
    }
    Ok(())
}

fn validate_terminal(terminal: &TerminalSection) -> Result<(), String> {
    int_range(terminal.font_size, 1, 72, "terminal.font_size")?;
    finite_range(terminal.line_height, 0.5, 3.0, "terminal.line_height")?;
    finite_range(terminal.column_width, 0.5, 3.0, "terminal.column_width")?;
    finite_range(terminal.background.as_ref().and_then(|b| b.alpha), 0.0, 1.0, "terminal.background.alpha")?;
    finite_range(terminal.text_outline_width, 0.0, 32.0, "terminal.text_outline_width")?;
    int_range(terminal.cursor_blink_interval_ms, 1, 60000, "terminal.cursor_blink_interval_ms")?;
    finite_range(terminal.cursor_beam_thickness, 0.0, 100.0, "terminal.cursor_beam_thickness")?;
    finite_range(terminal.cursor_underline_thickness, 0.0, 100.0, "terminal.cursor_underline_thickness")?;
    finite_range(terminal.scroll_multiplier, 0.0, 100.0, "terminal.scroll_multiplier")?;
    int_range(terminal.sequence_timeout_ms, 1, 60000, "terminal.sequence_timeout_ms")?;
    int_range(terminal.visual_bell_duration_ms, 0, 60000, "terminal.visual_bell_duration_ms")?;
    if let Some(leader) = &terminal.leader {
        for platform in Platform::ALL {
            parse_chord(leader, platform).map_err(|error| format!("terminal.leader: {error}"))?;
        }
    }
    if let Some(modal) = &terminal.modal_key_bindings {
        for (mode, entries) in modal {
            if !MODAL_MODES.contains(&mode.as_str()) {
                return Err(format!("Unknown modal key table: {mode}"));
            }
            for platform in Platform::ALL {
                let mut seen = std::collections::BTreeSet::new();
                for entry in entries {
                    let chord = parse_chord(&entry.key, platform)
                        .map_err(|error| format!("terminal.modal_key_bindings.{mode}: {error}"))?;
                    if !MODAL_ACTIONS.contains(&entry.action.as_str()) {
                        return Err(format!(
                            "Invalid modal action {:?} in terminal.modal_key_bindings.{mode}",
                            entry.action
                        ));
                    }
                    if !seen.insert(chord) {
                        return Err(format!(
                            "Duplicate modal binding {:?} in terminal.modal_key_bindings.{mode} on {}",
                            entry.key,
                            platform.name()
                        ));
                    }
                }
            }
        }
    }
    if let Some(tables) = &terminal.key_tables {
        for (name, table) in tables {
            if name.is_empty() {
                return Err("terminal.key_tables: key table name must not be empty".into());
            }
            if !(1..=60000).contains(&table.timeout_ms) {
                return Err(format!(
                    "terminal.key_tables.{name}.timeout_ms must be between 1 and 60000"
                ));
            }
            for platform in Platform::ALL {
                let mut seen = std::collections::BTreeSet::new();
                for entry in &table.bindings {
                    let chord = parse_chord(&entry.key, platform)
                        .map_err(|error| format!("terminal.key_tables.{name}: {error}"))?;
                    if !valid_terminal_action(&entry.action) {
                        return Err(format!(
                            "Invalid key table action {:?} in terminal.key_tables.{name}",
                            entry.action
                        ));
                    }
                    if !seen.insert(chord) {
                        return Err(format!(
                            "Duplicate key {:?} in terminal.key_tables.{name} on {}",
                            entry.key,
                            platform.name()
                        ));
                    }
                }
            }
            let context = format!("terminal.key_tables.{name}.sequences");
            for sequence in &table.sequences {
                validate_key_sequence(sequence, &context)?;
            }
        }
    }
    if let Some(sequences) = &terminal.key_sequences {
        for sequence in sequences {
            validate_key_sequence(sequence, "terminal.key_sequences")?;
        }
    }
    if let Some(fallbacks) = &terminal.font_fallbacks {
        for family in fallbacks {
            if family.trim().is_empty() {
                return Err("terminal.font_fallbacks entries must be non-empty".into());
            }
        }
    }
    for (tag, _) in terminal.font_features.iter().flatten() {
        if tag.len() != 4 || !tag.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!("terminal.font_features key {tag:?} must be a 4-character OpenType tag"));
        }
    }
    for (tag, val) in terminal.font_variations.iter().flatten() {
        if tag.len() != 4 || !tag.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!("terminal.font_variations key {tag:?} must be a 4-character OpenType tag"));
        }
        if !val.is_finite() {
            return Err(format!("terminal.font_variations.{tag} must be finite"));
        }
    }
    if let Some(alphabet) = &terminal.quick_select_alphabet {
        let mut seen = std::collections::BTreeSet::new();
        for ch in alphabet.chars() {
            if !ch.is_ascii_lowercase() || !seen.insert(ch) {
                return Err("terminal.quick_select_alphabet must contain unique lowercase ASCII letters".into());
            }
        }
        if seen.len() < 2 {
            return Err("terminal.quick_select_alphabet must contain at least 2 unique lowercase ASCII letters".into());
        }
    }
    if let Some(bindings) = &terminal.mouse_bindings {
        let mut seen = std::collections::BTreeSet::new();
        const ACTIONS: [&str; 22] = [
            "select", "open_link", "paste_primary", "scroll_up", "scroll_down",
            "search", "quick_select", "copy_mode", "copy_last_output", "copy", "paste",
            "previous_prompt", "next_prompt", "scroll_page_up", "scroll_page_down", "scroll_top",
            "scroll_bottom", "increase_font_size", "decrease_font_size", "reset_font_size", "ignore",
            "pop_key_table",
        ];
        for b in bindings {
            if !(1..=9).contains(&b.button) {
                return Err(format!("terminal.mouse_bindings button {} must be between 1 and 9", b.button));
            }
            if !seen.insert((b.button, b.modifiers)) {
                return Err("Duplicate mouse binding in terminal.mouse_bindings".into());
            }
            let valid = ACTIONS.contains(&b.action.as_str())
                || b.action.starts_with("send_text:")
                || b.action
                    .strip_prefix("activate_key_table:")
                    .is_some_and(|name| !name.is_empty());
            if !valid {
                return Err(format!("Invalid mouse action: {}", b.action));
            }
        }
    }
    if terminal
        .palette
        .as_ref()
        .is_some_and(|palette| palette.len() != 16)
    {
        return Err("terminal.palette must contain 16 ANSI colors".into());
    }
    for index in terminal.palette_overrides.iter().flat_map(BTreeMap::keys) {
        if !index
            .parse::<u8>()
            .is_ok_and(|value| value.to_string() == *index)
        {
            return Err(format!(
                "terminal.palette_overrides key {index:?} must be an index 0..255"
            ));
        }
    }
    if let Some(maps) = &terminal.symbol_maps {
        for map in maps {
            if map.first > map.last || map.last > 0x10ffff || map.family.trim().is_empty() {
                return Err("terminal.symbol_maps entries require first <= last <= 0x10FFFF and a family".into());
            }
        }
    }
    Ok(())
}

fn validate_key_sequence(sequence: &KeySequence, context: &str) -> Result<(), String> {
    if sequence.keys.is_empty() {
        return Err(format!("{context}: key sequence must not be empty"));
    }
    if !valid_terminal_action(&sequence.action) {
        return Err(format!("{context}: invalid action {:?}", sequence.action));
    }
    for (index, key) in sequence.keys.iter().enumerate() {
        if key == "Leader" {
            if index != 0 {
                return Err(format!("{context}: Leader may only appear first in a sequence"));
            }
            continue;
        }
        for platform in Platform::ALL {
            parse_chord(key, platform).map_err(|error| format!("{context}: {error}"))?;
        }
    }
    Ok(())
}

/// Check the final terminal settings after applying a world's overrides.
pub fn validate_resolved_terminal(terminal: &TerminalSection) -> Result<(), String> {
    validate_terminal(terminal)?;
    validate_terminal_refs(terminal)
}

/// Cross-field terminal constraints (style font paths, leader, and key table
/// names) are checked on the merged document so overlays can define them
/// separately.
fn validate_terminal_refs(terminal: &TerminalSection) -> Result<(), String> {
    let regular = terminal.font_regular_path.as_deref().map(str::trim).unwrap_or("");
    let has_style = [&terminal.font_bold_path, &terminal.font_italic_path, &terminal.font_bold_italic_path]
        .iter()
        .any(|p| p.as_deref().is_some_and(|s| !s.trim().is_empty()));
    if has_style && regular.is_empty() {
        return Err("terminal.font_regular_path is required when style font paths are set".into());
    }
    let has_leader = terminal.leader.is_some();
    let has_table = |name: &str| {
        terminal
            .key_tables
            .as_ref()
            .is_some_and(|tables| tables.contains_key(name))
    };
    let check_action = |action: &str, context: &str| -> Result<(), String> {
        if let Some(target) = action.strip_prefix("activate_key_table:")
            && !has_table(target)
        {
            return Err(format!("{context}: unknown key table {target:?}"));
        }
        Ok(())
    };
    let check_sequence = |sequence: &KeySequence, context: &str| -> Result<(), String> {
        if sequence.keys.first().map(String::as_str) == Some("Leader") && !has_leader {
            return Err(format!("{context}: sequence uses Leader without terminal.leader"));
        }
        check_action(&sequence.action, context)
    };
    if let Some(bindings) = &terminal.mouse_bindings {
        for binding in bindings {
            check_action(&binding.action, "terminal.mouse_bindings")?;
        }
    }
    if let Some(sequences) = &terminal.key_sequences {
        for sequence in sequences {
            check_sequence(sequence, "terminal.key_sequences")?;
        }
    }
    if let Some(tables) = &terminal.key_tables {
        for (name, table) in tables {
            let context = format!("terminal.key_tables.{name}");
            for binding in &table.bindings {
                check_action(&binding.action, &context)?;
            }
            for sequence in &table.sequences {
                check_sequence(sequence, &context)?;
            }
        }
    }
    Ok(())
}

fn validate_effects(effects: &EffectProfilesSection) -> Result<(), String> {
    if let Some(fx) = &effects.terminal {
        if let Some(trail) = &fx.cursor_trail {
            int_range(trail.delay_ms, 0, 10000, "effects.terminal.cursor_trail.delay_ms")?;
            if let Some([a, b]) = trail.decay {
                if !a.is_finite() || !b.is_finite() || !(0.001..=60.0).contains(&a) || !(a..=60.0).contains(&b) {
                    return Err("effects.terminal.cursor_trail.decay must be within 0.001..=60 and ordered".into());
                }
            }
            if let Some([x, y]) = trail.start_threshold {
                if !x.is_finite() || !y.is_finite() || !(0.0..=10000.0).contains(&x) || !(0.0..=10000.0).contains(&y) {
                    return Err("effects.terminal.cursor_trail.start_threshold must be between 0 and 10000".into());
                }
            }
            if let Some(blaze) = &trail.blaze
                && let Some(d) = blaze.duration
                && (!d.is_finite() || d <= 0.0)
            {
                return Err("effects.terminal.cursor_trail.blaze.duration must be positive".into());
            }
            if let Some(lightning) = &trail.lightning {
                for (v, name) in [
                    (lightning.duration, "duration"),
                    (lightning.core_width, "core_width"),
                    (lightning.glow_width, "glow_width"),
                ] {
                    if let Some(n) = v
                        && (!n.is_finite() || n <= 0.0)
                    {
                        return Err(format!("effects.terminal.cursor_trail.lightning.{name} must be positive"));
                    }
                }
                if let Some(j) = lightning.jaggedness
                    && (!j.is_finite() || j < 0.0)
                {
                    return Err("effects.terminal.cursor_trail.lightning.jaggedness must be >= 0".into());
                }
            }
        }
        if let Some(particles) = &fx.typing_particles {
            int_range(particles.amount, 1, 2048, "effects.terminal.typing_particles.amount")?;
            finite_range(particles.scale, 0.01, 100.0, "effects.terminal.typing_particles.scale")?;
        }
        if let Some(zoom) = &fx.typing_pane_zoom {
            finite_range(zoom.scale, 1.0, 2.0, "effects.terminal.typing_pane_zoom.scale")?;
        }
    }
    effects.tuning().validate()?;
    for (name, tuning) in effects.profiles.iter().flatten() {
        let valid_name = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !valid_name {
            return Err(format!(
                "effects.profiles key {name:?} must use lowercase letters, digits, - or _"
            ));
        }
        if BUILTIN_EFFECT_PROFILES.contains(&name.as_str()) {
            return Err(format!(
                "effects.profiles.{name} replaces a built-in profile; choose another name"
            ));
        }
        tuning.validate().map_err(|error| format!("effects.profiles.{name}: {error}"))?;
    }
    Ok(())
}

/// Overlays may define a profile that an earlier layer selects, so references
/// are checked on the merged document only.
fn validate_effect_profile(effects: &EffectProfilesSection) -> Result<(), String> {
    if let Some(profile) = &effects.profile {
        let defined = effects
            .profiles
            .as_ref()
            .is_some_and(|profiles| profiles.contains_key(profile));
        if !defined && !BUILTIN_EFFECT_PROFILES.contains(&profile.as_str()) {
            return Err(format!(
                "effects.profile {profile:?} must be one of {} or a name in [effects.profiles]",
                BUILTIN_EFFECT_PROFILES.join(", ")
            ));
        }
    }
    Ok(())
}

fn resolve_touch(touch: TouchSection) -> TouchSection {
    TouchSection {
        keys: Some(touch.keys.unwrap_or_else(|| DEFAULT_TOUCH_KEYS.map(TouchKey::Key).to_vec())),
        buttons: Some(touch.buttons.unwrap_or_else(|| DEFAULT_TOUCH_BUTTONS.to_vec())),
        scroll_fingers: Some(touch.scroll_fingers.unwrap_or(1)),
    }
}

/// A touch key or button as written in client.toml.
fn touch_name(value: &impl Serialize) -> String {
    toml::Value::try_from(value).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

fn validate_touch(touch: &TouchSection) -> Result<(), String> {
    let mut keys = Vec::new();
    for key in touch.keys.iter().flatten() {
        match key {
            TouchKey::Key(name) => {
                if keys.contains(name) {
                    return Err(format!("touch.keys lists {} twice", touch_name(name)));
                }
                keys.push(*name);
            }
            TouchKey::Action(entry) => {
                let label = &entry.label;
                if label.trim().is_empty() {
                    return Err("touch.keys: an action key needs a nonempty label".into());
                }
                let send_text = entry.action == Action::SendText;
                if send_text != entry.text.as_ref().is_some_and(|text| !text.is_empty()) {
                    return Err(format!(
                        "touch key {label:?}: SendText requires a nonempty text, and only SendText has one"
                    ));
                }
                // These need arguments a key cannot carry, or are only key bindings.
                if matches!(entry.action, Action::Ignore | Action::SetEffectsProfile | Action::ToggleEffect | Action::OpenPanel) {
                    return Err(format!(
                        "touch key {label:?}: {} cannot be a touch key", entry.action.name()
                    ));
                }
            }
        }
    }
    let mut buttons = Vec::new();
    for button in touch.buttons.iter().flatten() {
        if buttons.contains(button) {
            return Err(format!("touch.buttons lists {} twice", touch_name(button)));
        }
        buttons.push(*button);
    }
    if let Some(count) = touch.scroll_fingers
        && count != 1
        && count != 3
    {
        return Err(format!("touch.scroll_fingers is {count}; use 1 or 3"));
    }
    Ok(())
}

/// The shape of a `SetWorldSetting` entry. Whether the world has that setting
/// and accepts the value is checked by the world when it is active.
fn validate_world_setting(item: &MenuItem) -> Result<(), String> {
    let label = &item.label;
    let sets = item.action == MenuAction::Special(MenuSpecial::SetWorldSetting);
    if !sets {
        return if item.setting.is_some() || item.value.is_some() {
            Err(format!("menu item {label:?}: setting and value are only allowed for SetWorldSetting"))
        } else {
            Ok(())
        };
    }
    if item.world.is_none() {
        return Err(format!("menu item {label:?}: SetWorldSetting requires the world it applies to"));
    }
    let setting = item.setting.as_deref().unwrap_or_default();
    let valid_part = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    if !setting.split('.').all(valid_part) {
        return Err(format!(
            "menu item {label:?}: setting must be a dotted key such as \"weather.kind\""
        ));
    }
    if setting.split('.').next() == Some("terminal") {
        return Err(format!(
            "menu item {label:?}: SetWorldSetting sets world settings, not [terminal]"
        ));
    }
    match &item.value {
        Some(toml::Value::String(_) | toml::Value::Integer(_) | toml::Value::Float(_) | toml::Value::Boolean(_)) => Ok(()),
        Some(_) => Err(format!("menu item {label:?}: value must be a string, number or boolean")),
        None => Err(format!("menu item {label:?}: SetWorldSetting requires a value")),
    }
}

fn validate_menu(items: &[MenuItem]) -> Result<(), String> {
    for platform in Platform::ALL {
        // Entries for different worlds are never shown together, so they may
        // share a label; a world-wide entry conflicts with every world.
        let mut labels: Vec<(&str, Option<&str>)> = Vec::new();
        for item in items
            .iter()
            .filter(|item| item.os.as_ref().is_none_or(|os| os.contains(&platform)))
        {
            let label = item.label.as_str();
            let parts: Vec<_> = label.split("::").collect();
            if parts.len() < 2 || parts.iter().any(|part| part.trim().is_empty()) {
                return Err(format!(
                    "menu label {label:?} must be Menu::Item (or deeper)"
                ));
            }
            let world = item.world.as_deref();
            let conflicts = |(other, other_world): &(&str, Option<&str>)| {
                (world.is_none() || other_world.is_none() || world == *other_world)
                    && (*other == label
                        || other.starts_with(&format!("{label}::"))
                        || label.starts_with(&format!("{other}::")))
            };
            if labels.iter().any(conflicts) {
                return Err(format!(
                    "duplicate or conflicting menu label {label:?} on {}",
                    platform.name()
                ));
            }
            labels.push((label, world));
        }
    }
    for item in items {
        let label = &item.label;
        if item.os.as_ref().is_some_and(Vec::is_empty) {
            return Err(format!(
                "menu item {label:?}: os must list at least one platform"
            ));
        }
        let world = item.action == MenuAction::Special(MenuSpecial::SwitchWorld);
        if world != item.path.is_some() {
            return Err(format!(
                "menu item {label:?}: path is required for SwitchWorld and only allowed there"
            ));
        }
        if item.path.as_deref().is_some_and(names_pck) {
            return Err(format!(
                "menu item {label:?}: path must be a world id or a world folder, not a .pck file"
            ));
        }
        if item.world.as_ref().is_some_and(|world| world.trim().is_empty()) {
            return Err(format!("menu item {label:?}: world must be a world id"));
        }
        validate_world_setting(item)?;
        let chromium = item.action == MenuAction::Action(Action::NewChromium);
        let effects = item.action == MenuAction::Action(Action::SetEffectsProfile);
        if !chromium && item.url.is_some() {
            return Err(format!("menu item {label:?}: url is only allowed for NewChromium"));
        }
        if !chromium && !effects && item.profile.is_some() {
            return Err(format!(
                "menu item {label:?}: profile is only allowed for NewChromium and SetEffectsProfile"
            ));
        }
        if effects && item.profile.as_ref().is_none_or(String::is_empty) {
            return Err(format!("menu item {label:?}: SetEffectsProfile requires a profile"));
        }
        let open_mod = item.action == MenuAction::Action(Action::OpenPanel);
        if open_mod != item.name.as_ref().is_some_and(|name| !name.is_empty()) {
            return Err(format!("menu item {label:?}: OpenPanel requires a nonempty name, and only OpenPanel has one"));
        }
        let send_text = item.action == MenuAction::Action(Action::SendText);
        if send_text != item.text.as_ref().is_some_and(|text| !text.is_empty()) {
            return Err(format!(
                "menu item {label:?}: SendText requires a nonempty text, and only SendText has one"
            ));
        }
        if item.action == MenuAction::Action(Action::Ignore) {
            return Err(format!("menu item {label:?}: Ignore is only a key binding"));
        }
    }
    Ok(())
}
