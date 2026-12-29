//! Remote Access Settings: sharing on/off, the listen address and port,
//! temporary or manual password (length, show/copy/regenerate; new
//! password and confirmation), and Telegram two-factor authentication.
//!
//! The local server owns the listener and authentication: `auth_settings`
//! reads them, `auth_reload` applies them. The password verifier is built
//! here, so only it reaches the server (`auth`).
use super::*;
use crate::text_box::{self, Limits, TextBox, TextHost};
use crate::servers::{Status, line_edit, line_hit};
use graffitty_client_core::transport::auth;
use std::{cell::Cell, rc::Rc};

/// RemoteAccessSettings' temporary password lengths.
const LENGTHS: [usize; 3] = [6, 8, 10];
/// The Telegram credential name Graffitty starts with.
const DEFAULT_PROFILE: &str = "graffitty-2fa";

#[derive(Default)]
pub(super) struct Dialog {
    pub(super) window: Option<WindowHandle<Settings>>,
    requests: Vec<(u64, WindowHandle<Settings>, Request)>,
}

#[derive(Clone, Copy)]
enum Request {
    Load,
    Save,
    Regenerate,
}

/// The dialog's text fields, in Tab order.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Input {
    Ip,
    Port,
    Password,
    Confirm,
    Profile,
    Token,
    Chat,
}

const INPUTS: [Input; 7] = [Input::Ip, Input::Port, Input::Password, Input::Confirm, Input::Profile, Input::Token, Input::Chat];

pub(super) struct Settings {
    owner: WeakEntity<Desktop>,
    focus: FocusHandle,
    /// The server's settings arrived; until then nothing can be saved.
    ready: bool,
    busy: bool,
    enter_held: bool,
    status: Option<Status>,
    auth_path: std::path::PathBuf,
    /// The listener the server has now: turning sharing off keeps it.
    listening: (String, u16),
    sharing: bool,
    fields: [TextBox; 7],
    scrolls: [Rc<Cell<f32>>; 7],
    bounds: [Rc<Cell<Bounds<Pixels>>>; 7],
    focused: Option<Input>,
    /// "Manual password only" chosen.
    manual: bool,
    /// A manual password is configured.
    permanent: bool,
    length: usize,
    /// The running temporary password; empty while sharing is off.
    temporary: String,
    /// SecretInput's eye: (password, confirm, token, temporary).
    revealed: [bool; 4],
    telegram: bool,
    loaded_profile: String,
    saved_token: bool,
    telegram_status: String,
}

impl Desktop {
    pub(super) fn show_remote_settings(&mut self, cx: &mut Context<Self>) -> Result<()> {
        if let Some(handle) = self.remote_access.window
            && let Ok(reload) = handle.update(cx, |view, window, cx| {
                window.activate_window();
                let reload = !view.ready && !view.busy;
                if reload {
                    view.busy = true;
                    view.status = None;
                    cx.notify();
                }
                reload
            })
        {
            return if reload { self.load_remote_settings(handle, cx) } else { Ok(()) };
        }
        let title = self.label("Remote Access Settings");
        let owner = cx.weak_entity();
        let bounds = Bounds::centered(None, size(px(560.), px(640.)), cx);
        let handle = cx.open_window(
            WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some(crate::DESKTOP_APP_ID.into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(420.), px(320.))),
                titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    crate::dock::keep_dialog_size(window);
                    Settings::new(owner, focus)
                })
            },
        )?;
        self.remote_access.window = Some(handle);
        self.load_remote_settings(handle, cx)
    }

    fn load_remote_settings(&mut self, handle: WindowHandle<Settings>, cx: &mut Context<Self>) -> Result<()> {
        // RemoteAccessControl.bind: only the local session owner shares.
        let ticket = if self.connection.client.is_remote() {
            Err(anyhow::anyhow!("Remote access settings require a local session owner"))
        } else {
            self.connection.client.request_async(json!({"type":"auth_settings"}))
        };
        match ticket {
            Ok(ticket) => self.remote_access.requests.push((ticket, handle, Request::Load)),
            Err(error) => handle.update(cx, |view, _, cx| view.fail(error.to_string().into(), cx))?,
        }
        Ok(())
    }

    pub(super) fn cancel_remote_settings(&mut self, cx: &mut Context<Self>) {
        self.remote_access.requests.clear();
        if let Some(handle) = self.remote_access.window {
            let _ = handle.update(cx, |view, _, cx| {
                *view = Settings::new(view.owner.clone(), view.focus.clone());
                view.fail("Session connection closed".into(), cx);
            });
        }
    }

    pub(super) fn poll_remote_settings(&mut self, cx: &mut Context<Self>) {
        let mut done = Vec::new();
        self.remote_access.requests.retain(|&(ticket, handle, request)| match self.connection.client.take_reply(ticket) {
            Some(reply) => {
                done.push((handle, request, reply));
                false
            }
            None => true,
        });
        for (handle, request, reply) in done {
            let track_enter = handle
                .update(cx, |view, window, cx| {
                    view.busy = false;
                    let mut track_enter = false;
                    match (request, reply) {
                        (Request::Load, Ok(reply)) => view.install(&reply["result"], cx),
                        (Request::Save, Ok(_)) => {
                            track_enter = view.enter_held;
                            window.remove_window();
                        }
                        (Request::Regenerate, Ok(reply)) => {
                            view.temporary = reply["result"]["remote"]["token"].as_str().unwrap_or_default().to_owned();
                            view.status = Some("Temporary password regenerated".into());
                        }
                        (Request::Regenerate, Err(error)) => {
                            view.temporary.clear();
                            view.status = Some(Status::with("Could not update remote access: %s", [error.to_string()]));
                        }
                        (_, Err(error)) => view.status = Some(error.to_string().into()),
                    }
                    cx.notify();
                    track_enter
                })
                .unwrap_or(false);
            track_settings_close_enter(&mut self.held, track_enter);
        }
    }
}

