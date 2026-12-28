//! ClientDictationSettings: choose Gemini or OpenAI and its
//! model, and save a key on this device, or go back to the server's dictation.
//!
//! - The home screen's Settings opens it over the server list.
//! - A microphone with no usable key opens it centred over the
//!   workspace, saying why (Dictation._offer_key_settings); the workspace
//!   window draws it and routes its typing.
//! - The saved key is never shown; an empty field keeps it for the saved
//!   provider, so changing only its model needs no key.
//! - Each provider remembers its own model.
mod dropdown;
use super::*;
use crate::client_dictation::{Choice, Preference};
use graffitty_dictation_audio::client_provider::{self as provider, PROVIDERS};

/// UIAccent.ACTIVE: a selected tab's fill.
pub(super) const ACTIVE: u32 = 0x38264f;
/// Dictation.KEY_REASON: why the microphone opened it.
const REASON: &str = "Configure here (client-side) or in the server (server.toml)";

pub(crate) struct KeyForm {
    provider: usize,
    /// Each provider's model, by [`PROVIDERS`] index.
    models: Vec<&'static str>,
    /// Floating model list open/close motion.
    model_motion: Cell<dropdown::Motion>,
    /// The model button, where the list drops from.
    model_anchor: Rc<Cell<Bounds<Pixels>>>,
    /// Each opening resets the list's scroll identity.
    model_opens: usize,
    pub(crate) key: TextBox,
    /// The key's eye is open.
    pub(crate) revealed: bool,
    message: Option<String>,
    saving: bool,
    scroll: Rc<Cell<f32>>,
    list: crate::elastic::ElasticList,
    // Native input uses clipped bounds. Follow the full field when the keyboard opens.
    field: Rc<Cell<Bounds<Pixels>>>,
    followed: Rc<Cell<Option<(usize, Pixels)>>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Opened by the microphone: [`REASON`] leads.
    reason: bool,
}

impl KeyForm {
    /// Opens on the saved provider and models, Gemini otherwise.
    pub(crate) fn new(reason: bool) -> Self {
        Self::with(&crate::client_dictation::preference().unwrap_or_default(), reason)
    }

    fn with(saved: &Preference, reason: bool) -> Self {
        let provider = match saved.choice {
            Choice::Client(name) => PROVIDERS.iter().position(|p| *p == name).unwrap_or(0),
            Choice::Server => 0,
        };
        let models: Vec<&'static str> = PROVIDERS.iter().map(|name| saved.model(name)).collect();
        let initial_model = models[provider];
        Self {
            provider,
            models,
            model_motion: Cell::new(dropdown::Motion::closed(provider, initial_model)),
            model_anchor: Rc::default(),
            model_opens: 0,
            key: TextBox::default(),
            revealed: false,
            message: None,
            saving: false,
            scroll: Rc::default(),
            list: Default::default(),
            field: Rc::default(),
            followed: Rc::default(),
            bounds: Rc::default(),
            reason,
        }
    }

