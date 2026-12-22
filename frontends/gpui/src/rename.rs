//! Desktop text dialogs. Offsets always fall on UTF-8 boundaries.
use crate::elastic::Elastic;
use super::*;
mod inline;
pub(crate) mod chrome;
use graffitty_client_config::config::{BlazeTrail, CursorTrailSection, EffectGroupLimit, EffectZoomMode, LightningTrail, ParticlePreset, SmearTrail};
use graffitty_protocol::limits::{MAX_KITTY_IMAGE_STORAGE_MB, MAX_KITTY_IMAGE_TRANSMISSION_MIB, MAX_SCROLLBACK_BYTES};

mod settings_form;
mod color_picker;

gpui::actions!(shell, [RenamePane]);
gpui::actions!(edit, [InputSettings, SessionDefaults, SelectionPreferences, TerminalBell, Fonts, Appearance, Effects]);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LocalSessionDefaults {
    pub shell: Option<String>,
    pub initial_directory: Option<String>,
    pub shell_integration: Option<bool>,
    pub login: Option<bool>,
    pub args: Vec<String>,
    pub scrollback_bytes: Option<u32>,
    pub kitty_image_storage_mb: Option<u32>,
    pub kitty_image_transmission_mib: Option<u32>,
    pub environment: BTreeMap<String, String>,
}

static LOCAL_SESSION_DEFAULTS: std::sync::OnceLock<std::sync::Mutex<LocalSessionDefaults>> =
    std::sync::OnceLock::new();