impl Settings {
    fn new(owner: WeakEntity<Desktop>, focus: FocusHandle) -> Self {
        let mut fields: [TextBox; 7] = Default::default();
        fields[Input::Profile as usize] = TextBox::new(DEFAULT_PROFILE.into());
        // SpinBox: digits only, up to 65535.
        fields[Input::Port as usize] = TextBox::limited(Limits { characters: Some(5), digits: true, lines: false });
        Self {
            owner,
            focus,
            ready: false,
            busy: true,
            enter_held: false,
            status: None,
            auth_path: Default::default(),
            listening: (String::new(), 0),
            sharing: false,
            fields,
            scrolls: Default::default(),
            bounds: Default::default(),
            focused: None,
            manual: false,
            permanent: false,
            length: 6,
            temporary: String::new(),
            revealed: [false; 4],
            telegram: false,
            loaded_profile: String::new(),
            saved_token: false,
            telegram_status: String::new(),
        }
    }

    fn fail(&mut self, status: Status, cx: &mut Context<Self>) {
        self.busy = false;
        self.status = Some(status);
        cx.notify();
    }

    fn label(&self, source: &str, cx: &App) -> String {
        let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
        graffitty_client_core::localization::text(locale, source).into_owned()
    }

    fn text(&self, input: Input) -> &str {
        &self.fields[input as usize].text
    }

    /// The `auth_settings` reply (RemoteAccessControl._install_settings and
    /// the dialog's own settings).
    fn install(&mut self, settings: &Value, cx: &mut Context<Self>) {
        let (Some(path), Some(address), Some(port)) =
            (settings["auth_path"].as_str(), settings["bind_address"].as_str(), settings["port"].as_u64())
        else {
            self.status = Some("Invalid remote access settings".into());
            return;
        };
        self.auth_path = path.into();
        self.listening = (address.to_owned(), u16::try_from(port).unwrap_or(0));
        self.sharing = settings["remote"].is_object();
        self.temporary = settings["remote"]["token"].as_str().unwrap_or_default().to_owned();
        self.fields[Input::Ip as usize].set(address.to_owned());
        self.fields[Input::Port as usize].set(port.to_string());
        self.permanent = settings["manual"] == true;
        self.manual = self.permanent;
        self.length = settings["temporary_password_length"].as_u64().map_or(6, |n| n as usize);
        if let Some(profile) = settings["telegram_credential"].as_str() {
            self.telegram = true;
            self.fields[Input::Profile as usize].set(profile.to_owned());
        }
        self.fields[Input::Chat as usize].set(settings["chat_id"].as_str().unwrap_or_default().to_owned());
        self.ready = true;
        if self.telegram {
            self.load_telegram();
        }
        cx.notify();
    }