    /// The chosen provider's model.
    fn model(&self) -> &'static str {
        self.models[self.provider]
    }

    /// Whether the model list is logically open (accepting input).
    pub(crate) fn model_open(&self) -> bool {
        self.model_motion.get().is_open()
    }

    /// The microphone opened it.
    pub(crate) fn reason(&self) -> bool {
        self.reason
    }

    /// Whether an asynchronous save is in flight and will close this dialog on success.
    pub(crate) fn saving(&self) -> bool {
        self.saving
    }

    fn open_models_at(&mut self, now: std::time::Instant) {
        let mut motion = self.model_motion.get();
        if !motion.is_open() {
            self.model_opens += 1;
        }
        motion.open_at(self.provider, self.model(), now);
        self.model_motion.set(motion);
    }

    fn close_models_at(&mut self, selected: Option<&'static str>, now: std::time::Instant) {
        let mut motion = self.model_motion.get();
        motion.close_at(selected, now);
        self.model_motion.set(motion);
    }

    /// Smoothly closes the model list when open.
    pub(crate) fn close_models(&mut self) {
        self.close_models_at(None, std::time::Instant::now());
    }

    /// ClientDictationSettings: a new provider starts with an empty key.
    fn choose_provider(&mut self, index: usize) {
        self.choose_provider_at(index, std::time::Instant::now());
    }

    fn choose_provider_at(&mut self, index: usize, now: std::time::Instant) {
        if self.provider != index {
            self.key = TextBox::default();
        }
        self.provider = index;
        self.close_models_at(None, now);
        self.message = None;
    }

    /// The model button opens or closes the list.
    fn toggle_models(&mut self) {
        self.toggle_models_at(std::time::Instant::now());
    }

    fn toggle_models_at(&mut self, now: std::time::Instant) {
        if self.model_open() {
            self.close_models_at(None, now);
        } else {
            self.open_models_at(now);
        }
    }

    /// Only the model changes: a typed key stays, and an empty one keeps the saved key.
    fn choose_model(&mut self, model: &'static str) {
        self.choose_model_at(model, std::time::Instant::now());
    }

    fn choose_model_at(&mut self, model: &'static str, now: std::time::Instant) {
        let accepted = provider::models(PROVIDERS[self.provider]).contains(&model);
        if accepted {
            self.models[self.provider] = model;
        }
        self.close_models_at(accepted.then_some(model), now);
        self.message = None;
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(crate) fn native_key(&self, id: String, hint: String) -> gpui::NativeTextField {
        let mut field = self.key.native(id, self.key_bounds(), gpui::TextInputKind::Password, !self.revealed, hint);
        field.covered = self.model_open();
        field
    }

    /// The key field, for an input method's candidate window.
    pub(crate) fn key_bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }
}

/// A view that shows a [`KeyForm`].
pub(crate) trait KeyFormHost: TextHost {
    /// The form fills a window of its own, whose title bar names it.
    const WINDOWED: bool = false;
    /// Names the form's key field.
    fn key_text() -> Self::Text;
    fn key_form(&mut self) -> Option<&mut KeyForm>;
    fn close_key_form(&mut self, cx: &mut Context<Self>);
    fn form_label(&self, source: &str, cx: &App) -> String;
}

/// The model button shows only the selected model name, with no arrow glyphs.
fn model_button_label(model: &'static str) -> String {
    model.to_owned()
}