pub(crate) fn local_session_defaults() -> LocalSessionDefaults {
    LOCAL_SESSION_DEFAULTS
        .get_or_init(|| std::sync::Mutex::new(LocalSessionDefaults::default()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
}

pub(crate) fn set_local_session_defaults(defaults: LocalSessionDefaults) {
    *LOCAL_SESSION_DEFAULTS
        .get_or_init(|| std::sync::Mutex::new(LocalSessionDefaults::default()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = defaults;
}

/// Applies shared local session defaults to local `create` requests (`tab` or
/// `pane`), leaving remote connections and non-create messages untouched.
pub(crate) fn apply_local_spawn_defaults(
    defaults: &LocalSessionDefaults,
    is_remote: bool,
    value: &mut Value,
) {
    if value["type"] == "create"
        && matches!(value["kind"].as_str(), Some("tab" | "pane"))
        && !is_remote
    {
        // The owner resolves a source terminal's live working directory.
        if value["session"].is_null()
            && value["spawn"]["cwd"].is_null()
            && let Some(cwd) = &defaults.initial_directory
        {
            let path = std::path::Path::new(cwd);
            let directory = if path.is_absolute() && path.is_dir() {
                path.to_path_buf()
            } else {
                ["GRAFFITTY_INITIAL_PWD", "HOME", "USERPROFILE"]
                    .into_iter()
                    .filter_map(std::env::var_os)
                    .map(std::path::PathBuf::from)
                    .find(|path| path.is_absolute() && path.is_dir())
                    .unwrap_or_else(|| path.to_path_buf())
            };
            value["spawn"]["cwd"] = json!(directory);
        }
        if let Some(login) = defaults.login {
            value["spawn"]["login"] = json!(login);
        }
        if let Some(enabled) = defaults.shell_integration {
            value["spawn"]["shell_integration"] = json!(enabled);
        }
        if !defaults.environment.is_empty() {
            value["spawn"]["env"] = json!(defaults.environment);
        }
        if let Some(mib) = defaults.kitty_image_transmission_mib {
            value["spawn"]["kitty_image_transmission_mib"] = json!(mib);
        }
        if let Some(mb) = defaults.kitty_image_storage_mb {
            value["spawn"]["kitty_image_storage_mb"] = json!(mb);
        }
        if let Some(bytes) = defaults.scrollback_bytes {
            value["spawn"]["scrollback_bytes"] = json!(bytes);
        }
        if !defaults.args.is_empty() {
            value["spawn"]["args"] = json!(defaults.args);
        }
        if let Some(shell) = &defaults.shell {
            value["spawn"]["shell"] = json!(shell);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionField { Shell, Arguments, Directory, Scrollback, KittyStorage, KittyUpload, Environment }

impl SessionField {
    /// TerminalSessionDefaults' order: launch fields, then the limits.
    const ORDER: [Self; 7] = [Self::Shell, Self::Arguments, Self::Directory, Self::Environment, Self::Scrollback, Self::KittyStorage, Self::KittyUpload];

    fn label(self) -> &'static str {
        match self {
            Self::Shell => "Shell executable (empty uses server default)",
            Self::Arguments => "Arguments (one literal argument per line)",
            Self::Directory => "Initial directory (new tabs and splits inherit the source pane's live directory)",
            Self::Scrollback => "Scrollback byte budget (0–134217728)",
            Self::KittyStorage => "Kitty image storage (0–2048 MB)",
            Self::KittyUpload => "Kitty upload limit (1–512 MiB)",
            Self::Environment => "Environment (NAME=value, one per line; values are literal)",
        }
    }
}

struct SessionDraft {
    shell_integration: Option<bool>,
    login: bool,
    active: SessionField,
    // Editor.text owns the active field while it is being edited.
    inactive: [String; 7],
}

impl SessionDraft {
    fn value<'a>(&'a self, field: SessionField, active_text: &'a str) -> &'a str {
        if field == self.active { active_text } else { &self.inactive[field as usize] }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EffectField { Count, Scale, Delay, FastDecay, SlowDecay, HorizontalThreshold, VerticalThreshold, SmearColor, BlazeDuration, BlazeColor, BlazeAccentColor, Duration, CoreColor, GlowColor, Jaggedness, CoreWidth, GlowWidth, TypingIntensity, MaximumZoom, AdaptiveIn, AdaptiveOut, CameraRise, CameraHold, CameraDecay, PaneZoom, BlurColor }

impl EffectField {
    /// TerminalEffectsSettings' row order (Tab follows it too).
    const ORDER: [Self; 26] = [Self::Count, Self::Scale, Self::Delay, Self::FastDecay, Self::SlowDecay, Self::HorizontalThreshold, Self::VerticalThreshold, Self::SmearColor, Self::BlazeDuration, Self::BlazeColor, Self::BlazeAccentColor, Self::Duration, Self::CoreColor, Self::GlowColor, Self::Jaggedness, Self::CoreWidth, Self::GlowWidth, Self::BlurColor, Self::TypingIntensity, Self::MaximumZoom, Self::AdaptiveIn, Self::AdaptiveOut, Self::CameraRise, Self::CameraHold, Self::CameraDecay, Self::PaneZoom];

    fn is_color(self) -> bool {
        matches!(self, Self::SmearColor | Self::BlazeColor | Self::BlazeAccentColor | Self::CoreColor | Self::GlowColor | Self::BlurColor)
    }

    fn editable(self, mode: EffectZoomMode, depth_blur: bool) -> bool {
        match self {
            Self::BlurColor => depth_blur,
            Self::TypingIntensity | Self::MaximumZoom => mode == EffectZoomMode::Typing,
            Self::AdaptiveIn | Self::AdaptiveOut => mode == EffectZoomMode::Adaptive,
            _ => true,
        }
    }

    /// The bounds an apply checks, for Godot's "%s must be between %s and %s.".
    fn bounds(self) -> Option<(f64, f64)> {
        Some(match self {
            Self::TypingIntensity => (0., 1.),
            Self::MaximumZoom | Self::PaneZoom => (1., 2.),
            Self::BlazeDuration | Self::Duration => graffitty_scene_core::effects::TrailConfig::STYLE_SECONDS,
            Self::Jaggedness => graffitty_scene_core::effects::TrailConfig::LIGHTNING_JAGGEDNESS,
            Self::CoreWidth | Self::GlowWidth => graffitty_scene_core::effects::TrailConfig::LIGHTNING_WIDTH,
            Self::Count => (1., 2048.),
            Self::Scale => (0.01, 100.),
            Self::FastDecay | Self::SlowDecay | Self::AdaptiveIn | Self::AdaptiveOut | Self::CameraRise | Self::CameraDecay => (0.001, 60.),
            Self::CameraHold => (0., 60.),
            Self::Delay | Self::HorizontalThreshold | Self::VerticalThreshold => (0., 10000.),
            _ => return None,
        })
    }

    /// TerminalEffectsSettings.apply_changes' message for this field holding
    /// `text`: colour format, not a number, not whole, or out of range.
    fn error(self, text: &str, fast_decay: &str, tr: impl Fn(&str) -> String) -> String {
        let caption = tr(self.label());
        if self.is_color() {
            let template = if self == Self::BlurColor {
                "%s must be a #RRGGBB hex color."
            } else {
                "%s must be a #RRGGBB or #RRGGBBAA hex color."
            };
            return tr(template).replace("%s", &caption);
        }
        let Some(value) = text.trim().parse::<f64>().ok().filter(|v| v.is_finite()) else {
            return tr("Enter a finite number for %s.").replace("%s", &caption);
        };
        if matches!(self, Self::Count | Self::Delay) && value.fract() != 0. {
            return tr("Particle count and delay must be whole numbers.");
        }
        match self.bounds() {
            Some((low, high)) => {
                let low = if self == Self::SlowDecay {
                    fast_decay.trim().parse::<f64>().ok().filter(|n| (low..=high).contains(n)).unwrap_or(low)
                } else { low };
                tr("%s must be between %s and %s.")
                    .replacen("%s", &caption, 1)
                    .replacen("%s", &low.to_string(), 1)
                    .replacen("%s", &high.to_string(), 1)
            }
            None => caption,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::TypingIntensity => "Typing camera intensity (0–1)",
            Self::MaximumZoom => "Typing camera maximum zoom (1–2)",
            Self::PaneZoom => "Typing pane enlargement (1–2)",
            Self::CameraRise => "Camera rise (seconds)",
            Self::CameraHold => "Camera hold (seconds)",
            Self::CameraDecay => "Camera decay (seconds)",
            Self::AdaptiveIn => "Adaptive zoom-in time (seconds)",
            Self::AdaptiveOut => "Adaptive zoom-out time (seconds)",
            Self::BlurColor => "Blur color",
            Self::Count => "Particle count",
            Self::Scale => "Particle size",
            Self::Delay => "Trail delay (ms; 0 disables)",
            Self::FastDecay => "Trail fast decay (seconds)",
            Self::SlowDecay => "Trail slow decay (seconds)",
            Self::HorizontalThreshold => "Horizontal start threshold (cells)",
            Self::VerticalThreshold => "Vertical start threshold (cells)",
            Self::SmearColor => "Smear color",
            Self::BlazeDuration => "Blaze duration",
            Self::BlazeColor => "Blaze color",
            Self::BlazeAccentColor => "Blaze accent color",
            Self::Duration => "Lightning duration",
            Self::CoreColor => "Lightning color",
            Self::GlowColor => "Lightning glow color",
            Self::Jaggedness => "Lightning jaggedness",
            Self::CoreWidth => "Lightning core width",
            Self::GlowWidth => "Lightning glow width",
        }
    }

}

const ADAPTIVE_GROUPS: [(&str, &str); 5] = [
    ("main_view", "Main View"), ("filetree", "Filetree"), ("chromium", "Chromium"),
    ("spawned", "Spawned panes"), ("graph", "Graph"),
];

fn blur_color_text(color: Option<&graffitty_client_config::config::Color>) -> String {
    let rgb = color.and_then(|c| Rgba::try_from(c.as_str()).ok()).unwrap_or(rgb(0x9db2d6));
    format!("#{:06x}", u32::from(rgb) >> 8)
}

struct GroupDraft {
    limits: [EffectGroupLimit; 5],
    checked: [bool; 5],
}

impl GroupDraft {
    fn new(settings: Option<&BTreeMap<String, EffectGroupLimit>>) -> Self {
        let limits = ADAPTIVE_GROUPS.map(|(key, _)| {
            settings.and_then(|group| group.get(key)).cloned().unwrap_or_else(|| match key {
                "main_view" => EffectGroupLimit::Enabled(true),
                "filetree" => EffectGroupLimit::Gap(0.25),
                _ => EffectGroupLimit::Enabled(false),
            })
        });
        let checked = limits.each_ref().map(|limit| *limit != EffectGroupLimit::Enabled(false));
        Self { limits, checked }
    }

    fn selected(&self) -> BTreeMap<String, EffectGroupLimit> {
        ADAPTIVE_GROUPS.iter().enumerate().map(|(i, &(key, _))| {
            let value = match (&self.limits[i], self.checked[i]) {
                (_, false) => EffectGroupLimit::Enabled(false),
                (EffectGroupLimit::Enabled(false), true) if key == "filetree" => EffectGroupLimit::Gap(0.25),
                (EffectGroupLimit::Enabled(false), true) => EffectGroupLimit::Enabled(true),
                (value, true) => value.clone(),
            };
            (key.to_owned(), value)
        }).collect()
    }
}

enum EditTarget {
    Title(WorkspaceTarget),
    ScrollSpeed,
    Effects { groups: GroupDraft, zoom_mode: EffectZoomMode, depth_blur: bool, trail: effects::CursorTrailMode, preset: ParticlePreset, active: EffectField, inactive: [String; 26] },
    /// Appearance and Fonts: a grid of captioned fields.
    Form(settings_form::Form),
    Bell { editing_color: bool, other: String, audible: bool },
    /// TerminalSelectionSettings: two LineEdits (bypass modifiers, word
    /// boundaries); `other` holds the one not being edited.
    Selection { policy: graffitty_client_config::config::CopyOnSelect, default_boundaries: bool, editing_bypass: bool, other: String },
    SessionDefaults(SessionDraft),
}

pub struct Editor {
    target: EditTarget,
    /// The world active when this dialog opened, so world-scoped settings
    /// dialogs reject stale edits after a world switch.
    pub(super) world: framing::World,
    pub(super) bindings: Option<mouse_bindings::Draft>,
    pub(super) message: Option<&'static str>,
    pub(super) text: String,
    /// A sent session rename: like Godot's dialog, it stays open until the
    /// server accepts the name.
    renaming: Option<u64>,
    /// SessionNameEdit: the Sessions panel row it edits in place.
    row: Option<String>,
    pub(super) anchor: usize,
    pub(super) caret: usize,
    /// The open colour picker (ColorPickerButton's popup).
    color: Option<color_picker::Picker>,
}

impl Editor {
    pub(super) fn input_field(&self) -> crate::address_field::Field {
        crate::address_field::Field { text: self.text.clone(), anchor: self.anchor, caret: self.caret, marked: None }
    }

    fn multiline_active(&self) -> bool {
        matches!(&self.target, EditTarget::Form(form) if form.multiline())
            || matches!(
                self.target,
                EditTarget::SessionDefaults(SessionDraft {
                    active: SessionField::Environment | SessionField::Arguments,
                    ..
                })
            )
    }

    /// Whether an asynchronous submit (`Rename Session…` or `Fonts…`) is in
    /// flight and will close this dialog once the server accepts it.
    pub(crate) fn closing_async(&self) -> bool {
        self.renaming.is_some()
            || matches!(
                self.target,
                EditTarget::Form(settings_form::Form {
                    purpose: settings_form::Purpose::Fonts { pending: Some(_), .. },
                    ..
                })
            )
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(super) fn inline_native_field(&self, bounds: Bounds<Pixels>, composition: &ime::Composition) -> Option<gpui::NativeTextField> {
        if self.read_only() || self.color.is_some()
            || matches!(&self.target, EditTarget::Form(form) if form.multiline())
            || matches!(self.target, EditTarget::SessionDefaults(SessionDraft { active: SessionField::Environment | SessionField::Arguments, .. })) {
            return None;
        }
        let field = composition.over_field(self.input_field());
        Some(field.native("settings-editor".into(), bounds, gpui::TextInputKind::Text, false, String::new()))
    }

    pub(super) fn color_picker_open(&self) -> bool {
        self.color.is_some()
    }

    fn read_only(&self) -> bool {
        matches!(self.target, EditTarget::Selection { default_boundaries: true, editing_bypass: false, .. })
    }

    fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn insert(&mut self, text: &str) {
        // TerminalSelectionSettings: the boundaries field is read-only while
        // the default boundaries are in use.
        if self.read_only() {
            return;
        }
        self.message = None;
        let range = self.selection();
        let limit = if matches!(self.target, EditTarget::ScrollSpeed | EditTarget::SessionDefaults(_) | EditTarget::Selection { .. } | EditTarget::Form(_)) { usize::MAX } else { 200 };
        let available = limit.saturating_sub(
            self.text[..range.start].chars().count() + self.text[range.end..].chars().count(),
        );
        let multiline = matches!(&self.target, EditTarget::Form(form) if form.multiline());
        let value: String = if multiline || matches!(self.target, EditTarget::SessionDefaults(SessionDraft { active: SessionField::Environment | SessionField::Arguments, .. })) {
            text.replace("\r\n", "\n")
        } else { text
            .chars()
            .filter(|c| !c.is_control())
            .take(available)
            .collect()
        };
        self.caret = range.start + value.len();
        self.anchor = self.caret;
        self.text.replace_range(range, &value);
    }
}

const BUDGET_LIMITS: [(SessionField, u32, u32); 3] = [
    (SessionField::Scrollback, 0, MAX_SCROLLBACK_BYTES),
    (SessionField::KittyStorage, 0, MAX_KITTY_IMAGE_STORAGE_MB),
    (SessionField::KittyUpload, 1, MAX_KITTY_IMAGE_TRANSMISSION_MIB),
];

fn parse_budget(text: &str, min: u32, max: u32, field: SessionField) -> std::result::Result<Option<u32>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<i64>().ok()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (min..=max).contains(n))
        .map(Some)
        .ok_or(field.label())
}

const INVALID_SHELL: &str = "Shell executable does not exist: %s";

fn resolve_session_shell(
    text: &str,
    environment: &BTreeMap<String, String>,
) -> std::result::Result<Option<String>, &'static str> {
    let name = text.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let path = environment.get("PATH").map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"));
    let cwd = std::env::current_dir().map_err(|_| INVALID_SHELL)?;
    let resolved = which::which_in(name, path, cwd).map_err(|_| INVALID_SHELL)?;
    let shell = resolved.into_os_string().into_string().map_err(|_| INVALID_SHELL)?;
    if shell.len() > 4096 {
        return Err(INVALID_SHELL);
    }
    Ok(Some(shell))
}

/// Godot's message for a variable the session server sets itself; `%s` is
/// the first such name in the environment text.
const PROTECTED_ENVIRONMENT: &str = "%s is managed by the session server.";

fn protected_name(text: &str) -> Option<&str> {
    text.split('\n').filter_map(|line| line.split_once('=')).map(|(name, _)| name)
        .find(|name| graffitty_protocol::spawn::protected_environment(&name.to_ascii_uppercase()))
}

fn parse_environment(text: &str) -> std::result::Result<BTreeMap<String, String>, &'static str> {
    use graffitty_protocol::spawn::{SpawnOptions, protected_environment};
    let mut options = SpawnOptions::default();
    let mut bytes = 0;
    for line in text.split('\n').filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once('=').ok_or("Enter environment variables as NAME=value.")?;
        if protected_environment(&name.to_ascii_uppercase()) {
            return Err(PROTECTED_ENVIRONMENT);
        }
        if value.len() > 65536 || options.env.insert(name.to_owned(), value.to_owned()).is_some() {
            return Err("Environment names must be unique and values must fit in 64 KiB without NUL.");
        }
        bytes += line.len();
    }
    if bytes > 262144 || options.env.len() > 128 {
        return Err("Use at most 128 environment entries, within 256 KiB.");
    }
    options.validate().map_err(|_| "Enter environment variables as NAME=value.")?;
    Ok(options.env)
}

fn multiline_field(field: &Editor, composition: &str) -> Div {
    let range = field.selection();
    let block = div().relative().h(px(85.)).p(px(5.)).bg(rgb(0x20242c));
    let mut rows = div().id("environment-lines").size_full().overflow_y_scroll().flex().flex_col();
    let mut offset = 0;
    for line in field.text.split('\n') {
        let start = range.start.saturating_sub(offset).min(line.len());
        let end = range.end.saturating_sub(offset).min(line.len());
        let mut row = div().flex().min_h(px(18.)).child(line[..start].to_owned());
        if (offset..=offset + line.len()).contains(&range.start) && !composition.is_empty() {
            row = row.child(composition.to_owned());
        } else if start != end {
            row = row.child(div().bg(rgb(chrome::SELECTION)).text_color(rgb(chrome::SELECTED_TEXT)).child(line[start..end].to_owned()));
        } else if range.is_empty() && offset + start == field.caret {
            row = row.child(div().w(px(1.)).bg(rgb(chrome::CARET)));
        }
        rows = rows.child(row.child(line[end..].to_owned()));
        offset += line.len() + 1;
    }
    block.child(rows)
}

impl Desktop {
    pub fn start_rename(&mut self, target: WorkspaceTarget) {
        let text = match target {
            WorkspaceTarget::Session(id) => self
                .sessions
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == format!("${id}"))
                .map(|s| s["name"].as_str().unwrap_or_default()),
            WorkspaceTarget::Pane(id) => self.metadata.get(&id).and_then(|v| {
                v["title"]
                    .as_str()
            }),
            WorkspaceTarget::Tab(id) => self.titles.get(&id).map(String::as_str),
        };
        let Some(text) = text else { return };
        self.open_editor(EditTarget::Title(target), text.to_owned());
        // Godot's Rename Session dialog puts the caret after the name; tab
        // and pane titles start selected.
        if let (WorkspaceTarget::Session(_), Some(field)) = (target, &mut self.editor) {
            field.anchor = field.caret;
        }
    }

    pub fn session_defaults(&mut self) {
        let defaults = local_session_defaults();
        self.session_environment = defaults.environment.clone();
        let entries = defaults.environment.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>();
        self.open_editor(EditTarget::SessionDefaults(SessionDraft {
            shell_integration: defaults.shell_integration,
            login: defaults.login.unwrap_or(false),
            active: SessionField::Environment,
            inactive: [defaults.shell.unwrap_or_default(), defaults.args.join("\n"),
                defaults.initial_directory.unwrap_or_default(),
                defaults.scrollback_bytes.map(|bytes| bytes.to_string()).unwrap_or_default(),
                defaults.kitty_image_storage_mb.map(|mb| mb.to_string()).unwrap_or_default(),
                defaults.kitty_image_transmission_mib.map(|mib| mib.to_string()).unwrap_or_default(), String::new()],
        }), entries.join("\n"));
    }

    fn switch_session_field(&mut self, next: SessionField, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_preedit(win, cx);
        if let Some(field) = &mut self.editor
            && let EditTarget::SessionDefaults(draft) = &mut field.target
        {
            draft.inactive[draft.active as usize] = std::mem::take(&mut field.text);
            field.text = std::mem::take(&mut draft.inactive[next as usize]);
            draft.active = next;
            field.anchor = 0;
            field.caret = field.text.len();
            self.composition = Default::default();
        }
    }

    fn toggle_adaptive_group(&mut self, index: usize) {
        if let Some(Editor { target: EditTarget::Effects { groups, zoom_mode: EffectZoomMode::Adaptive, .. }, message, .. }) = &mut self.editor {
            groups.checked[index] = !groups.checked[index];
            *message = None;
        }
    }

    pub fn open_effects(&mut self) {
        let effects = self.settings.settings.effects.as_ref().and_then(|t| t.terminal.as_ref());
        let particles = effects.and_then(|e| e.typing_particles.as_ref());
        let threshold = effects.and_then(|e| e.cursor_trail.as_ref()?.start_threshold).unwrap_or([2., 2.]);
        let decay = effects.and_then(|e| e.cursor_trail.as_ref()?.decay).unwrap_or([0.1, 0.4]);
        let delay = effects.and_then(|e| e.cursor_trail.as_ref()?.delay_ms).unwrap_or(3);
        let count = particles.and_then(|p| p.amount).unwrap_or(6);
        let scale = particles.and_then(|p| p.scale).unwrap_or(1.);
        let smear_color = effects.and_then(|e| e.cursor_trail.as_ref()?.smear.as_ref()?.color.as_ref())
            .map_or("#ffffff00", |c| c.as_str());
        let blaze = effects.and_then(|e| e.cursor_trail.as_ref()?.blaze.as_ref());
        let lightning = effects.and_then(|e| e.cursor_trail.as_ref()?.lightning.as_ref());
        let core_width = lightning.and_then(|l| l.core_width).unwrap_or(1.15);
        let camera = self.settings.settings.effects.as_ref().and_then(|e| e.camera.as_ref());
        let behavior = self.settings.settings.effects.as_ref().and_then(|fx| fx.behavior.as_ref());
        let glow_width = lightning.and_then(|l| l.glow_width).unwrap_or(5.5);
        self.open_editor(EditTarget::Effects {
            groups: GroupDraft::new(camera.and_then(|c| c.adaptive_group.as_ref())),
            zoom_mode: camera.and_then(|c| c.zoom_mode).unwrap_or(EffectZoomMode::Adaptive),
            depth_blur: !self.settings.settings.effects.as_ref().and_then(|e| e.disabled.as_ref()).is_some_and(|list| list.iter().any(|name| name == "camera.dof")),
            trail: effects::CursorTrailMode::current(&self.settings.settings),
            preset: particles.and_then(|p| p.preset).unwrap_or(ParticlePreset::Sparks),
            active: EffectField::Count, inactive: [String::new(), scale.to_string(), delay.max(1).to_string(), decay[0].to_string(), decay[1].to_string(), threshold[0].to_string(), threshold[1].to_string(), smear_color.to_owned(),
                blaze.and_then(|b| b.duration).unwrap_or(0.5).to_string(),
                blaze.and_then(|b| b.color.as_ref()).map_or("#ffb929", |c| c.as_str()).to_owned(),
                blaze.and_then(|b| b.accent_color.as_ref()).map_or("#ff0000", |c| c.as_str()).to_owned(),
                lightning.and_then(|l| l.duration).unwrap_or(0.14).to_string(),
                lightning.and_then(|l| l.color.as_ref()).map_or("#ffb929", |c| c.as_str()).to_owned(),
                lightning.and_then(|l| l.glow_color.as_ref()).map_or("#bd0000", |c| c.as_str()).to_owned(),
                lightning.and_then(|l| l.jaggedness).unwrap_or(0.085).to_string(), core_width.to_string(), glow_width.to_string(),
                self.typing_camera_intensity.to_string(),
                camera.and_then(|c| c.zoom).unwrap_or(adaptive::TYPING_ZOOM).to_string(),
                camera.and_then(|c| c.adaptive_zoom_in_seconds).unwrap_or(10.).to_string(),
                camera.and_then(|c| c.adaptive_zoom_out_seconds).unwrap_or(1.5).to_string(),
                behavior.and_then(|b| b.enter_duration).unwrap_or(0.8).to_string(),
                behavior.and_then(|b| b.idle_after).unwrap_or(1.5).to_string(),
                behavior.and_then(|b| b.leave_duration).unwrap_or(2.5).to_string(),
                effects.and_then(|e| e.typing_pane_zoom.as_ref()?.scale).unwrap_or(1.1).to_string(),
                blur_color_text(camera.and_then(|c| c.dof_blur_tint.as_ref()))],
        }, count.to_string());
    }

    /// Godot's Rename Session dialog: closes once the server renames the
    /// session, or keeps the name and says it could not.
    pub(super) fn session_rename_reply(&mut self, id: u64, failed: bool) -> bool {
        let Some(field) = &mut self.editor else { return false };
        if field.renaming != Some(id) { return false }
        field.renaming = None;
        if failed {
            field.message = Some("Could not rename session");
        } else {
            self.dismiss_editor();
        }
        true
    }

    pub(super) fn font_reply(&mut self, id: u64, failure: Option<String>) -> bool {
        self.form_reply(id, failure)
    }

    pub fn terminal_bell(&mut self) {
        let (ms, color, audible) = self.bell_preferences();
        self.open_editor(EditTarget::Bell { editing_color: false, other: color, audible }, ms.to_string());
    }

    fn switch_effect_field(&mut self, next: EffectField, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_preedit(win, cx);
        if let Some(field) = &mut self.editor
            && let EditTarget::Effects { active, inactive, .. } = &mut field.target {
            inactive[*active as usize] = std::mem::take(&mut field.text);
            field.text = std::mem::take(&mut inactive[next as usize]);
            *active = next;
            field.anchor = 0;
            field.caret = field.text.len();
            self.composition = Default::default();
        }
    }

    pub(super) fn switch_pair_field(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_preedit(win, cx);
        if let Some(field) = &mut self.editor
            && let EditTarget::Bell { editing_color: second, other, .. }
                | EditTarget::Selection { editing_bypass: second, other, .. } = &mut field.target {
            std::mem::swap(other, &mut field.text);
            *second = !*second;
            field.anchor = 0;
            field.caret = field.text.len();
            self.composition = Default::default();
        }
    }

    pub fn selection_preferences(&mut self) {
        // The bypass field comes first and is edited first.
        let bypass = self.settings.settings.terminal.as_ref().and_then(|t| t.mouse_bypass_modifiers).unwrap_or(mouse_bindings::SHIFT);
        self.open_editor(
            EditTarget::Selection { policy: self.copy_on_select, default_boundaries: self.selection_word_boundaries.is_none(),
                editing_bypass: true, other: self.selection_word_boundaries.as_deref().unwrap_or_default().iter().collect(),
            },
            mouse_bindings::modifiers_text(bypass),
        );
    }

    pub fn input_settings(&mut self) {
        self.open_editor(EditTarget::ScrollSpeed, self.scroll_multiplier.to_string());
    }

    fn open_editor(&mut self, target: EditTarget, text: String) {
        self.lists.get("editor-panel", false).rest_at_start();
        self.editor = Some(Editor {
            world: self.world,
            bindings: matches!(target, EditTarget::ScrollSpeed).then(|| mouse_bindings::Draft::new(self.mouse_bindings.clone())),
            target,
            message: None,
            renaming: None,
            row: None,
            anchor: 0,
            caret: text.len(),
            text,
            color: None,
        });
        self.composition = Default::default();
    }

    fn dismiss_editor(&mut self) {
        self.editor = None;
        self.composition = Default::default();
    }

    fn submit_editor(&mut self, win: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        self.commit_active_preedit(win, cx);
        let Some(mut field) = self.editor.take() else {
            return Ok(());
        };
        self.composition = Default::default();
        if let EditTarget::Effects { groups, zoom_mode, depth_blur, trail, preset, active, inactive } = &field.target {
            if field.world != self.world {
                field.message = Some("The world changed. Reopen Effects to edit its settings.");
                self.editor = Some(field);
                return Ok(());
            }
            let value = |key: EffectField| if key == *active { &field.text } else { &inactive[key as usize] };
            let number = |key: EffectField| value(key).trim().parse::<f64>().ok()
                .filter(|n| n.is_finite() && if key == EffectField::Jaggedness { *n >= 0. } else { *n > 0. })
                .ok_or(key);
            let trail_number = |key: EffectField| {
                let (min, max) = key.bounds().expect("numeric trail setting");
                number(key).and_then(|n| (min..=max).contains(&n).then_some(n).ok_or(key))
            };
            let color = |key: EffectField| serde_json::from_value::<graffitty_client_config::config::Color>(
                json!(value(key).trim())).map_err(|_| key);
            let duration_field = |key| number(key).and_then(|seconds| {
                (0.001..=60.).contains(&seconds).then_some(seconds).ok_or(key)
            });
            let current_maximum = self.settings.settings.effects.as_ref()
                .and_then(|fx| fx.camera.as_ref()?.zoom).unwrap_or(1.);
            let parsed = || {
                let hold = value(EffectField::CameraHold).trim().parse::<f64>().ok()
                    .filter(|n| (0.0..=60.0).contains(n)).ok_or(EffectField::CameraHold)?;
                let pane_zoom = number(EffectField::PaneZoom)?;
                if !(1.0..=2.0).contains(&pane_zoom) { return Err(EffectField::PaneZoom); }
                let tint = color(EffectField::BlurColor)?;
                if tint.as_str().len() != 7 { return Err(EffectField::BlurColor); }
                let timing = (duration_field(EffectField::CameraRise)?, hold, duration_field(EffectField::CameraDecay)?);
                let intensity = value(EffectField::TypingIntensity).trim().parse::<f64>().ok()
                    .filter(|n| (0.0..=1.0).contains(n)).ok_or(EffectField::TypingIntensity)?;
                let maximum = number(EffectField::MaximumZoom)?;
                if maximum != current_maximum && !(1.0..=2.0).contains(&maximum) {
                    return Err(EffectField::MaximumZoom);
                }
                let fast = number(EffectField::FastDecay)?;
                let slow = number(EffectField::SlowDecay)?;
                if !(0.001..=60.).contains(&fast) { return Err(EffectField::FastDecay); }
                if !(fast..=60.).contains(&slow) { return Err(EffectField::SlowDecay); }
                Ok((
                    [fast, slow], color(EffectField::SmearColor)?, trail_number(EffectField::BlazeDuration)?,
                    color(EffectField::BlazeColor)?, color(EffectField::BlazeAccentColor)?, trail_number(EffectField::Duration)?, color(EffectField::CoreColor)?, color(EffectField::GlowColor)?,
                    trail_number(EffectField::Jaggedness)?, trail_number(EffectField::CoreWidth)?, trail_number(EffectField::GlowWidth)?,
                    duration_field(EffectField::AdaptiveIn)?, duration_field(EffectField::AdaptiveOut)?, maximum, intensity, timing, pane_zoom, tint
                ))
            };
            let (decay, smear_color, blaze_duration, blaze_color, blaze_accent, duration, color, glow_color, jaggedness, core_width, glow_width, adaptive_in, adaptive_out, maximum, intensity, (rise, hold, fall), pane_zoom, tint) = match parsed() {
                Ok(values) => values,
                Err(key) => {
                    field.message = Some(key.label());
                    self.editor = Some(field);
                    return Ok(());
                }
            };
            let Some(delay) = value(EffectField::Delay).trim().parse::<f64>().ok()
                .filter(|n| n.fract() == 0. && (0.0..=10000.).contains(n)) else {
                field.message = Some(EffectField::Delay.label());
                self.editor = Some(field);
                return Ok(());
            };
            let delay = if trail.0.is_some() { delay as i64 } else { 0 };
            let count = value(EffectField::Count);
            let scale = value(EffectField::Scale);
            let threshold = |key| value(key).trim().parse::<f64>().ok().filter(|n| (0.0..=10000.).contains(n));
            let count = count.trim().parse::<f64>().ok()
                .filter(|n| n.fract() == 0. && (1.0..=2048.0).contains(n));
            let scale = scale.trim().parse::<f64>().ok().filter(|n| (0.01..=100.).contains(n));
            field.message = match (count, scale, threshold(EffectField::HorizontalThreshold), threshold(EffectField::VerticalThreshold)) {
                (None, _, _, _) => Some("Particle count"),
                (_, None, _, _) => Some("Particle size"),
                (_, _, None, _) => Some(EffectField::HorizontalThreshold.label()),
                (_, _, _, None) => Some(EffectField::VerticalThreshold.label()),
                (Some(count), Some(scale), Some(horizontal), Some(vertical)) => {
                    let count = count as i64;
                    let disabled = self.settings.settings.effects.as_ref().and_then(|e| e.disabled.as_deref()).unwrap_or(&[]);
                    let disabled_change = (disabled.iter().any(|name| name == "camera.dof") == *depth_blur).then(|| {
                        let mut updated = disabled.to_vec();
                        if *depth_blur { updated.retain(|name| name != "camera.dof"); }
                        else { updated.push("camera.dof".into()); }
                        updated
                    });
                    let previous_tint = self.settings.settings.effects.as_ref()
                        .and_then(|e| e.camera.as_ref()?.dof_blur_tint.as_ref());
                    let tint_changed = !blur_color_text(previous_tint).eq_ignore_ascii_case(tint.as_str());
                    let effects = self.settings.settings.effects.get_or_insert_default().terminal.get_or_insert_default();
                    let previous_delay = effects.cursor_trail.as_ref().and_then(|t| t.delay_ms).unwrap_or(3);
                    let previous_style = effects.cursor_trail.as_ref().and_then(|t| t.style)
                        .unwrap_or(graffitty_client_config::config::TrailStyle::Lightning);
                    let style_change = trail.0.filter(|style| *style != previous_style);
                    let delay_change = (previous_delay != delay).then_some(delay);
                    let previous_decay = effects.cursor_trail.as_ref().and_then(|t| t.decay).unwrap_or([0.1, 0.4]);
                    let decay_change = (decay != previous_decay).then_some(decay);
                    let previous_threshold = effects.cursor_trail.as_ref().and_then(|t| t.start_threshold).unwrap_or([2., 2.]);
                    let threshold = [horizontal, vertical];
                    let threshold_change = (previous_threshold != threshold).then_some(threshold);
                    let previous_smear = effects.cursor_trail.as_ref().and_then(|t| t.smear.as_ref()?.color.as_ref())
                        .map_or("#ffffff00", |c| c.as_str());
                    let smear_change = (smear_color.as_str() != previous_smear).then_some(SmearTrail { color: Some(smear_color) });
                    let blaze = effects.cursor_trail.as_ref().and_then(|t| t.blaze.as_ref());
                    let changed = BlazeTrail {
                        duration: (blaze.and_then(|b| b.duration).unwrap_or(0.5) != blaze_duration).then_some(blaze_duration),
                        color: (blaze.and_then(|b| b.color.as_ref()).map_or("#ffb929", |c| c.as_str()) != blaze_color.as_str()).then_some(blaze_color),
                        accent_color: (blaze.and_then(|b| b.accent_color.as_ref()).map_or("#ff0000", |c| c.as_str()) != blaze_accent.as_str()).then_some(blaze_accent),
                    };
                    let blaze_change = (changed != BlazeTrail::default()).then_some(changed);
                    let lightning = effects.cursor_trail.as_ref().and_then(|t| t.lightning.as_ref());
                    let changed = LightningTrail {
                        duration: (lightning.and_then(|l| l.duration).unwrap_or(0.14) != duration).then_some(duration),
                        color: (lightning.and_then(|l| l.color.as_ref()).map_or("#ffb929", |c| c.as_str()) != color.as_str()).then_some(color),
                        glow_color: (lightning.and_then(|l| l.glow_color.as_ref()).map_or("#bd0000", |c| c.as_str()) != glow_color.as_str()).then_some(glow_color),
                        jaggedness: (lightning.and_then(|l| l.jaggedness).unwrap_or(0.085) != jaggedness).then_some(jaggedness),
                        core_width: (lightning.and_then(|l| l.core_width).unwrap_or(1.15) != core_width).then_some(core_width),
                        glow_width: (lightning.and_then(|l| l.glow_width).unwrap_or(5.5) != glow_width).then_some(glow_width),
                    };
                    let lightning_change = (changed != LightningTrail::default()).then_some(changed);
                    let trail_change = (style_change.is_some() || delay_change.is_some() || decay_change.is_some() || threshold_change.is_some() || smear_change.is_some() || blaze_change.is_some() || lightning_change.is_some()).then(|| CursorTrailSection {
                        style: style_change, blaze: blaze_change.clone(),
                        decay: decay_change, delay_ms: delay_change, start_threshold: threshold_change, smear: smear_change.clone(), lightning: lightning_change.clone(), ..Default::default()
                    });
                    let particles = effects.typing_particles.get_or_insert_default();
                    let preset_change = (particles.preset.unwrap_or(ParticlePreset::Sparks) != *preset).then_some(*preset);
                    let amount_change = (particles.amount.unwrap_or(6) != count).then_some(count);
                    let scale_change = (particles.scale.unwrap_or(1.) != scale).then_some(scale);
                    let pane_change = (effects.typing_pane_zoom.as_ref().and_then(|z| z.scale).unwrap_or(1.1) != pane_zoom).then_some(pane_zoom);
                    if (tint_changed || pane_change.is_some() || disabled_change.is_some() || preset_change.is_some() || amount_change.is_some() || scale_change.is_some() || trail_change.is_some())
                        && let Some(path) = &cx.global::<commands::RememberedFile>().0
                        && let Err(error) = graffitty_client_config::remembered::remember_effect_settings(
                            path, preset_change, amount_change, scale_change, pane_change, trail_change, disabled_change.as_deref(), tint_changed.then_some(&tint),
                        )
                    {
                        self.editor = Some(field);
                        return Err(anyhow::anyhow!(error));
                    }
                    if pane_change.is_some() { effects.typing_pane_zoom.get_or_insert_default().scale = pane_change; }
                    particles.preset = preset_change.or(particles.preset);
                    particles.amount = amount_change.or(particles.amount);
                    particles.scale = scale_change.or(particles.scale);
                    if let Some(decay) = decay_change {
                        effects.cursor_trail.get_or_insert_default().decay = Some(decay);
                    }
                    if let Some(threshold) = threshold_change {
                        effects.cursor_trail.get_or_insert_default().start_threshold = Some(threshold);
                    }
                    if let Some(change) = blaze_change {
                        let blaze = effects.cursor_trail.get_or_insert_default().blaze.get_or_insert_default();
                        blaze.duration = change.duration.or(blaze.duration);
                        if change.color.is_some() { blaze.color = change.color; }
                        if change.accent_color.is_some() { blaze.accent_color = change.accent_color; }
                    }
                    if let Some(smear) = smear_change {
                        effects.cursor_trail.get_or_insert_default().smear = Some(smear);
                    }
                    if let Some(change) = lightning_change {
                        let lightning = effects.cursor_trail.get_or_insert_default().lightning.get_or_insert_default();
                        lightning.duration = change.duration.or(lightning.duration);
                        lightning.jaggedness = change.jaggedness.or(lightning.jaggedness);
                        lightning.core_width = change.core_width.or(lightning.core_width);
                        lightning.glow_width = change.glow_width.or(lightning.glow_width);
                        if change.color.is_some() { lightning.color = change.color; }
                        if change.glow_color.is_some() { lightning.glow_color = change.glow_color; }
                    }
                    if let Some(style) = style_change {
                        effects.cursor_trail.get_or_insert_default().style = Some(style);
                    }
                    if let Some(delay) = delay_change {
                        effects.cursor_trail.get_or_insert_default().delay_ms = Some(delay);
                        self.cursor_trail_delay = if delay > 0 { delay } else { previous_delay };
                    }
                    let camera = self.settings.settings.effects.as_ref().and_then(|fx| fx.camera.as_ref());
                    let change_in = adaptive_in != camera.and_then(|c| c.adaptive_zoom_in_seconds).unwrap_or(10.);
                    let change_out = adaptive_out != camera.and_then(|c| c.adaptive_zoom_out_seconds).unwrap_or(1.5);
                    self.typing_camera_intensity = intensity;
                    let change_mode = *zoom_mode != camera.and_then(|c| c.zoom_mode).unwrap_or(EffectZoomMode::Adaptive);
                    let selected = groups.selected();
                    let change_group = selected != GroupDraft::new(camera.and_then(|c| c.adaptive_group.as_ref())).selected();
                    if tint_changed || change_group || change_in || change_out || change_mode || maximum != current_maximum {
                        let camera = self.settings.settings.effects.get_or_insert_default().camera.get_or_insert_default();
                        if tint_changed { camera.dof_blur_tint = Some(tint); }
                        if change_group { camera.adaptive_group = Some(selected); }
                        if maximum != current_maximum { camera.zoom = Some(maximum); }
                        if change_mode { camera.zoom_mode = Some(*zoom_mode); self.adaptive = Default::default(); }
                        if change_in { camera.adaptive_zoom_in_seconds = Some(adaptive_in); }
                        if change_out { camera.adaptive_zoom_out_seconds = Some(adaptive_out); }
                    }
                    let behavior = self.settings.settings.effects.get_or_insert_default().behavior.get_or_insert_default();
                    if rise != behavior.enter_duration.unwrap_or(0.8) { behavior.enter_duration = Some(rise); }
                    if hold != behavior.idle_after.unwrap_or(1.5) { behavior.idle_after = Some(hold); }
                    if fall != behavior.leave_duration.unwrap_or(2.5) { behavior.leave_duration = Some(fall); }
                    if let Some(disabled) = disabled_change {
                        self.settings.settings.effects.get_or_insert_default().disabled = Some(disabled);
                    }
                    if style_change.is_some() || delay_change.is_some() {
                        self.refresh_cursor_trail_mode(cx);
                    }
                    Some("Effects applied to this window.")
                }
            };
            self.editor = Some(field);
            return Ok(());
        }
        if let EditTarget::Form(_) = &field.target {
            return self.submit_form(field);
        }
        if let EditTarget::Bell { editing_color, other, audible } = &field.target {
            if field.world != self.world {
                field.message = Some("The world changed. Reopen Terminal Bell.");
                self.editor = Some(field);
                return Ok(());
            }
            let (duration, color) = if *editing_color { (other, &field.text) } else { (&field.text, other) };
            match (duration.trim().parse::<i64>(), serde_json::from_value(json!(color.trim()))) {
                (Ok(ms @ 0..=60000), Ok(color)) => {
                    let settings = self.settings.settings.terminal.get_or_insert_with(Default::default);
                    settings.visual_bell_duration_ms = Some(ms);
                    settings.visual_bell_color = Some(color);
                    settings.audible_bell = Some(*audible);
                    field.message = Some("Bell preferences applied.");
                }
                (Ok(0..=60000), Err(_)) => field.message = Some("Visual bell color"),
                // TerminalBellSettings.apply_changes, then TerminalConfig.validate.
                (Ok(_), _) => field.message = Some("visual_bell_duration_ms must be between 0 and 60000"),
                (Err(_), _) => field.message = Some("Bell duration must be a whole number of milliseconds."),
            }
            self.editor = Some(field);
            return Ok(());
        }
        if let EditTarget::Selection { policy, default_boundaries, editing_bypass, ref other } = field.target {
            if field.world != self.world {
                field.message = Some("The world changed. Reopen Selection Preferences.");
                self.editor = Some(field);
                return Ok(());
            }
            let (bypass, boundaries) = if editing_bypass { (&field.text, other) } else { (other, &field.text) };
            // TerminalSelectionSettings.apply_changes.
            let Some(bypass) = mouse_bindings::parse_modifiers(bypass) else {
                field.message = Some("Use Ctrl, Shift, Alt or Meta, joined with +.");
                self.editor = Some(field);
                return Ok(());
            };
            let terminal = self.settings.settings.terminal.get_or_insert_with(Default::default);
            terminal.mouse_bypass_modifiers = Some(bypass);
            terminal.selection_word_boundaries = (!default_boundaries).then(|| boundaries.clone());
            terminal.copy_on_select = Some(policy);
            self.selection_word_boundaries = (!default_boundaries).then(|| boundaries.chars().collect());
            self.copy_on_select = policy;
            field.message = Some("Selection preferences applied.");
            self.editor = Some(field);
            return Ok(());
        }
        if let EditTarget::SessionDefaults(draft) = &field.target {
            let value = |key| draft.value(key, &field.text);
            let defaults = parse_environment(value(SessionField::Environment)).and_then(|environment| {
                let shell = resolve_session_shell(value(SessionField::Shell), &environment)?;
                let cwd = value(SessionField::Directory).trim();
                let directory = if cwd.is_empty() {
                    None
                } else {
                    let path = std::path::Path::new(cwd);
                    if !path.is_absolute() || !path.is_dir() {
                        return Err("Initial directory must be an existing absolute directory.");
                    }
                    Some(cwd.to_owned())
                };
                let text = value(SessionField::Arguments);
                if text.len() > 262144 || text.contains('\0') {
                    return Err("Arguments must fit in 256 KiB without NUL.");
                }
                let args: Vec<String> = text.split('\n').filter(|s| !s.is_empty()).map(str::to_owned).collect();
                if args.len() > 128 {
                    return Err("Use at most 128 arguments.");
                }
                let [scrollback, storage, upload] = BUDGET_LIMITS.map(|(key, min, max)| parse_budget(value(key), min, max, key));
                Ok((shell, args, directory, environment, scrollback?, storage?, upload?))
            });
            match defaults {
                Ok((shell, args, directory, environment, scrollback, storage, upload)) => {
                    set_local_session_defaults(LocalSessionDefaults {
                        shell,
                        initial_directory: directory,
                        shell_integration: draft.shell_integration,
                        login: Some(draft.login),
                        args,
                        scrollback_bytes: scrollback,
                        kitty_image_storage_mb: storage,
                        kitty_image_transmission_mib: upload,
                        environment: environment.clone(),
                    });
                    self.session_environment = environment;
                    field.message = Some("Defaults applied to future local sessions.");
                }
                Err(message) => field.message = Some(message),
            }
            self.editor = Some(field);
            return Ok(());
        }
        let EditTarget::Title(target) = field.target else {
            let draft = field.bindings.as_ref().expect("input settings draft");
            let tables = self.settings.settings.terminal.as_ref().and_then(|t| t.key_tables.as_ref());
            match draft.parse(&field.text, tables) {
                Ok((speed, rows)) => {
                    let terminal = self.settings.settings.terminal.get_or_insert_with(Default::default);
                    terminal.mouse_bindings = Some(rows.clone());
                    terminal.scroll_multiplier = Some(speed);
                    self.mouse_bindings = rows;
                    self.scroll_multiplier = speed;
                    field.message = Some("Input settings applied.");
                }
                Err(message) => field.message = Some(message),
            }
            self.editor = Some(field);
            return Ok(());
        };
        let (owner, method, params) = match target {
            WorkspaceTarget::Session(id) => {
                if field.renaming.is_none() {
                    if self.messages.server_lost() {
                        field.message = Some("Server is not connected");
                    } else {
                        let ticket = self.connection.client.request_async(
                            json!({"type":"session_rename","name":format!("${id}"),"new_name":field.text}),
                        )?;
                        self.requests.push((ticket, None));
                        field.renaming = Some(ticket);
                    }
                }
                self.editor = Some(field);
                return Ok(());
            }
            WorkspaceTarget::Tab(id) => {
                if !self.state.tabs.contains_key(&id) {
                    return Ok(());
                }
                let Some(owner) = self
                    .metadata
                    .keys()
                    .copied()
                    .find(|pane| *pane < pane_id::CHROMIUM_BASE)
                else {
                    return Ok(());
                };
                (owner, "tab.set_title", json!({"id":id,"title":field.text}))
            }
            WorkspaceTarget::Pane(id)
                if id < pane_id::CHROMIUM_BASE && self.metadata.contains_key(&id) =>
            {
                (id, "window.set_title", json!({"title":field.text}))
            }
            WorkspaceTarget::Pane(id) => {
                let Some(owner) = self.metadata.get(&id).and_then(|m| m["owner"].as_u64()) else {
                    return Ok(());
                };
                (
                    owner,
                    "chromium.set_title",
                    json!({"chromium":pane_id::address(id),"title":field.text}),
                )
            }
        };
        self.request(json!({"type":"rpc","session":owner,"method":method,"params":params}))
    }

    pub(super) fn smoke_settings_input(&mut self, win: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let tab = Keystroke::parse("tab")?;
        let back = Keystroke::parse("shift-tab")?;
        self.session_defaults();
        self.switch_session_field(SessionField::Shell, win, cx);
        for key in SessionField::ORDER {
            let field = self.editor.as_ref().unwrap();
            anyhow::ensure!(matches!(&field.target, EditTarget::SessionDefaults(draft) if draft.active == key),
                "Tab skipped {}", key.label());
            self.replace_text_in_range(Some(0..usize::MAX), key.label(), win, cx);
            self.editor_key(&tab, input::KeyAction::Press, win, cx)?;
        }
        for key in SessionField::ORDER.into_iter().rev() {
            self.editor_key(&back, input::KeyAction::Press, win, cx)?;
            anyhow::ensure!(self.editor.as_ref().unwrap().text == key.label(), "Shift-Tab lost {}", key.label());
        }
        for mode in [EffectZoomMode::Adaptive, EffectZoomMode::Typing] {
            for blur in [false, true] {
                self.open_effects();
                let EditTarget::Effects { zoom_mode, depth_blur, .. } = &mut self.editor.as_mut().unwrap().target
                    else { anyhow::bail!("Effects dialog missing") };
                *zoom_mode = mode;
                *depth_blur = blur;
                let rows = EffectField::ORDER.into_iter().filter(|key| key.editable(mode, blur));
                for key in rows.clone() {
                    anyhow::ensure!(matches!(&self.editor.as_ref().unwrap().target,
                        EditTarget::Effects { active, .. } if *active == key), "Tab skipped {}", key.label());
                    self.replace_text_in_range(Some(0..usize::MAX), key.label(), win, cx);
                    self.editor_key(&tab, input::KeyAction::Press, win, cx)?;
                }
                for key in rows.rev() {
                    self.editor_key(&back, input::KeyAction::Press, win, cx)?;
                    anyhow::ensure!(self.editor.as_ref().unwrap().text == key.label(), "Shift-Tab lost {}", key.label());
                }
            }
        }
        self.terminal_bell();
        self.replace_and_mark_text_in_range(Some(0..usize::MAX), "150", None, win, cx);
        self.open_color_picker(color_picker::Target::Bell, true, Point::default(), win, cx);
        self.replace_and_mark_text_in_range(None, "하", None, win, cx);
        self.replace_text_in_range(None, "한", win, cx);
        for key in ["backspace", "tab", "enter"] {
            self.editor_key(&Keystroke::parse(key)?, input::KeyAction::Press, win, cx)?;
        }
        let field = self.editor.as_ref().unwrap();
        anyhow::ensure!(field.color_picker_open() && field.text == "150" && self.composition.text.is_empty());
        self.editor_key(&Keystroke::parse("escape")?, input::KeyAction::Press, win, cx)?;
        anyhow::ensure!(self.editor.as_ref().is_some_and(|field| !field.color_picker_open()));
        self.selection_preferences();
        let bypass = self.editor.as_ref().unwrap().text.clone();
        self.editor_key(&Keystroke::parse("tab")?, input::KeyAction::Press, win, cx)?;
        anyhow::ensure!(matches!(self.editor.as_ref().unwrap().target, EditTarget::Selection { editing_bypass: false, .. }));
        self.editor_key(&Keystroke::parse("shift-tab")?, input::KeyAction::Press, win, cx)?;
        let field = self.editor.as_ref().unwrap();
        anyhow::ensure!(matches!(field.target, EditTarget::Selection { editing_bypass: true, .. }) && field.text == bypass);
        for key in [EffectField::BlazeDuration, EffectField::Duration, EffectField::Jaggedness, EffectField::CoreWidth, EffectField::GlowWidth] {
            self.open_effects();
            self.switch_effect_field(key, win, cx);
            self.replace_text_in_range(Some(0..usize::MAX), "1e300", win, cx);
            self.submit_editor(win, cx)?;
            anyhow::ensure!(self.editor.as_ref().and_then(|field| field.message) == Some(key.label()),
                "Effects accepted an unrenderable value for {}", key.label());
        }
        Ok(())
    }

    pub fn editor_key(
        &mut self,
        k: &Keystroke,
        action: input::KeyAction,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let primary = if cfg!(target_os = "macos") {
            k.modifiers.platform
        } else {
            k.modifiers.control
        };
        let color_picker_open = self.editor.as_ref().is_some_and(Editor::color_picker_open);
        let multiline = self.editor.as_ref().is_some_and(Editor::multiline_active);
        match editor_control_key(
            k,
            action,
            color_picker_open,
            !self.composition.text.is_empty(),
            multiline,
            primary,
        ) {
            EditorControlKey::Ignore => return Ok(()),
            EditorControlKey::CloseColorPicker => {
                if let Some(field) = self.editor.as_mut() {
                    field.color = None;
                }
                self.held.insert(k.key.clone());
                return Ok(());
            }
            EditorControlKey::CommitPreedit => {
                self.commit_active_preedit(win, cx);
                self.held.insert(k.key.clone());
                return Ok(());
            }
            EditorControlKey::CancelPreedit => {
                self.cancel_editor_preedit(cx);
                self.held.insert(k.key.clone());
                return Ok(());
            }
            EditorControlKey::Dismiss => {
                self.dismiss_editor();
                return Ok(());
            }
            EditorControlKey::Submit => {
                let result = self.submit_editor(win, cx);
                if self.editor.as_ref().is_some_and(Editor::closing_async) {
                    self.held.insert(k.key.clone());
                }
                return result;
            }
            EditorControlKey::None => {}
        }
        let held_key = self.held.contains(&k.key);
        let Some(field) = self.editor.as_mut() else {
            return Ok(());
        };
        if let EditTarget::Selection { ref mut policy, default_boundaries: true, editing_bypass: false, .. } = field.target
            && matches!(k.key.as_str(), "left" | "right")
        {
            let choices = selection::POLICIES;
            let index = choices.iter().position(|(p, _)| p == policy).unwrap_or(0);
            let offset = if k.key == "left" { choices.len() - 1 } else { 1 };
            *policy = choices[(index + offset) % choices.len()].0;
            field.message = None;
            return Ok(());
        }
        let range = field.selection();
        let left = field.text[..field.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let right = field.caret
            + field.text[field.caret..]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
        match k.key.as_str() {
            "tab" if let EditTarget::Effects { active, zoom_mode, depth_blur, .. } = field.target => {
                let order = EffectField::ORDER;
                let step = if k.modifiers.shift { order.len() - 1 } else { 1 };
                let at = order.iter().position(|field| *field == active).unwrap();
                let mut next = (at + step) % order.len();
                while !order[next].editable(zoom_mode, depth_blur) { next = (next + step) % order.len(); }
                self.switch_effect_field(order[next], win, cx);
            }
            "tab" if matches!(field.target, EditTarget::Bell { .. } | EditTarget::Selection { .. }) => self.switch_pair_field(win, cx),
            "tab" if let EditTarget::Form(form) = &field.target => {
                let next = form.step(k.modifiers.shift);
                self.switch_form_field(next, win, cx);
            }
            "tab" if matches!(field.target, EditTarget::SessionDefaults(_)) => {
                let EditTarget::SessionDefaults(draft) = &field.target else { unreachable!() };
                let order = SessionField::ORDER;
                let offset = if k.modifiers.shift { order.len() - 1 } else { 1 };
                let at = order.iter().position(|field| *field == draft.active).unwrap();
                let next = order[(at + offset) % order.len()];
                self.switch_session_field(next, win, cx);
            }
            "enter" if multiline && !primary => {
                if action == input::KeyAction::Press || !held_key {
                    field.insert("\n");
                }
            }
            "escape" | "enter" => {}
            "a" if primary => {
                field.anchor = 0;
                field.caret = field.text.len();
            }
            "c" | "x" if primary => {
                if !range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(field.text[range].to_owned()));
                    if k.key == "x" {
                        field.insert("");
                    }
                }
            }
            "v" if primary => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    field.insert(&text);
                }
            }
            "left" | "right" | "home" | "end" => {
                field.caret = match k.key.as_str() {
                    "home" => 0,
                    "end" => field.text.len(),
                    "left" if primary => 0,
                    "right" if primary => field.text.len(),
                    "left" if !range.is_empty() && !k.modifiers.shift => range.start,
                    "right" if !range.is_empty() && !k.modifiers.shift => range.end,
                    "left" => left,
                    _ => right,
                };
                if !k.modifiers.shift {
                    field.anchor = field.caret;
                }
            }
            "backspace" | "delete" => {
                if range.is_empty() {
                    field.anchor = if k.key == "backspace" { left } else { right };
                }
                field.insert("");
            }
            _ => {
                if !primary
                    && !k.modifiers.control
                    && let Some(text) = &k.key_char
                {
                    field.insert(text);
                }
            }
        }
        Ok(())
    }

    pub fn title_context_menu(
        &self,
        target: WorkspaceTarget,
        at: Point<Pixels>,
        _win: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use context_menu::{Icon, Item};
        use MenuChoice::{Do, Slot};
        use graffitty_client_config::bindings::Action::*;
        let bindings = &cx.global::<commands::ShellBindings>().0;
        // WorkspacePane._title_menu_item: a bound action shows its shortcut.
        let hinted = |label: &str, action, value| {
            let label = self.label(label);
            let hint = commands::shortcut_text(bindings, action);
            Item::new(label, value).shortcut((!hint.is_empty()).then_some(hint))
        };
        let mut items: Vec<Option<Item<Option<MenuChoice>>>> = vec![];
        match target {
            // SessionContextMenu: Rename, then the destructive Kill.
            WorkspaceTarget::Session(_) => {
                let available = !self.messages.server_lost();
                items.extend([
                    Some(Item::new(self.label("Rename Session…"), None).disabled(!available)),
                    None,
                    Some(Item::new(self.label("Kill Session"), Some(Do(CloseSession))).icon(Icon::Asset("trash-2.svg")).danger().disabled(!available)),
                ]);
            }
            // TerminalTabBar._show_window_menu.
            WorkspaceTarget::Tab(tab) => {
                // TerminalTabBar._show_window_menu: a subtab family lists its
                // slots first, its current one checked.
                for (slot, title, checked) in self.subtab_slots(tab) {
                    items.push(Some(Item::new(title, Some(Slot(slot))).radio(checked).wrap_title()));
                }
                if items.len() > 0 {
                    items.push(None);
                }
                items.push(Some(Item::new(self.label("Rename Tab…"), None)));
                // Offered where the app opens windows (TerminalApplication.opens_windows:
                // not on touch); with one tab it focuses this window.
                if !self.touch.enabled {
                    items.push(Some(Item::new(self.label("Move Tab to New Window"), Some(Do(NewWindow)))));
                }
                items.push(Some(Item::new(self.label("Close Tab"), Some(Do(CloseTab))).icon(Icon::Asset("trash-2.svg")).danger()));
            }
            // WorkspacePane._update_title_menu_hints: one ordered definition,
            // the destructive group last.
            WorkspaceTarget::Pane(id) => {
                let tiled = self.tab.and_then(|t| self.state.layout.tabs.get(&t))
                    .is_some_and(|l| l.enabled && l.window(&pane_id::address(id)).is_some_and(|w| w.in_main()));
                let (label, action) = if tiled {
                    ("Balance tile sizes", BalanceTileSizes)
                } else {
                    ("Resize pane to fit Main View", ResizePaneToFitMainView)
                };
                let hint = if tiled && commands::shortcut_text(bindings, action).is_empty() {
                    ResizePaneToFitMainView
                } else { action };
                items.extend([
                    Some(hinted("Rename Pane…", RenamePane, Some(Do(RenamePane)))),
                    Some(hinted(label, hint, Some(Do(action)))),
                    None,
                ]);
                if id < pane_id::CHROMIUM_BASE {
                    for (label, action, direction) in [
                        ("New Pane Left", NewPaneLeft, "left"),
                        ("New Pane Right", NewPaneRight, "right"),
                        ("New Pane Above", NewPaneAbove, "up"),
                        ("New Pane Below", NewPaneBelow, "down"),
                    ] {
                        items.push(Some(hinted(label, action, Some(Do(action))).icon(Icon::Svg(context_menu::split_icon(direction)))));
                    }
                    items.extend([
                        None,
                        Some(hinted("Open filetree", ToggleFiletree, Some(Do(ToggleFiletreeFocus))).icon(Icon::Asset("folder-tree.svg"))),
                        Some(hinted("Open Chromium", NewChromium, Some(Do(NewChromium))).icon(Icon::Asset("chromium-white.svg"))),
                    ]);
                }
                    items.extend([
                        Some(hinted("Pane status", PaneStatus, Some(Do(PaneStatus))).icon(Icon::Asset("stats.svg"))),
                        None,
                    ]);
                
                items.push(Some(hinted("Close pane", ClosePane, Some(Do(ClosePane))).icon(Icon::Asset("trash-2.svg")).danger()));
            }
        }
        let list = context_menu::popup(self, "title-context-menu", at, items, cx, move |ui, choice, w, cx| {
            ui.title_context = None;
            let action = match choice {
                Some(Slot(slot)) => {
                    if let WorkspaceTarget::Tab(tab) = target {
                        ui.choose_subtab_slot(tab, slot, cx);
                    }
                    cx.notify();
                    return;
                }
                Some(Do(action)) => Some(action),
                None => None,
            };
            match target {
                WorkspaceTarget::Session(id) if action == Some(CloseSession) => ui.prompt_close_session_row(id),
                WorkspaceTarget::Session(_) => ui.rename_from_menu(target, cx),
                WorkspaceTarget::Tab(tab) => match action {
                    // TerminalTabBar → request_close_tab: asks only when
                    // a pane is running something, like the tab's ×.
                    Some(CloseTab) => {
                        let result = ui.request_conditional_close(target);
                        ui.result(result, cx);
                    }
                    Some(NewWindow) => ui.detach_tab(tab, None, w, cx),
                    _ => ui.start_rename(target),
                },
                WorkspaceTarget::Pane(id)
                    if ui.subscribed.contains(&SessionId(id)) =>
                {
                    let was_focused = ui.pane == Some(id);
                    if !was_focused {
                        ui.composition = Default::default();
                    }
                    ui.pane = Some(id);
                    if action == Some(PaneStatus) {
                        // WorkspacePane._toggle_resource_monitor: only close if already
                        // open for this pane; otherwise focus this pane and keep/open it.
                        let open = ui.docks.panel_visible(2);
                        let hide = open && was_focused;
                        let _ = ui.request_pane_focus(id);
                        if open == hide {
                            let result = ui.perform(PaneStatus, cx);
                            ui.result(result, cx);
                        }
                    } else if let Some(action) = action {
                        let result = ui.perform(action, cx);
                        ui.result(result, cx);
                    }
                }
                _ => {}
            }
            cx.notify();
        });
        context_menu::overlay(self, list, |ui| ui.title_context = None, cx)
    }

    pub fn editor_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        if let Some(inline) = self.inline_session_field(cx) {
            return inline;
        }
        let field = self.editor.as_ref().unwrap();
        // Rename dialogs copy Godot's ConfirmationDialog: dark window, a
        // focused field with a lilac ring, bordered buttons, OK first.
        let titled = matches!(field.target, EditTarget::Title(_));
        // Godot's settings dialogs put their status line first; a title
        // editor keeps its hint under the field.
        let message_label: Option<String> = match field.target {
            EditTarget::Effects { .. } | EditTarget::Bell { .. } | EditTarget::SessionDefaults(_) | EditTarget::Selection { .. } => field.message,
            EditTarget::Form(_) => None,
            EditTarget::ScrollSpeed => field.message,
            EditTarget::Title(WorkspaceTarget::Session(_)) => field.message,
            EditTarget::Title(_) => Some("Leave empty to restore the automatic title."),
        }.map(|message| {
            let mut label = self.label(message);
            if let Some((_, min, max)) = BUDGET_LIMITS.iter().find(|(key, _, _)| key.label() == message) {
                label = self.label("%s must be a whole number from %d to %d.").replace("%s", &label)
                    .replacen("%d", &min.to_string(), 1)
                    .replacen("%d", &max.to_string(), 1);
            }
            if message == INVALID_SHELL
                && let EditTarget::SessionDefaults(draft) = &field.target {
                label = label.replace("%s", draft.value(SessionField::Shell, &field.text));
            }
            if let EditTarget::Effects { active, inactive, .. } = &field.target
                && let Some(key) = EffectField::ORDER.into_iter().find(|key| key.label() == message)
            {
                let text = |key: EffectField| if key == *active { field.text.as_str() } else { inactive[key as usize].as_str() };
                label = key.error(text(key), text(EffectField::FastDecay), |s| self.label(s));
            }
            if message == PROTECTED_ENVIRONMENT
                && let EditTarget::SessionDefaults(draft) = &field.target {
                label = label.replace("%s", protected_name(draft.value(SessionField::Environment, &field.text)).unwrap_or_default());
            }
            label
        });
        let range = field.selection();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let mut text = div()
            .relative()
            .flex()
            .overflow_hidden()
            .p(px(5.))
            .min_h(px(28.))
            .bg(rgb(0x20242c))
            .when(field.read_only(), |d| d.opacity(0.5))
            // UIAccent: the edited field has the 2 pt accent focus ring.
            .when(!titled, |d| d.rounded(px(6.)).border_2().border_color(rgb(0xc6a0f6)))
            .when(titled, |d| d.items_center().min_h(px(34.)).px(px(4.)).rounded(px(4.)).bg(rgb(0x1e1f22))
                .border(px(2.)).border_color(rgb(0xc6a0f6)).text_size(px(18.)))
            .child(field.text[..range.start].to_owned());
        if !self.composition.text.is_empty() {
            text = text.child(self.composition.text.clone());
        } else if range.is_empty() {
            text = text.child(div().w(px(1.)).bg(rgb(chrome::CARET)));
        } else {
            text = text.child(
                div()
                    .bg(rgb(chrome::SELECTION))
                    .text_color(rgb(chrome::SELECTED_TEXT))
                    .child(field.text[range.clone()].to_owned()),
            );
        }
        text = text.child(field.text[range.end..].to_owned());
        if field.text.is_empty() && self.composition.text.is_empty()
            && matches!(field.target, EditTarget::Title(WorkspaceTarget::Session(_))) {
            text = text.child(div().text_color(rgb(0x7f8794)).child(self.label("Automatic name")));
        }
        if matches!(field.target, EditTarget::SessionDefaults(SessionDraft { active: SessionField::Environment | SessionField::Arguments, .. })) {
            text = multiline_field(field, &self.composition.text);
        }
        if matches!(&field.target, EditTarget::Form(form) if form.multiline()) {
            text = multiline_field(field, &self.composition.text).h(px(380.));
        }
        if field.text.is_empty() && self.composition.text.is_empty()
            && let Some(draft) = &field.bindings
        {
            // TerminalInputSettings.text_field placeholders.
            let hint = match draft.active {
                mouse_bindings::Slot::Modifiers(_) => Some("Modifiers"),
                mouse_bindings::Slot::Action(_) => Some("Action"),
                mouse_bindings::Slot::Speed => None,
            };
            text = text.children(hint.map(|hint| div().text_color(rgb(0x7f8794)).child(self.label(hint))));
        }
        text = text.when(!field.color_picker_open(), |text| text.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, cx| {
                    win.handle_input(&focus, ElementInputHandler::new(bounds.intersect(&win.content_mask().bounds), entity), cx)
                },
            )
            .absolute()
            .size_full(),
        ));
        // Fields that are not being edited show as clickable boxes; the
        // edited one takes their place.
        let inactive_box = |id: &'static str, value: String, cx: &mut Context<Self>| {
            div().id(id).cursor_text().overflow_hidden().p(px(5.)).min_h(px(28.)).bg(rgb(0x20242c))
                .child(value)
                .on_click(cx.listener(|ui, _, win, cx| { ui.switch_pair_field(win, cx); cx.notify(); }))
        };
        let (text, mut selection_bypass) = match &field.target {
            EditTarget::Selection { editing_bypass: true, other, .. } => (div().child(inactive_box("selection-boundaries", other.clone(), cx)), Some(text.into_any_element())),
            EditTarget::Selection { other, .. } => (text, Some(inactive_box("selection-bypass", other.clone(), cx).into_any_element())),
            _ => (text, None),
        };
        let (text, mut binding_text) = match field.bindings.as_ref() {
            Some(draft) if draft.active != mouse_bindings::Slot::Speed => (
                div().child(self.inactive_field("scroll-speed".into(), &draft.speed, "", mouse_bindings::Slot::Speed, cx)),
                Some(text.into_any_element()),
            ),
            _ => (text, None),
        };
        let probe_buttons = cx.has_global::<smoke::mouse_binding::Probe>();
        let button = |id: &'static str, label| {
            div()
                .id(id)
                .relative()
                .when(probe_buttons, |d| d.child(smoke::mouse_binding::control_bounds(id.to_owned())))
                .cursor_pointer()
                .px(px(9.))
                .py(px(4.))
                .child(self.label(label))
        };
        let preferred_w = if titled { 404. } else if matches!(field.target, EditTarget::Form(_)) { 680. } else { 460. };
        let min_h = match &field.target {
            EditTarget::Title(_) => 210.,
            EditTarget::Form(_) => 540.,
            EditTarget::SessionDefaults(_) => 440.,
            EditTarget::Effects { .. } | EditTarget::Selection { .. } | EditTarget::Bell { .. } => 380.,
            EditTarget::ScrollSpeed => 320.,
        };
        let scale = if self.touch.enabled {
            chrome::fit_scale(window.viewport_size(), [preferred_w, min_h])
        } else {
            1.
        };
        chrome::backdrop()
            .occlude()
            .children(self.color_picker_popup(window, cx))
            .when(!matches!(&field.target, EditTarget::Form(form) if matches!(form.purpose, settings_form::Purpose::Appearance)), |d| d.bg(rgba(0x00000060)))
            .child(
                chrome::panel_scaled(scale)
                    .w(px(preferred_w * scale))
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .gap(px(10. * scale))
                    .child(chrome::title(self.label(match field.target {
                        EditTarget::Selection { .. } => "Selection Preferences",
                        EditTarget::SessionDefaults(_) => "Session Defaults",
                        EditTarget::Bell { .. } => "Terminal Bell",
                        EditTarget::Effects { .. } => "Effects",
                        EditTarget::Form(settings_form::Form { purpose: settings_form::Purpose::Appearance, .. }) => "Appearance",
                        EditTarget::Form(_) => "Fonts",
                        EditTarget::ScrollSpeed => "Input Settings",
                        EditTarget::Title(WorkspaceTarget::Session(_)) => "Rename Session",
                        EditTarget::Title(WorkspaceTarget::Tab(_)) => "Rename Tab",
                        EditTarget::Title(WorkspaceTarget::Pane(_)) => "Rename Pane",
                    })))
                    .when(!titled, |panel| panel.children(message_label.clone()))
                    // Keep the title, validation message and actions visible
                    // while the user scrolls a long settings form.
                    .child(div().id("editor-panel").min_h_0().overflow_y_scroll()
                    .elastic_y(&self.lists.get("editor-panel", false))
                    .child(crate::elastic::bar(self.lists.get("editor-panel", false)))
                    .flex().flex_col().gap(px(10. * scale))
                    .when(matches!(field.target, EditTarget::ScrollSpeed), |p| {
                        p.child(self.label("Applies to terminals in this window, including new panes."))
                            .child(self.label("Scroll speed (0 disables scrolling, 1 is normal)"))
                    })
                    .when_some(selection_bypass.take(), |panel, bypass| {
                        panel.child(self.label("Mouse reporting bypass modifiers (Ctrl, Shift, Alt, Meta)")).child(bypass)
                    })
                    .when_some(match field.target { EditTarget::Selection { default_boundaries, .. } => Some(default_boundaries), _ => None }, |panel, enabled| {
                        panel.child(chrome::check_row("use-default-word-boundaries", enabled, self.label("Use default word boundaries"))
                            .on_click(cx.listener(|ui, _, _, cx| {
                                if let Some(field) = &mut ui.editor
                                    && let EditTarget::Selection { ref mut default_boundaries, .. } = field.target {
                                    *default_boundaries = !*default_boundaries;
                                    field.message = None;
                                }
                                cx.notify();
                            })))
                            .child(self.label("Word boundary characters"))
                    })
                    .child(if let EditTarget::SessionDefaults(draft) = &field.target {
                        let mut fields = div().flex().flex_col().gap(px(8.));
                        // TerminalSessionDefaults: the scope first.
                        fields = fields.child(self.label("New local sessions only. Existing panes and remote hosts keep their settings."));
                        let mut modes = div().flex().flex_wrap().gap(px(4.));
                        for (mode, name) in [(None, "Shell integration: server default"), (Some(true), "Shell integration: enabled"), (Some(false), "Shell integration: disabled")] {
                            modes = modes.child(button(name, name)
                                .when(mode == draft.shell_integration, |b| b.rounded_sm().bg(rgb(0x485f84)))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    if let Some(field) = &mut ui.editor
                                        && let EditTarget::SessionDefaults(draft) = &mut field.target {
                                        draft.shell_integration = mode;
                                        field.message = None;
                                    }
                                    cx.notify();
                                })));
                        }
                        let mut tail = div().flex().flex_col().gap(px(8.)).child(modes);
                        if !cfg!(windows) {
                            tail = tail.child(chrome::check_row("session-login", draft.login, self.label("Login shell")).relative()
                                .when(probe_buttons, |d| d.child(smoke::mouse_binding::control_bounds("session-login".into())))
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    if let Some(field) = &mut ui.editor
                                        && let EditTarget::SessionDefaults(draft) = &mut field.target {
                                        draft.login = !draft.login;
                                        field.message = None;
                                    }
                                    cx.notify();
                                })));
                        }
                        let mut active = Some(text);
                        for key in SessionField::ORDER {
                            let mut label = self.label(key.label());
                            if matches!(key, SessionField::Scrollback | SessionField::KittyStorage | SessionField::KittyUpload) && draft.value(key, &field.text).is_empty() {
                                label.push_str(&format!(" · {}", self.label("Server default")));
                            }
                            fields = fields.child(label);
                            if key == draft.active {
                                fields = fields.child(active.take().unwrap());
                            } else {
                                fields = fields.child(div().id(("session-field", key as usize)).cursor_text()
                                    .h(px(if matches!(key, SessionField::Arguments | SessionField::Environment) { 85. } else { 28. })).p(px(5.))
                                    .bg(rgb(0x20242c)).overflow_hidden().child(draft.inactive[key as usize].clone())
                                    .on_click(cx.listener(move |ui, _, win, cx| {
                                        ui.switch_session_field(key, win, cx);
                                        cx.notify();
                                    })));
                            }
                        }
                        fields.child(self.label("Blank uses server defaults. Scrollback bytes are rounded to engine pages; 0 keeps no scrollback. Zero image storage rejects images. Existing panes keep their resolved limits."))
                            .child(tail)
                    } else if let EditTarget::Effects { groups, zoom_mode, depth_blur, trail, preset, active, inactive } = &field.target {
                        let mut modes = div().flex().flex_wrap().gap(px(4.));
                        for (label, mode) in effects::CursorTrailMode::MENU {
                            modes = modes.child(button(label, label)
                                .when(&mode == trail, |b| b.rounded_sm().bg(rgb(0x485f84)))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    if let Some(Editor { target: EditTarget::Effects { trail, .. }, message, .. }) = &mut ui.editor {
                                        *trail = mode.clone();
                                        *message = None;
                                    }
                                    cx.notify();
                                })));
                        }
                        let mut choices = div().flex().flex_wrap().gap(px(4.));
                        for (option, label) in [
                            (ParticlePreset::None, "None"), (ParticlePreset::Dots, "Dots"),
                            (ParticlePreset::Fireworks, "Fireworks"), (ParticlePreset::Flames, "Flames"),
                            (ParticlePreset::Glitter, "Glitter"), (ParticlePreset::Sparks, "Sparks"),
                        ] {
                            choices = choices.child(button(label, label)
                                .when(option == *preset, |b| b.rounded_sm().bg(rgb(0x485f84)))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    if let Some(Editor { target: EditTarget::Effects { preset, .. }, message, .. }) = &mut ui.editor {
                                        *preset = option;
                                        *message = None;
                                    }
                                    cx.notify();
                                })));
                        }
                        let mut zoom_choices = div().flex().gap(px(4.));
                        for (mode, label) in [(EffectZoomMode::Typing, "Typing zoom"), (EffectZoomMode::Adaptive, "Adaptive zoom")] {
                            zoom_choices = zoom_choices.child(button(label, label)
                                .when(mode == *zoom_mode, |b| b.rounded_sm().bg(rgb(0x485f84)))
                                .on_click(cx.listener(move |ui, _, win, cx| {
                                    if let Some(Editor { target: EditTarget::Effects { zoom_mode, active, depth_blur, .. }, message, .. }) = &mut ui.editor {
                                        *zoom_mode = mode;
                                        *message = None;
                                        if !active.editable(mode, *depth_blur) {
                                            ui.switch_effect_field(EffectField::Count, win, cx);
                                        }
                                    }
                                    cx.notify();
                                })));
                        }
                        let mut group_choices = div().flex().flex_wrap().gap(px(4.));
                        for (index, (key, label)) in ADAPTIVE_GROUPS.into_iter().enumerate() {
                            let control = button(key, label).flex().items_center().gap(px(8.)).child(chrome::check(groups.checked[index]));
                            group_choices = group_choices.child(if *zoom_mode == EffectZoomMode::Adaptive {
                                control.on_click(cx.listener(move |ui, _, _, cx| {
                                    ui.toggle_adaptive_group(index);
                                    cx.notify();
                                }))
                            } else { control.opacity(0.5) });
                        }
                        let blur = button("depth-of-field-blur", "Depth-of-field blur")
                            .flex().items_center().gap(px(8.)).child(chrome::check(*depth_blur))
                            .on_click(cx.listener(|ui, _, win, cx| {
                                if let Some(Editor { target: EditTarget::Effects { depth_blur, active, .. }, message, .. }) = &mut ui.editor {
                                    *depth_blur = !*depth_blur;
                                    *message = None;
                                    if !*depth_blur && *active == EffectField::BlurColor { ui.switch_effect_field(EffectField::Count, win, cx); }
                                }
                                cx.notify();
                            }));
                        let failed_effect = field
                            .message
                            .and_then(|msg| EffectField::ORDER.into_iter().find(|key| key.label() == msg));
                        // TerminalEffectsSettings' rows: trail and particles, their
                        // fields, the blur toggle and colour, zoom mode, its fields
                        // with the adaptive group after zoom-out, then camera timing.
                        let mut panel = div().flex().flex_col().gap(px(6.)).child(self.label("Cursor trail")).child(modes)
                            .child(self.label("Typing particles")).child(choices);
                        let (mut blur, mut zoom_choices, mut group_choices) = (Some(blur), Some(zoom_choices), Some(group_choices));
                        let mut input = Some(text);
                        for key in EffectField::ORDER {
                            if key == EffectField::BlurColor {
                                panel = panel.children(blur.take());
                            }
                            if key == EffectField::TypingIntensity {
                                panel = panel.child(self.label("Zoom mode")).children(zoom_choices.take());
                            }
                            if key == EffectField::CameraRise {
                                panel = panel.child(self.label("Adaptive zoom group")).children(group_choices.take());
                            }
                            let is_failed = failed_effect == Some(key);
                            panel = panel.child(
                                div()
                                    .when(is_failed, |d| d.text_color(rgb(0xed8796)))
                                    .child(self.label(key.label())),
                            );
                            let control = if !key.editable(*zoom_mode, *depth_blur) {
                                div().opacity(0.5).child(inactive[key as usize].clone()).into_any_element()
                            } else if key == *active {
                                input.take().unwrap().into_any_element()
                            } else {
                                div().id(("effect-field", key as usize)).bg(rgb(0x20242c)).p(px(5.)).min_h(px(28.)).cursor_text()
                                    .when(is_failed, |d| d.rounded(px(6.)).border_1().border_color(rgb(0xed8796)))
                                    .child(inactive[key as usize].clone()).on_click(cx.listener(move |ui, _, win, cx| {
                                        ui.switch_effect_field(key, win, cx);
                                        cx.notify();
                                    })).into_any_element()
                            };
                            // TerminalEffectsSettings: colours are ColorPickerButtons; blur has no alpha.
                            let picker = key.is_color().then(|| {
                                let value = if key == *active { field.text.as_str() } else { inactive[key as usize].as_str() };
                                color_picker::button(("effect-color", key as usize), value)
                                    .when(!key.editable(*zoom_mode, *depth_blur), |b| b.opacity(0.5))
                                    .when(key.editable(*zoom_mode, *depth_blur), |b| b.on_click(cx.listener(move |ui, e: &ClickEvent, win, cx| {
                                        ui.open_color_picker(color_picker::Target::Effect(key), key != EffectField::BlurColor, e.position(), win, cx);
                                        cx.notify();
                                    })))
                            });
                            panel = panel.child(div().flex().gap(px(6.)).items_center().children(picker).child(div().flex_1().min_w_0().child(control)));
                            if is_failed
                                && let Some(err) = &message_label
                            {
                                panel = panel.child(div().text_size(px(12.)).text_color(rgb(0xed8796)).child(err.clone()));
                            }
                        }
                        panel
                    } else if let EditTarget::Form(form) = &field.target {
                        self.form_panel(form, text, cx)
                    } else if let EditTarget::Bell { editing_color, audible, other } = &field.target {
                        let inactive = div().id("bell-inactive-field").bg(rgb(0x20242c)).p(px(5.)).cursor_text()
                            .child(other.clone()).on_click(cx.listener(|ui, _, win, cx| { ui.switch_pair_field(win, cx); cx.notify(); })).into_any_element();
                        let (duration, color) = if *editing_color { (inactive, text.into_any_element()) } else { (text.into_any_element(), inactive) };
                        // TerminalBellSettings: the colour is a ColorPickerButton.
                        let shown = if *editing_color { field.text.as_str() } else { other.as_str() };
                        let picker = color_picker::button("bell-color", shown).on_click(cx.listener(|ui, e: &ClickEvent, win, cx| {
                            ui.open_color_picker(color_picker::Target::Bell, true, e.position(), win, cx);
                            cx.notify();
                        }));
                        div().flex().flex_col().gap(px(6.))
                            .child(self.label("Visual bell duration (ms)")).child(duration)
                            .child(format!("{} (#RRGGBBAA)", self.label("Visual bell color")))
                            .child(div().flex().gap(px(6.)).items_center().child(picker).child(div().flex_1().min_w_0().child(color)))
                            .child(chrome::check_row("audible-bell", *audible, self.label("Audible bell"))
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    if let Some(Editor { target: EditTarget::Bell { audible, .. }, .. }) = &mut ui.editor {
                                        *audible = !*audible;
                                    }
                                    cx.notify();
                                })))
                    } else { text })
                    .when_some(match field.target { EditTarget::Selection { policy, .. } => Some(policy), _ => None }, |panel, current| {
                        let mut choices = div().flex().gap(px(4.));
                        for &(policy, name) in selection::POLICIES {
                            choices = choices.child(button(name, name)
                                .when(policy == current, |b| b.rounded_sm().bg(rgb(0x485f84)))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    if let Some(field) = &mut ui.editor
                                        && let EditTarget::Selection { policy: ref mut current, .. } = field.target {
                                        *current = policy;
                                        field.message = None;
                                    }
                                    cx.notify();
                                })));
                        }
                        panel.child(self.label("Copy when selection ends")).child(choices).child(self.label(
                            "Double click selects a word; triple click selects a line.\nAlt-drag selects a rectangle. Applies to this window.",
                        ))
                    })
                    .when_some(field.bindings.as_ref(), |panel, draft| panel.child(self.binding_rows(draft, binding_text.take(), cx)).child(self.label(
                        "Actions include search, copy, paste, ignore, scroll_up, scroll_down, send_text:your text and activate_key_table:name.",
                    )))
                    .when(titled, |panel| panel.children(message_label.clone())))
                    .child(
                        chrome::actions().flex_shrink_0()
                            .when(titled, |row| row.pt(px(16. * scale)))
                            .children({
                                let probe = |b: Stateful<Div>, id: &'static str| {
                                    b.relative().when(probe_buttons, |d| d.child(smoke::mouse_binding::control_bounds(id.to_owned())))
                                };
                                let cancel = probe(chrome::button_scaled("cancel-rename", self.label("Cancel"), true, false, scale), "cancel-rename").on_click(cx.listener(
                                    |ui, _, _, cx| {
                                        ui.dismiss_editor();
                                        cx.notify();
                                    },
                                ));
                                // A Fonts request in flight disables Apply, as Godot's OK button.
                                let waiting = matches!(&field.target, EditTarget::Form(settings_form::Form { purpose: settings_form::Purpose::Fonts { pending: Some(_), .. }, .. }));
                                let submit = probe(chrome::button_scaled("submit-editor", self.label(if titled { "Rename" } else { "Apply" }), !waiting, false, scale), "submit-editor").on_click(cx.listener(
                                    |ui, _, win, cx| {
                                        let r = ui.submit_editor(win, cx);
                                        ui.result(r, cx);
                                        cx.notify();
                                    },
                                ));
                                [cancel, submit]
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod selection_preferences_tests {
    use super::{EditTarget, Editor};

    #[test]
    fn default_word_boundaries_make_the_field_read_only() {
        let mut editor = Editor {
            world: crate::framing::World::default(),
            target: EditTarget::Selection { policy: crate::selection::POLICIES[0].0, default_boundaries: true, editing_bypass: false, other: String::new() },
            bindings: None,
            message: None,
            text: String::new(),
            renaming: None,
            row: None,
            anchor: 0,
            caret: 0,
            color: None,
        };
        editor.insert("x");
        assert_eq!(editor.text, "");
        if let EditTarget::Selection { ref mut default_boundaries, .. } = editor.target {
            *default_boundaries = false;
        }
        editor.insert("x");
        assert_eq!(editor.text, "x");
    }
}

#[cfg(test)]
mod session_defaults_tests {
    use super::{
        LocalSessionDefaults, apply_local_spawn_defaults, local_session_defaults,
        set_local_session_defaults,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn protected_variables_are_named_like_godot() {
        assert_eq!(super::parse_environment("A=1\nGRAFFITTY_X=2"), Err(super::PROTECTED_ENVIRONMENT));
        assert_eq!(super::protected_name("A=1\nGRAFFITTY_X=2"), Some("GRAFFITTY_X"));
        assert!(super::SessionField::ORDER[3] == super::SessionField::Environment);
    }

    #[test]
    fn local_defaults_apply_to_local_spawns_only() {
        let dir = std::env::temp_dir();
        let mut environment = BTreeMap::new();
        environment.insert("AUDIT_PROFILE".into(), "shared".into());
        let defaults = LocalSessionDefaults {
            shell: Some("/bin/zsh".into()),
            initial_directory: Some(dir.to_string_lossy().into_owned()),
            shell_integration: Some(true),
            login: Some(true),
            args: vec!["-l".into()],
            scrollback_bytes: Some(65536),
            kitty_image_storage_mb: Some(64),
            kitty_image_transmission_mib: Some(8),
            environment,
        };

        let mut local = json!({"type": "create", "kind": "tab", "session": null});
        apply_local_spawn_defaults(&defaults, false, &mut local);
        assert_eq!(local["spawn"]["shell"], "/bin/zsh");
        assert_eq!(local["spawn"]["cwd"], dir.to_string_lossy().as_ref());
        assert_eq!(local["spawn"]["login"], true);
        assert_eq!(local["spawn"]["shell_integration"], true);
        assert_eq!(local["spawn"]["args"], json!(["-l"]));
        assert_eq!(local["spawn"]["scrollback_bytes"], 65536);
        assert_eq!(local["spawn"]["kitty_image_storage_mb"], 64);
        assert_eq!(local["spawn"]["kitty_image_transmission_mib"], 8);
        assert_eq!(local["spawn"]["env"]["AUDIT_PROFILE"], "shared");

        let mut remote = json!({"type": "create", "kind": "tab", "session": null});
        apply_local_spawn_defaults(&defaults, true, &mut remote);
        assert!(remote.get("spawn").is_none());

        let saved = local_session_defaults();
        set_local_session_defaults(defaults.clone());
        assert_eq!(local_session_defaults(), defaults);
        set_local_session_defaults(saved);
    }

    #[test]
    fn source_session_omits_cwd_and_preserves_split_direction_on_local_and_remote() {
        let dir = std::env::temp_dir();
        let defaults = LocalSessionDefaults {
            shell: Some("/bin/zsh".into()),
            initial_directory: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };

        for is_remote in [false, true] {
            for axis in ["h", "v"] {
                for before in [false, true] {
                    let mut req = json!({
                        "type": "create",
                        "kind": "pane",
                        "session": 7,
                        "axis": axis,
                        "before": before,
                    });
                    apply_local_spawn_defaults(&defaults, is_remote, &mut req);
                    assert_eq!(req["kind"], "pane");
                    assert_eq!(req["session"], 7);
                    assert_eq!(req["axis"], axis);
                    assert_eq!(req["before"], before);
                    assert!(
                        req["spawn"]["cwd"].is_null(),
                        "owner resolves source shell cwd (remote={is_remote}, axis={axis}, before={before})"
                    );
                    if is_remote {
                        assert!(req.get("spawn").is_none(), "remote pane create never injects local spawn");
                    } else {
                        assert_eq!(req["spawn"]["shell"], "/bin/zsh");
                    }
                }
            }

            let mut tab_from_source = json!({"type": "create", "kind": "tab", "session": 7});
            apply_local_spawn_defaults(&defaults, is_remote, &mut tab_from_source);
            assert_eq!(tab_from_source["session"], 7);
            assert!(
                tab_from_source["spawn"]["cwd"].is_null(),
                "tab inheriting source pane must omit spawn.cwd (remote={is_remote})"
            );
            if is_remote {
                assert!(tab_from_source.get("spawn").is_none());
            }

            let mut empty_tab = json!({"type": "create", "kind": "tab", "session": null});
            apply_local_spawn_defaults(&defaults, is_remote, &mut empty_tab);
            if is_remote {
                assert!(empty_tab.get("spawn").is_none(), "empty remote tab never leaks client directory");
            } else {
                assert_eq!(empty_tab["spawn"]["cwd"], dir.to_string_lossy().as_ref());
            }
        }

        let mut explicit_cwd = json!({"type": "create", "kind": "tab", "session": null, "spawn": {"cwd": "/custom"}});
        apply_local_spawn_defaults(&defaults, false, &mut explicit_cwd);
        assert_eq!(explicit_cwd["spawn"]["cwd"], "/custom");

        let mut focus = json!({"type": "focus", "session": 7});
        apply_local_spawn_defaults(&defaults, false, &mut focus);
        assert!(focus.get("spawn").is_none());
    }
}

#[cfg(test)]
mod effects_error_tests {
    use super::EffectField;

    #[test]
    fn effect_errors_use_godot_wording() {
        let tr = |s: &str| s.to_owned();
        assert_eq!(EffectField::CameraRise.error("x", "0.1", tr), "Enter a finite number for Camera rise (seconds).");
        assert_eq!(EffectField::Count.error("2.5", "0.1", tr), "Particle count and delay must be whole numbers.");
        assert_eq!(EffectField::Delay.error("1.5", "0.1", tr), "Particle count and delay must be whole numbers.");
        assert_eq!(EffectField::TypingIntensity.error("3", "0.1", tr), "Typing camera intensity (0–1) must be between 0 and 1.");
        assert_eq!(EffectField::CameraHold.error("61", "0.1", tr), "Camera hold (seconds) must be between 0 and 60.");
        assert!(EffectField::SlowDecay.error("0.2", "0.5", tr).ends_with("between 0.5 and 60."));
        assert!(EffectField::CoreWidth.error("0", "0.1", tr).ends_with("between 0.001 and 100."));
        assert!(EffectField::Jaggedness.error("-1", "0.1", tr).ends_with("between 0 and 1."));
        assert_eq!(
            EffectField::SmearColor.error("zz", "0.1", tr),
            "Smear color must be a #RRGGBB or #RRGGBBAA hex color."
        );
        assert_eq!(
            EffectField::SmearColor.error("123", "0.1", tr),
            "Smear color must be a #RRGGBB or #RRGGBBAA hex color."
        );
        assert_eq!(
            EffectField::BlurColor.error("#11223344", "0.1", tr),
            "Blur color must be a #RRGGBB hex color."
        );
    }

    #[test]
    fn blur_color_field_disables_when_depth_blur_off_and_formats_explicit_rgb_hex() {
        use super::{EffectZoomMode, blur_color_text};
        use graffitty_client_config::config::Color;

        assert!(EffectField::BlurColor.is_color());
        for mode in [EffectZoomMode::Adaptive, EffectZoomMode::Typing] {
            assert!(!EffectField::BlurColor.editable(mode, false));
            assert!(EffectField::BlurColor.editable(mode, true));
            let disabled_order: Vec<_> = EffectField::ORDER
                .into_iter()
                .filter(|field| field.editable(mode, false))
                .collect();
            let enabled_order: Vec<_> = EffectField::ORDER
                .into_iter()
                .filter(|field| field.editable(mode, true))
                .collect();
            assert!(!disabled_order.contains(&EffectField::BlurColor));
            assert!(enabled_order.contains(&EffectField::BlurColor));
        }

        let tint: Color = serde_json::from_value(serde_json::json!("#6684c7")).unwrap();
        let with_alpha: Color = serde_json::from_value(serde_json::json!("#ff7f5080")).unwrap();
        let short_hex: Color = serde_json::from_value(serde_json::json!("#68c")).unwrap();
        assert_eq!(blur_color_text(Some(&tint)), "#6684c7");
        assert_eq!(blur_color_text(Some(&with_alpha)), "#ff7f50");
        assert_eq!(blur_color_text(Some(&short_hex)), "#6688cc");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorControlKey {
    None,
    Ignore,
    CloseColorPicker,
    CommitPreedit,
    CancelPreedit,
    Dismiss,
    Submit,
}

fn editor_control_key(
    k: &Keystroke,
    action: input::KeyAction,
    color_picker_open: bool,
    composing: bool,
    multiline: bool,
    primary: bool,
) -> EditorControlKey {
    if action == input::KeyAction::Release {
        return EditorControlKey::Ignore;
    }
    let press = action == input::KeyAction::Press;
    if color_picker_open {
        return if press && k.key == "escape" {
            EditorControlKey::CloseColorPicker
        } else {
            EditorControlKey::Ignore
        };
    }
    if composing {
        match k.key.as_str() {
            "enter" => {
                return if press {
                    EditorControlKey::CommitPreedit
                } else {
                    EditorControlKey::Ignore
                };
            }
            "escape" => {
                return if press {
                    EditorControlKey::CancelPreedit
                } else {
                    EditorControlKey::Ignore
                };
            }
            _ => {}
        }
    }
    match k.key.as_str() {
        "escape" => {
            if press {
                EditorControlKey::Dismiss
            } else {
                EditorControlKey::Ignore
            }
        }
        "enter" if !multiline || primary => {
            if press {
                EditorControlKey::Submit
            } else {
                EditorControlKey::Ignore
            }
        }
        _ => EditorControlKey::None,
    }
}

/// A title-menu row's command: a bound action or a subtab slot.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum MenuChoice {
    Do(graffitty_client_config::bindings::Action),
    Slot(usize),
}

#[cfg(test)]
mod editor_key_guard_tests {
    use super::{EditTarget, Editor, EditorControlKey, WorkspaceTarget, editor_control_key, settings_form};
    use gpui::Keystroke;
    use graffitty_client_core::input::KeyAction;
    use serde_json::json;

    fn editor_with(target: EditTarget, renaming: Option<u64>) -> Editor {
        Editor {
            target,
            world: crate::framing::World::default(),
            bindings: None,
            message: None,
            text: String::new(),
            renaming,
            row: None,
            anchor: 0,
            caret: 0,
            color: None,
        }
    }

    #[test]
    fn nested_close_and_submit_ignore_repeats_while_multiline_newlines_pass() {
        let esc = Keystroke::parse("escape").unwrap();
        let enter = Keystroke::parse("enter").unwrap();
        let bs = Keystroke::parse("backspace").unwrap();

        // Color picker open: Escape Press closes it, trailing Repeat never dismisses parent.
        assert_eq!(editor_control_key(&esc, KeyAction::Press, true, false, false, false), EditorControlKey::CloseColorPicker);
        assert_eq!(editor_control_key(&esc, KeyAction::Repeat, false, false, false, false), EditorControlKey::Ignore);
        assert_eq!(editor_control_key(&enter, KeyAction::Press, true, false, false, false), EditorControlKey::Ignore);

        // IME composition active: Escape/Enter Press ends preedit; trailing Repeat never dismisses/submits.
        assert_eq!(editor_control_key(&esc, KeyAction::Press, false, true, false, false), EditorControlKey::CancelPreedit);
        assert_eq!(editor_control_key(&enter, KeyAction::Press, false, true, false, false), EditorControlKey::CommitPreedit);
        assert_eq!(editor_control_key(&enter, KeyAction::Repeat, false, false, false, false), EditorControlKey::Ignore);

        // Fresh Press dismisses or submits; multiline plain Enter still edits, primary+Enter submits once.
        assert_eq!(editor_control_key(&esc, KeyAction::Press, false, false, false, false), EditorControlKey::Dismiss);
        assert_eq!(editor_control_key(&enter, KeyAction::Press, false, false, false, false), EditorControlKey::Submit);
        assert_eq!(editor_control_key(&enter, KeyAction::Press, false, false, true, false), EditorControlKey::None);
        assert_eq!(editor_control_key(&enter, KeyAction::Repeat, false, false, true, false), EditorControlKey::None);
        assert_eq!(editor_control_key(&enter, KeyAction::Press, false, false, true, true), EditorControlKey::Submit);
        assert_eq!(editor_control_key(&enter, KeyAction::Repeat, false, false, true, true), EditorControlKey::Ignore);
        assert_eq!(editor_control_key(&bs, KeyAction::Repeat, false, false, false, false), EditorControlKey::None);
        assert_eq!(editor_control_key(&bs, KeyAction::Release, false, false, false, false), EditorControlKey::Ignore);
    }

    #[test]
    fn closing_async_detects_pending_session_rename_and_fonts_submit() {
        let rename_idle = editor_with(EditTarget::Title(WorkspaceTarget::Session(1)), None);
        let rename_pending = editor_with(EditTarget::Title(WorkspaceTarget::Session(1)), Some(42));
        assert!(!rename_idle.closing_async());
        assert!(rename_pending.closing_async());

        let fonts_idle = editor_with(
            EditTarget::Form(settings_form::Form {
                purpose: settings_form::Purpose::Fonts { draft: json!({}), pending: None },
                rows: vec![],
                active: 0,
                status: None,
            }),
            None,
        );
        let fonts_pending = editor_with(
            EditTarget::Form(settings_form::Form {
                purpose: settings_form::Purpose::Fonts { draft: json!({}), pending: Some(99) },
                rows: vec![],
                active: 0,
                status: None,
            }),
            None,
        );
        let appearance = editor_with(
            EditTarget::Form(settings_form::Form {
                purpose: settings_form::Purpose::Appearance,
                rows: vec![],
                active: 0,
                status: None,
            }),
            None,
        );
        assert!(!fonts_idle.closing_async());
        assert!(fonts_pending.closing_async());
        assert!(!appearance.closing_async());
    }
}