    /// RemoteAccessSettings._load_telegram_settings: the bot saved under
    /// the credential name, once per name.
    fn load_telegram(&mut self) {
        let profile = self.text(Input::Profile).trim().to_owned();
        if !self.telegram || profile.is_empty() || profile == self.loaded_profile {
            return;
        }
        self.revealed[2] = false;
        self.loaded_profile = profile.clone();
        self.fields[Input::Token as usize].set(String::new());
        match auth::telegram::saved(&profile) {
            Ok(saved) => {
                self.saved_token = saved.is_some();
                if let Some(credentials) = saved {
                    self.fields[Input::Chat as usize].set(credentials.chat);
                }
                self.telegram_status = if self.saved_token { "Bot credentials saved".into() } else { String::new() };
            }
            Err(error) => {
                self.saved_token = false;
                self.telegram_status = error;
            }
        }
    }

    /// Which fields take typing now (RemoteAccessSettings._set_options_enabled
    /// and the mode's visible fields).
    fn editable(&self, input: Input) -> bool {
        self.ready
            && self.sharing
            && match input {
                Input::Ip | Input::Port => true,
                Input::Password | Input::Confirm => self.manual,
                Input::Profile | Input::Token | Input::Chat => self.telegram,
            }
    }

    /// Whether a password shows as bullets.
    fn hidden(&self, input: Input) -> bool {
        let slot = match input { Input::Password => 0, Input::Confirm => 1, Input::Token => 2, _ => return false };
        !self.revealed[slot]
    }

    fn set_focus(&mut self, input: Option<Input>) {
        if self.focused != input
            && let Some(prev) = self.focused
        {
            self.fields[prev as usize].marked = None;
        }
        if self.focused == Some(Input::Profile) && input != Some(Input::Profile) {
            // The credential name was left: its saved bot loads.
            self.load_telegram();
        }
        self.focused = input;
    }