/// The dialog over the whole window, centred.
pub(crate) fn dialog<V: KeyFormHost>(host: &V, form: &KeyForm, window: &Window, cx: &mut Context<V>) -> Div {
    let label = |source: &str, cx: &App| host.form_label(source, cx);
    let safe = home_safe_area(window.insets());
    let viewport = safe_viewport_size(window.viewport_size(), &safe);
    let mut providers = div().flex().flex_wrap().gap(px(6.));
    for (index, name) in PROVIDERS.into_iter().enumerate() {
        let active = index == form.provider;
        let title = match name {
            "gemini" => label("Gemini", cx),
            "openai" => label("OpenAI", cx),
            other => other.to_owned(),
        };
        providers = providers.child(
            page_button(("dictation-provider", index), title, false, false)
                .flex_grow(1.)
                .px(px(8.))
                .text_size(px(14.))
                .border_1()
                .border_color(if active { rgb(ACCENT) } else { rgba(0x00000000) })
                .when(active, |d| d.bg(rgb(ACTIVE)))
                .on_click(cx.listener(move |ui: &mut V, _, _, cx| {
                    if let Some(form) = ui.key_form() {
                        form.choose_provider(index);
                    }
                    cx.notify();
                })),
        );
    }
    // The model list floats over the dialog without moving the fields.
    let chosen = form.model();
    let anchor = form.model_anchor.clone();
    let models = div().w_full().min_w_0().flex().flex_col().gap(px(6.)).child(label("Model", cx)).child(
        selection_button("dictation-model", model_button_label(chosen))
            .w_full()
            .min_w_0()
            .text_size(px(14.))
            .aria_label(format!("{}: {chosen}", label("Model", cx)))
            .on_click(cx.listener(|ui: &mut V, _, _, cx| {
                if let Some(form) = ui.key_form() {
                    form.toggle_models();
                }
                cx.notify();
            }))
            .child(canvas(move |bounds, _, _| anchor.set(bounds), |_, _, _, _| {}).absolute().inset_0()),
    );
    let secret = !form.revealed;
    let key = line_edit("dictation-key", &form.key, label("API key", cx), secret, true, &form.scroll, &form.bounds, window);
    let hit = line_hit(&form.key.text, secret, &form.scroll, &form.bounds);
    let key = text_box::mouse(key, V::key_text(), Some(&form.key), secret, hit, cx)
        .role(Role::PasswordInput)
        .aria_label(label("API key", cx))
        // A tap on the field brings up the on-screen keyboard.
        .on_click(cx.listener(|ui: &mut V, _, window, cx| {
            if let Some(form) = ui.key_form() {
                form.close_models();
                form.followed.set(None);
                cx.notify();
            }
            if cfg!(any(target_os = "ios", target_os = "android")) && !window.is_soft_keyboard_visible() {
                window.set_soft_keyboard_visible(true);
            }
        }))
        .child(eye("dictation-key-eye", form.revealed, label(eye_tip(form.revealed), cx)).on_mouse_down(
            MouseButton::Left,
            cx.listener(|ui: &mut V, _, _, cx| {
                cx.stop_propagation();
                if let Some(form) = ui.key_form() {
                    form.revealed = !form.revealed;
                }
                cx.notify();
            }),
        ));
    let field = form.field.clone();
    let key = key.flex_none().child(
        canvas(move |bounds, _, _| field.set(bounds), |_, _, _, _| {}).absolute().inset_0(),
    );
    // One scroller keeps even the last model, the key and wrapped actions reachable
    // in landscape with the keyboard up. All rows keep their touch target height.
    let mut panel = div()
        .id("dictation-settings")
        .map(|d| if V::WINDOWED {
            d.size_full()
        } else {
            d.w(px(460.))
                .max_w((viewport.width - px(24.)).max(px(0.)))
                .max_h((viewport.height - px(24.)).max(px(0.)))
                .rounded(px(8.))
        })
        .p(px(12.))
        .bg(rgb(0x24252b))
        .overflow_y_scroll()
        .elastic_y(&form.list)
        .flex()
        .flex_col()
        .gap(px(12.))
        .when(!V::WINDOWED, |d| d.child(div().flex_none().text_size(px(18.)).child(label("Client-side dictation", cx))));
    if form.reason {
        panel = panel.child(div().flex_none().child(label(REASON, cx)));
    }
    panel = panel.child(providers.flex_none()).child(models.flex_none()).child(key);
    if let Some(message) = &form.message {
        panel = panel.child(div().flex_none().text_color(rgb(DANGER)).child(message.clone()));
    }
    let focus = window.is_soft_keyboard_visible().then(|| (0, form.field.clone()));
    let saving = form.saving;
    let actions = div()
        .flex_none()
        .flex()
        .flex_wrap()
        .gap(px(12.))
        .justify_end()
        .child(page_button("dictation-cancel", label("Cancel", cx), false, false).on_click(cx.listener(
            |ui: &mut V, _, _, cx| {
                ui.close_key_form(cx);
                cx.notify();
            },
        )))
        .child(
            page_button("dictation-server", label("Use server", cx), false, saving)
                .when(!saving, |d| d.on_click(cx.listener(|ui: &mut V, _, _, cx| save(ui, true, cx)))),
        )
        .child(
            page_button("dictation-save", label("Save", cx), true, saving)
                .when(!saving, |d| d.on_click(cx.listener(|ui: &mut V, _, _, cx| save(ui, false, cx)))),
        );
    div()
        .absolute()
        .inset_0()
        .pt(safe.top)
        .pr(safe.right)
        .pb(safe.bottom)
        .pl(safe.left)
        .occlude()
        .when(!V::WINDOWED, |d| d.bg(rgba(0x00000080)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(16.))
        .text_color(rgb(TEXT))
        .child(
            panel
                .child(actions)
                .when(!form.model_open(), |d| {
                    d.child(reveal_focus(form.list.handle().clone(), focus, form.followed.clone()))
                })
                .child(crate::elastic::bar(form.list.clone())),
        )
        .children(dropdown::render(form, window, cx))
}

/// ClientDictationSettings._save, off the UI thread (the vault may block);
/// `server` goes back to the server's dictation.
pub(crate) fn save<V: KeyFormHost>(host: &mut V, server: bool, cx: &mut Context<V>) {
    save_with(host, server, cx, crate::client_dictation::save);
}

fn save_with<V: KeyFormHost>(
    host: &mut V, server: bool, cx: &mut Context<V>,
    write: impl FnOnce(Choice, &'static str, &str) -> anyhow::Result<()> + Send + 'static,
) {
    let Some(form) = host.key_form() else { return };
    if form.saving { return; }
    let instance = form.bounds.clone();
    let choice = if server { Choice::Server } else { Choice::Client(PROVIDERS[form.provider]) };
    let provider = form.provider;
    let model = form.model();
    let key = form.key.text.trim().to_owned();
    form.saving = true;
    form.message = None;
    form.close_models();
    let task = cx.background_spawn(async move {
        let result = write(choice, model, &key);
        (key, result)
    });
    cx.spawn(async move |this, cx| {
        let (key, result) = task.await;
        let _ = this.update(cx, |ui, cx| {
            let Some(form) = ui.key_form() else { return };
            if !Rc::ptr_eq(&form.bounds, &instance) { return; }
            if form.provider != provider || form.model() != model || form.key.text.trim() != key {
                form.saving = false;
                cx.notify();
                return;
            }
            match result {
                Ok(()) => ui.close_key_form(cx),
                Err(_) => {
                    let failed = ui.form_label("Cannot save client dictation key", cx);
                    if let Some(form) = ui.key_form() {
                        form.saving = false;
                        form.message = Some(failed);
                    }
                }
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyOp {
    Ignore,
    CloseModels,
    CloseForm,
    Save,
    Edit,
}

fn key_op(
    k: &Keystroke,
    action: graffitty_client_core::input::KeyAction,
    model_open: bool,
    saving: bool,
) -> KeyOp {
    use graffitty_client_core::input::KeyAction;
    if action == KeyAction::Release {
        return KeyOp::Ignore;
    }
    let press = action == KeyAction::Press;
    match k.key.as_str() {
        "escape" | "enter" if model_open => {
            if press { KeyOp::CloseModels } else { KeyOp::Ignore }
        }
        _ if model_open => KeyOp::Ignore,
        "escape" => {
            if press { KeyOp::CloseForm } else { KeyOp::Ignore }
        }
        "enter" if !saving => {
            if press { KeyOp::Save } else { KeyOp::Ignore }
        }
        "enter" => KeyOp::Ignore,
        _ => KeyOp::Edit,
    }
}

/// Whether a `Press` handled by [`key`] should stay recorded in `Desktop::held`
/// so trailing repeats/releases stay consumed: closing the model dropdown must
/// not cascade into closing or saving the dialog, and starting or awaiting an
/// asynchronous save must not leak `Enter` to the focused pane once it closes.
pub(crate) fn holds_key_after_press(
    key: &str,
    was_open_models: bool,
    now_open_models: bool,
    was_saving: bool,
    now_saving: bool,
) -> bool {
    (was_open_models && !now_open_models)
        || (!was_saving && now_saving)
        || (now_saving && key == "enter")
}

/// A key while the dialog is open: Escape cancels, Enter saves, the rest
/// edits the key. `command`: the platform's shortcut modifier is held.
pub(crate) fn key<V: KeyFormHost>(
    host: &mut V,
    k: &Keystroke,
    action: graffitty_client_core::input::KeyAction,
    cx: &mut Context<V>,
) {
    if host.key_form().is_some_and(|form| form.key.close_menu()) {
        cx.notify();
        return;
    }
    let (model_open, saving) = {
        let Some(form) = host.key_form() else { return };
        (form.model_open(), form.saving)
    };
    match key_op(k, action, model_open, saving) {
        KeyOp::Ignore => return,
        KeyOp::CloseModels => {
            if let Some(form) = host.key_form() {
                form.close_models();
            }
        }
        KeyOp::CloseForm => host.close_key_form(cx),
        KeyOp::Save => save(host, false, cx),
        KeyOp::Edit => {
            if let Some(form) = host.key_form() {
                let secret = !form.revealed;
                form.key.key(k, secret, cx);
            }
        }
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Choice, Field, KeyForm, Preference, PROVIDERS, dropdown, model_button_label, point, provider, px, size};
    use std::time::{Duration, Instant};

    fn openai() -> usize {
        PROVIDERS.iter().position(|p| *p == "openai").expect("OpenAI is offered")
    }

    #[test]
    fn opens_on_the_saved_provider_with_each_providers_default_model() {
        let form = KeyForm::with(&Preference::default(), false);
        assert_eq!(form.provider, 0);
        for (index, name) in PROVIDERS.iter().enumerate() {
            assert_eq!(form.models[index], provider::models(name)[0]);
        }
        let mut saved = Preference::default();
        saved.choice = Choice::Client("openai");
        let form = KeyForm::with(&saved, false);
        assert_eq!((form.provider, form.model()), (openai(), provider::models("openai")[0]));
    }

    #[test]
    fn a_model_change_keeps_the_key_and_a_provider_change_clears_it() {
        let mut form = KeyForm::with(&Preference::default(), false);
        form.choose_provider(openai());
        form.key = crate::text_box::TextBox::new("typed".into());
        form.toggle_models();
        let last = *provider::models("openai").last().unwrap();
        form.choose_model(last);
        assert_eq!((form.model(), form.key.text.as_str(), form.model_open()), (last, "typed", false));
        // A model another provider offers is not this provider's.
        form.choose_model("not-a-model");
        assert_eq!(form.model(), last);
        form.choose_provider(0);
        assert!(form.key.text.is_empty());
        assert_eq!(form.model(), provider::models(PROVIDERS[0])[0]);
        // Coming back keeps the model chosen before.
        form.choose_provider(openai());
        assert_eq!(form.model(), last);
    }

    #[test]
    fn each_opening_of_the_model_list_replays_its_animation_and_a_choice_closes_it() {
        let mut form = KeyForm::with(&Preference::default(), false);
        form.toggle_models();
        assert!(form.model_open());
        form.toggle_models();
        assert!(!form.model_open());
        form.toggle_models();
        assert_eq!((form.model_open(), form.model_opens), (true, 2));
        let models = provider::models(PROVIDERS[0]);
        form.choose_model(models[models.len() - 1]);
        assert_eq!((form.model_open(), form.model()), (false, models[models.len() - 1]));
    }

    #[test]
    fn model_button_label_has_no_arrow_glyphs_and_is_stable_across_open_close() {
        const ARROWS: &[char] = &['▴', '▾', '▲', '▼', '⌃', '⌄', '↑', '↓', '‹', '›', '▸', '◂'];
        let mut form = KeyForm::with(&Preference::default(), false);
        for (index, name) in PROVIDERS.iter().enumerate() {
            form.choose_provider(index);
            for &model in provider::models(name) {
                form.choose_model(model);
                let closed = model_button_label(form.model());
                form.toggle_models();
                let open = model_button_label(form.model());
                form.toggle_models();
                assert_eq!(closed, model);
                assert_eq!(open, closed);
                assert!(!closed.chars().any(|c| ARROWS.contains(&c)));
            }
        }
    }

    #[test]
    fn the_model_popup_owns_taps_over_the_native_key_until_selection_or_dismissal() {
        for reason in [false, true] {
            let mut form = KeyForm::with(&Preference::default(), reason);
            let bounds = Bounds::new(point(px(24.), px(200.)), size(px(320.), px(48.)));
            form.bounds.set(bounds);
            form.key = crate::text_box::TextBox::new("draft".into());
            assert!(!form.model_open());
            form.toggle_models();
            assert!(form.model_open());
            assert_eq!(form.key_bounds(), bounds);
            form.close_models();
            assert!(!form.model_open());
            form.toggle_models();
            assert!(form.model_open());
            let model = *provider::models(PROVIDERS[form.provider]).last().unwrap();
            form.choose_model(model);
            assert!(!form.model_open());
            assert_eq!(form.model(), model);
            assert_eq!(form.key.text, "draft");
        }
    }

    #[test]
    fn opening_and_closing_preserve_focus_tracking_and_anchor_geometry() {
        let t0 = Instant::now();
        let mut form = KeyForm::with(&Preference::default(), false);
        let anchor = Bounds::new(point(px(24.), px(140.)), size(px(412.), px(48.)));
        form.model_anchor.set(anchor);
        form.followed.set(Some((0, px(360.))));

        form.toggle_models_at(t0);
        assert_eq!(form.model_anchor.get(), anchor);
        assert_eq!(form.followed.get(), Some((0, px(360.))));

        let settled = t0 + dropdown::OPEN;
        let mut motion = form.model_motion.get();
        let open_frame = motion.sample(settled).unwrap();
        form.model_motion.set(motion);
        assert_eq!((open_frame.progress, open_frame.interactive), (1., true));

        let models = provider::models(PROVIDERS[0]);
        let picked = models[models.len() - 1];
        form.choose_model_at(picked, settled);
        assert!(!form.model_open());
        assert_eq!(form.model(), picked);
        assert_eq!(form.model_anchor.get(), anchor);
        assert_eq!(form.followed.get(), Some((0, px(360.))));

        // Closing fades smoothly with the newly selected row highlighted and input disabled.
        let mut motion = form.model_motion.get();
        let closing = motion.sample(settled + Duration::from_millis(60)).unwrap();
        assert!(!closing.interactive && closing.animating);
        assert!(closing.progress > 0. && closing.progress < 1.);
        assert_eq!(closing.selected, picked);
        assert!(motion.sample(settled + dropdown::CLOSE).is_none());
    }

    #[test]
    fn provider_switch_while_open_keeps_closing_snapshot_until_fade_ends() {
        let t0 = Instant::now();
        let mut form = KeyForm::with(&Preference::default(), false);
        form.toggle_models_at(t0);
        let t1 = t0 + dropdown::OPEN;
        let mut motion = form.model_motion.get();
        let _ = motion.sample(t1);
        form.model_motion.set(motion);

        let other = openai();
        form.choose_provider_at(other, t1);
        assert_eq!(form.provider, other);
        assert!(!form.model_open());

        let mut motion = form.model_motion.get();
        let closing = motion.sample(t1 + Duration::from_millis(40)).unwrap();
        assert_eq!(closing.provider, 0);
        assert!(!closing.interactive && closing.animating);
        assert!(motion.sample(t1 + dropdown::CLOSE).is_none());
    }

    #[test]
    fn key_op_ignores_repeat_close_or_save_and_holds_nested_or_async_press() {
        use super::{KeyOp, holds_key_after_press, key_op};
        use gpui::Keystroke;
        use graffitty_client_core::input::KeyAction;

        let esc = Keystroke::parse("escape").unwrap();
        let enter = Keystroke::parse("enter").unwrap();
        let bs = Keystroke::parse("backspace").unwrap();

        // Model dropdown open: Escape/Enter Press closes only the dropdown;
        // trailing Repeat never cascades into closing or saving the dialog.
        assert_eq!(key_op(&esc, KeyAction::Press, true, false), KeyOp::CloseModels);
        assert_eq!(key_op(&enter, KeyAction::Press, true, false), KeyOp::CloseModels);
        assert_eq!(key_op(&esc, KeyAction::Repeat, false, false), KeyOp::Ignore);
        assert_eq!(key_op(&enter, KeyAction::Repeat, false, false), KeyOp::Ignore);
        assert!(holds_key_after_press("escape", true, false, false, false));
        assert!(holds_key_after_press("enter", true, false, false, false));

        // Fresh Press with dropdown closed cancels or starts async save;
        // starting or awaiting save keeps Enter held, while text edits repeat.
        assert_eq!(key_op(&esc, KeyAction::Press, false, false), KeyOp::CloseForm);
        assert_eq!(key_op(&enter, KeyAction::Press, false, false), KeyOp::Save);
        assert_eq!(key_op(&enter, KeyAction::Press, false, true), KeyOp::Ignore);
        assert_eq!(key_op(&bs, KeyAction::Repeat, false, false), KeyOp::Edit);
        assert_eq!(key_op(&bs, KeyAction::Repeat, false, true), KeyOp::Edit);
        assert_eq!(key_op(&bs, KeyAction::Release, false, false), KeyOp::Ignore);
        assert!(holds_key_after_press("enter", false, false, false, true));
        assert!(holds_key_after_press("enter", false, false, true, true));
        assert!(!holds_key_after_press("backspace", false, false, true, true));
        assert!(!holds_key_after_press("backspace", false, false, false, false));
    }
}