    fn cycle_focus(&mut self, back: bool) {
        let open: Vec<Input> = INPUTS.into_iter().filter(|input| self.editable(*input)).collect();
        if open.is_empty() {
            return;
        }
        let at = self.focused.and_then(|f| open.iter().position(|i| *i == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => open.len() - 1,
            (Some(at), false) => (at + 1) % open.len(),
            (Some(at), true) => (at + open.len() - 1) % open.len(),
        };
        self.set_focus(Some(open[next]));
    }


    /// RemoteAccessSettings._save.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.ready {
            return;
        }
        self.set_focus(None);
        let request = if self.sharing {
            match self.staged_settings(auth::telegram::save) {
                Ok(request) => request,
                Err(status) => return self.fail(status, cx),
            }
        } else {
            // Turning sharing off keeps the saved listener and credentials.
            let (address, port) = &self.listening;
            json!({"type":"auth_reload", "rotate": false, "remote": {"enabled": false, "bind_address": address, "port": port}})
        };
        self.send(request, Request::Save, cx);
    }

    /// The listener and the authentication the owner commits together, so
    /// a rejected address keeps the previous password.
    fn staged_settings(
        &mut self,
        save_credential: impl FnOnce(&str, &str, &str) -> auth::Result<()>,
    ) -> std::result::Result<Value, Status> {
        let remote = listener(self.text(Input::Ip), self.text(Input::Port)).map_err(Status::from)?;
        let password = self.text(Input::Password).to_owned();
        let profile = self.text(Input::Profile).trim().to_owned();
        let chat = self.text(Input::Chat).trim().to_owned();
        let form = Form { manual: self.manual, permanent: self.permanent, password: &password, confirm: self.text(Input::Confirm), telegram: self.telegram, profile: &profile };
        form.check().map_err(Status::from)?;
        let token = self.text(Input::Token).trim().to_owned();
        let mut config = auth::Config::load(&self.auth_path).map_err(Status::from)?;
        config.temporary_password_length = self.length;
        if !self.manual {
            config.password = None;
        } else if !password.is_empty() {
            config.set_password(&password).map_err(Status::from)?;
        }
        if self.telegram && !chat.is_empty() && chat.parse::<i64>().is_err() {
            return Err("Enter a numeric Telegram chat ID".into());
        }
        if self.telegram && !auth::valid_credential_name(&profile) {
            return Err("Invalid Telegram credential name".into());
        }
        config.telegram_credential = self.telegram.then(|| profile.clone());
        config.telegram_chat_id = (self.telegram && !chat.is_empty()).then(|| chat.clone());
        config.validate().map_err(Status::from)?;
        let auth = serde_json::to_value(&config).map_err(|error| Status::from(error.to_string()))?;
        if self.telegram && (!token.is_empty() || (self.saved_token && !chat.is_empty())) {
            save_credential(&profile, &token, &chat).map_err(Status::from)?;
            self.saved_token = true;
            self.fields[Input::Token as usize].set(String::new());
        }
        Ok(json!({"type":"auth_reload", "rotate": false, "remote": remote, "auth": auth}))
    }

    /// RemoteAccessSettings._regenerate_temporary: a new temporary password
    /// of the chosen length; remote clients sign in again.
    fn regenerate(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.ready {
            return;
        }
        self.revealed[3] = false;
        let config = auth::Config::load(&self.auth_path).and_then(|mut config| {
            config.temporary_password_length = self.length;
            config.validate()?;
            serde_json::to_value(&config).map_err(|error| error.to_string())
        });
        match config {
            Ok(auth) => self.send(json!({"type":"auth_reload", "rotate": true, "auth": auth}), Request::Regenerate, cx),
            Err(error) => self.fail(error.into(), cx),
        }
    }

    fn send(&mut self, request: Value, kind: Request, cx: &mut Context<Self>) {
        let Some(handle) = self.owner.upgrade().and_then(|owner| owner.read(cx).remote_access.window) else { return };
        let sent = self.owner.update(cx, |ui, _| -> Result<()> {
            let ticket = ui.connection.client.request_async(request)?;
            ui.remote_access.requests.push((ticket, handle, kind));
            Ok(())
        });
        match sent.and_then(|sent| sent) {
            Ok(()) => {
                self.busy = true;
                self.status = None;
                cx.notify();
            }
            Err(error) => self.fail(error.to_string().into(), cx),
        }
    }

    fn record_owner_close_key(&self, key: &str, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade() {
            owner.update(cx, |ui, _| {
                crate::palette::track_palette_close_key(&mut ui.held, key, false);
            });
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if self.focused.is_some_and(|input| self.fields[input as usize].close_menu()) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        match settings_key_op(&k.key, event.is_held) {
            SettingsKeyOp::IgnoreRepeat => {
                cx.stop_propagation();
                return;
            }
            SettingsKeyOp::Close => {
                self.record_owner_close_key(&k.key, cx);
                cx.stop_propagation();
                window.remove_window();
                return;
            }
            SettingsKeyOp::Save => {
                let was_busy = self.busy;
                self.save(cx);
                settings_enter_held_on_save(&mut self.enter_held, self.ready, was_busy, self.busy);
            }
            SettingsKeyOp::CycleFocus => self.cycle_focus(k.modifiers.shift),
            SettingsKeyOp::Edit => {
                let Some(input) = self.focused.filter(|input| self.editable(*input)) else { return };
                let secret = self.hidden(input);
                self.fields[input as usize].key(k, secret, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SettingsKeyOp {
    Close,
    Save,
    IgnoreRepeat,
    CycleFocus,
    Edit,
}

fn settings_key_op(key: &str, is_held: bool) -> SettingsKeyOp {
    match key {
        "escape" if is_held => SettingsKeyOp::IgnoreRepeat,
        "escape" => SettingsKeyOp::Close,
        "enter" if is_held => SettingsKeyOp::IgnoreRepeat,
        "enter" => SettingsKeyOp::Save,
        "tab" => SettingsKeyOp::CycleFocus,
        _ => SettingsKeyOp::Edit,
    }
}

fn settings_enter_held_on_save(enter_held: &mut bool, ready: bool, was_busy: bool, now_busy: bool) {
    if ready && !was_busy && now_busy {
        *enter_held = true;
    }
}

fn settings_enter_held_on_key_up(enter_held: &mut bool, key: &str) {
    if key == "enter" {
        *enter_held = false;
    }
}

fn track_settings_close_enter(held: &mut std::collections::HashSet<String>, enter_held: bool) -> bool {
    enter_held && crate::palette::track_palette_close_key(held, "enter", false)
}

/// The `remote` listener the form asks for, or why it can't.
fn listener(ip: &str, port: &str) -> std::result::Result<Value, &'static str> {
    let ip = ip.trim();
    if ip.parse::<std::net::IpAddr>().is_err() {
        return Err("Enter a valid IPv4 or IPv6 address");
    }
    // SpinBox 1..65535: an out-of-range port clamps.
    let port = port.parse::<u32>().unwrap_or(1).clamp(1, 65535);
    Ok(json!({"enabled": true, "bind_address": ip, "port": port}))
}

/// The choices RemoteAccessSettings._save checks before anything is saved.
struct Form<'a> {
    manual: bool,
    permanent: bool,
    password: &'a str,
    confirm: &'a str,
    telegram: bool,
    profile: &'a str,
}

impl Form<'_> {
    fn check(&self) -> std::result::Result<(), &'static str> {
        if self.manual && !self.permanent && self.password.is_empty() {
            return Err("Set a manual password before disabling temporary passwords");
        }
        if self.manual && self.password != self.confirm {
            return Err("Passwords do not match");
        }
        if self.telegram && self.profile.is_empty() {
            return Err("Enter a credential name");
        }
        Ok(())
    }
}

/// ConnectionPage.style_button, small.
fn button(id: impl Into<ElementId>, label: String, primary: bool, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.))
        .py(px(6.))
        .rounded(px(6.))
        .bg(rgb(if primary && enabled { 0x7544a1 } else { 0x293847 }))
        .text_color(gpui::white())
        .when(enabled, |b| b.cursor_pointer().hover(|s| s.opacity(0.9)))
        .when(!enabled, |b| b.opacity(0.5))
        .child(label)
}

fn caption(text: String) -> Div {
    div().pt(px(4.)).text_size(px(13.)).text_color(rgb(0xa7a9b5)).child(text)
}

impl Settings {
    fn check(&self, id: &'static str, label: String, on: bool, enabled: bool, toggle: fn(&mut Self), cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(id)
            .py(px(6.))
            .child(format!("{}  {label}", if on { "☑" } else { "☐" }))
            .when(enabled, |el| {
                el.cursor_pointer().on_click(cx.listener(move |ui, _, _, cx| {
                    toggle(ui);
                    cx.notify();
                }))
            })
            .when(!enabled, |el| el.opacity(0.5))
    }

    /// A choice of buttons, the chosen one in the accent.
    fn choice<T: Copy + PartialEq + 'static>(&self, id: &'static str, options: Vec<(T, String)>, chosen: T, enabled: bool, choose: fn(&mut Self, T), cx: &mut Context<Self>) -> Div {
        div().flex().gap(px(6.)).children(options.into_iter().enumerate().map(|(index, (value, label))| {
            button((id, index), label, value == chosen, enabled).when(enabled, |b| {
                b.on_click(cx.listener(move |ui, _, _, cx| {
                    choose(ui, value);
                    cx.notify();
                }))
            })
        }))
    }

    /// A LineEdit, or a SecretInput with its eye when `reveal` names its slot.
    fn input(&self, input: Input, placeholder: &str, reveal: Option<usize>, window: &Window, cx: &mut Context<Self>) -> Div {
        let index = input as usize;
        let enabled = self.editable(input);
        let secret = self.hidden(input);
        let edit = line_edit(
            ("remote-field", index),
            &self.fields[index],
            self.label(placeholder, cx),
            secret,
            self.focused == Some(input) && enabled,
            &self.scrolls[index],
            &self.bounds[index],
            window,
        )
        .flex_1()
        .min_w_0()
        .when(enabled, |el| {
            let hit = line_hit(&self.fields[index].text, secret, &self.scrolls[index], &self.bounds[index]);
            text_box::mouse(el, input, Some(&self.fields[index]), secret, hit, cx).on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, window, cx| {
                ui.focus_text(&input, window, cx);
                cx.notify();
            }))
        })
        .when(!enabled, |el| el.opacity(0.5));
        div().flex().items_center().gap(px(6.)).child(edit).children(reveal.map(|slot| self.eye(("remote-eye", index), slot, cx)))
    }

    /// SecretInput's toggle: shows or hides one secret.
    fn eye(&self, id: impl Into<ElementId>, slot: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let shown = self.revealed[slot];
        let tip: SharedString = self.label(if shown { "Hide password" } else { "Show password" }, cx).into();
        div()
            .id(id)
            .size(px(32.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(svg().path(if shown { "eye-off.svg" } else { "eye.svg" }).size(px(18.)).text_color(gpui::white()))
            .tooltip(move |_, cx| cx.new(|_| crate::servers::TooltipText(tip.clone())).into())
            .on_click(cx.listener(move |ui, _, _, cx| {
                ui.revealed[slot] = !ui.revealed[slot];
                cx.notify();
            }))
    }

    fn temporary_fields(&self, enabled: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let _ = window;
        let lengths = LENGTHS.iter().map(|&n| (n, self.label("%d characters", cx).replacen("%d", &n.to_string(), 1))).collect();
        let mut fields = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(caption(self.label("Temporary password length", cx)))
            .child(self.choice("remote-length", lengths, self.length, enabled, |ui, n| ui.length = n, cx));
        if self.sharing && !self.temporary.is_empty() {
            let shown = if self.revealed[3] { self.temporary.clone() } else { "•".repeat(self.temporary.chars().count()) };
            let token = self.temporary.clone();
            let tip: SharedString = self.label("Replace the temporary password and disconnect remote clients", cx).into();
            fields = fields
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().h(px(40.)).px(px(8.)).flex().items_center().rounded(px(3.)).bg(rgba(0x1a1a1a99)).child(shown))
                        .child(self.eye("remote-temporary-eye", 3, cx)),
                )
                .child(caption(self.label("Temporary password (changes when sharing restarts)", cx)))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(button("remote-copy", self.label("Copy", cx), false, enabled).when(enabled, |b| {
                            b.on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(token.clone())))
                        }))
                        .child(
                            button("remote-regenerate", self.label("Regenerate", cx), false, enabled && !self.busy)
                                .tooltip(move |_, cx| cx.new(|_| crate::servers::TooltipText(tip.clone())).into())
                                .when(enabled && !self.busy, |b| b.on_click(cx.listener(|ui, _, _, cx| ui.regenerate(cx)))),
                        ),
                );
        }
        fields
    }
}

fn conceal_hidden(revealed: &mut [bool; 4], manual: bool, telegram: bool) {
    for (shown, visible) in revealed.iter_mut().zip([manual, manual, telegram, !manual]) {
        *shown &= visible;
    }
}

#[cfg(test)]
mod secrets_tests {
    use super::conceal_hidden;

    #[test]
    fn hidden_secrets_are_masked_without_changing_visible_fields() {
        let mut shown = [true; 4];
        conceal_hidden(&mut shown, true, true);
        assert_eq!(shown, [true, true, true, false]);
        conceal_hidden(&mut shown, false, false);
        assert_eq!(shown, [false; 4]);
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.ready && self.sharing;
        if !enabled { self.revealed = [false; 4]; }
        conceal_hidden(&mut self.revealed, self.manual, self.telegram);
        // RemoteAccessSettings._update_password_mode.
        let mut help = self.label("A new temporary password is generated when sharing restarts.", cx);
        if !self.manual && self.permanent {
            help = format!("{help} {}", self.label("Saving this mode removes your manual password.", cx));
        }
        let password_placeholder =
            if self.permanent { "New manual password (leave blank to keep)" } else { "Set manual password (at least 8 characters)" };
        let token_placeholder = if self.saved_token { "Saved token (leave blank to keep)" } else { "Bot token from @BotFather" };
        let modes = vec![(false, self.label("Temporary password", cx)), (true, self.label("Manual password only", cx))];
        let mut options = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(!enabled, |el| el.opacity(0.5))
            .child(caption(self.label("Listen IP address", cx)))
            .child(self.input(Input::Ip, "", None, window, cx))
            .child(caption(self.label("Listen port", cx)))
            .child(self.input(Input::Port, "", None, window, cx))
            .child(caption(self.label("Password access", cx)))
            .child(self.choice("remote-mode", modes, self.manual, enabled, |ui, manual| {
                ui.manual = manual;
                ui.revealed[3] = false;
            }, cx));
        if self.manual {
            options = options
                .child(self.input(Input::Password, password_placeholder, Some(0), window, cx))
                .child(self.input(Input::Confirm, "Confirm new password", Some(1), window, cx));
        } else {
            options = options.child(div().text_size(px(13.)).child(help)).child(self.temporary_fields(enabled, window, cx));
        }
        options = options.child(self.check(
            "remote-telegram",
            self.label("Require Telegram two-factor authentication (2FA)", cx),
            self.telegram,
            enabled,
            |ui| {
                ui.telegram = !ui.telegram;
                ui.load_telegram();
            },
            cx,
        ));
        if self.telegram {
            options = options
                .child(caption(self.label("Credential name", cx)))
                .child(self.input(Input::Profile, "", None, window, cx))
                .child(caption(self.label("Telegram bot token", cx)))
                .child(self.input(Input::Token, token_placeholder, Some(2), window, cx))
                .child(caption(self.label("Destination chat ID", cx)))
                .child(self.input(Input::Chat, "Numeric chat ID, e.g. 123456789", None, window, cx))
                .when(!self.telegram_status.is_empty(), |el| {
                    el.child(div().text_size(px(13.)).child(self.label(&self.telegram_status, cx)))
                });
        }
        let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
        let status = self.status.as_ref().map(|status| div().text_color(rgb(0xf3a35b)).child(status.text(locale)));
        let can_save = self.ready && !self.busy;
        let ime_focus = self.focused.filter(|input| self.editable(*input));
        let focus_handle = self.focus.clone();
        let entity = cx.entity();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(0x101720))
            .text_color(rgb(0xdfdfdf))
            .text_size(px(15.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|ui, event: &KeyDownEvent, window, cx| ui.key(event, window, cx)))
            .on_key_up(cx.listener(|ui, event: &KeyUpEvent, _, _| {
                settings_enter_held_on_key_up(&mut ui.enter_held, &event.keystroke.key);
            }))
            .when_some(ime_focus, |d, _| {
                d.child(
                    canvas(|_, _, _| (), move |bounds, _, window, cx| {
                        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, entity), cx);
                    })
                    .absolute()
                    .size_full(),
                )
            })
            .child(
                div()
                    .id("remote-settings")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(status)
                    .child(self.check("remote-enabled", self.label("Enable remote access", cx), self.sharing, self.ready && !self.busy, |ui| {
                        ui.sharing = !ui.sharing;
                        // SecretInput: a field that turns off hides its text.
                        if !ui.sharing {
                            ui.revealed = [false; 4];
                        }
                    }, cx))
                    .child(options),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .p(px(12.))
                    .child(button("remote-cancel", self.label("Cancel", cx), false, true).on_click(|_, window, _| window.remove_window()))
                    .child(button("remote-save", self.label("Save", cx), true, can_save).when(can_save, |b| {
                        b.on_click(cx.listener(|ui, _, _, cx| {
                            ui.enter_held = false;
                            ui.save(cx);
                        }))
                    })),
            )
    }
}

impl TextHost for Settings {
    type Text = Input;

    fn text_box(&mut self, text: &Input) -> Option<&mut TextBox> {
        self.fields.get_mut(*text as usize)
    }

    fn focus_text(&mut self, text: &Input, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.set_focus(Some(*text));
        self.focus.focus(window, cx);
        true
    }
}

impl EntityInputHandler for Settings {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn native_text_field(&self, _: Bounds<Pixels>, _: &Window, _: &App) -> Option<gpui::NativeTextField> {
        let input = self.focused.filter(|i| self.editable(*i))?;
        let index = input as usize;
        let secret = matches!(input, Input::Password | Input::Confirm | Input::Token);
        let kind = if secret { gpui::TextInputKind::Password } else { gpui::TextInputKind::Text };
        Some(self.fields[index].native(format!("remote-{index}"), self.bounds[index].get(), kind, self.hidden(input), String::new()))
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn set_selected_text_range(&mut self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.focused.filter(|i| self.editable(*i)) {
            self.fields[input as usize].select_units(range);
            cx.notify();
        }
    }

    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let input = self.focused.filter(|i| self.editable(*i))?;
        Some(crate::mobile_form::text_for_range(&self.fields[input as usize], range, adjusted))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let input = self.focused.filter(|i| self.editable(*i))?;
        Some(crate::mobile_form::selection(&self.fields[input as usize]))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        let input = self.focused.filter(|i| self.editable(*i))?;
        let field = &self.fields[input as usize];
        field.utf16_marked()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.focused.filter(|i| self.editable(*i)) {
            self.fields[input as usize].marked = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.focused.filter(|i| self.editable(*i)) else {
            return;
        };
        self.fields[input as usize].commit(range, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        selected: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.focused.filter(|i| self.editable(*i)) else {
            return;
        };
        if input == Input::Port {
            return;
        }
        self.fields[input as usize].mark(range, text, selected);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let input = self.focused.filter(|i| self.editable(*i))?;
        let rect = self.bounds[input as usize].get();
        if !rect.is_empty() {
            Some(rect)
        } else {
            Some(bounds)
        }
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Form, SettingsKeyOp, listener, settings_enter_held_on_key_up, settings_enter_held_on_save,
        settings_key_op, track_settings_close_enter,
    };
    use std::collections::HashSet;

    #[test]
    fn remote_settings_ignores_held_escape_or_enter_and_tracks_escape_close() {
        assert_eq!(settings_key_op("escape", true), SettingsKeyOp::IgnoreRepeat);
        assert_eq!(settings_key_op("enter", true), SettingsKeyOp::IgnoreRepeat);
        assert_eq!(settings_key_op("escape", false), SettingsKeyOp::Close);
        assert_eq!(settings_key_op("enter", false), SettingsKeyOp::Save);
        assert_eq!(settings_key_op("tab", false), SettingsKeyOp::CycleFocus);
        assert_eq!(settings_key_op("tab", true), SettingsKeyOp::CycleFocus);
        assert_eq!(settings_key_op("1", false), SettingsKeyOp::Edit);

        let mut owner_held = HashSet::new();
        assert!(crate::palette::track_palette_close_key(&mut owner_held, "escape", false));
        assert!(owner_held.contains("escape"));
    }

    #[test]
    fn remote_settings_tracks_held_enter_when_save_closes_window() {
        let mut enter_held = false;
        // Not ready, already busy, or failed validation/send does not arm enter_held.
        settings_enter_held_on_save(&mut enter_held, false, false, true);
        settings_enter_held_on_save(&mut enter_held, true, true, true);
        settings_enter_held_on_save(&mut enter_held, true, false, false);
        assert!(!enter_held);

        settings_enter_held_on_save(&mut enter_held, true, false, true);
        assert!(enter_held);
        settings_enter_held_on_key_up(&mut enter_held, "escape");
        assert!(enter_held);

        let mut owner_held = HashSet::new();
        assert!(track_settings_close_enter(&mut owner_held, enter_held));
        assert!(owner_held.contains("enter"));

        settings_enter_held_on_key_up(&mut enter_held, "enter");
        assert!(!enter_held);
        let mut owner_held_after_release = HashSet::new();
        assert!(!track_settings_close_enter(&mut owner_held_after_release, enter_held));
        assert!(owner_held_after_release.is_empty());
    }

    #[test]
    fn the_listener_needs_an_address_and_clamps_its_port() {
        assert_eq!(listener("0.0.0.0", "7183").unwrap()["port"], 7183);
        assert_eq!(listener(" ::1 ", "99999").unwrap()["port"], 65535);
        assert_eq!(listener("::1", "0").unwrap()["bind_address"], "::1");
        assert_eq!(listener("host.local", "7183"), Err("Enter a valid IPv4 or IPv6 address"));
    }

    #[test]
    fn saving_checks_the_form_like_remote_access_settings() {
        let form = |manual, permanent, password, confirm| Form { manual, permanent, password, confirm, telegram: false, profile: "" };
        assert_eq!(form(true, false, "", "").check(), Err("Set a manual password before disabling temporary passwords"));
        assert_eq!(form(true, true, "", "").check(), Ok(()), "a configured password is kept");
        assert_eq!(form(true, true, "new-password", "other").check(), Err("Passwords do not match"));
        assert_eq!(form(false, true, "", "").check(), Ok(()));
        let telegram = Form { telegram: true, profile: "", ..form(false, false, "", "") };
        assert_eq!(telegram.check(), Err("Enter a credential name"));
    }
}
