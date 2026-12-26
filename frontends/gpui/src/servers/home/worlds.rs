//! Install Worlds: the catalog's one-tap
//! install and removal, then the personal worlds imported on this device.
//! Removal and downloads from a published manifest need confirmation.
//!
//! - [`crate::world_downloads`] owns catalog downloads and personal import
//!   progress, pending prompts and errors. They keep running when this dialog closes.
//! - Install starts the release check. Opening the dialog works offline.
//! - Each stage shows its own text; a progress bar shows when its total is known.
//! - Failures show a short localized line, not the installer's details.
//! - The list scrolls with the same bar and touch behaviour as notifications.
//! - Catalog worlds install only from their release; they offer no ZIP or URL.
//!   Opening the dialog refreshes their release and cached thumbnail.
//! - A personal world comes from a picked ZIP or an https:// link. The
//!   installer reads its ID from world.json inside the ZIP.
//!   A link downloads only when the user taps Import URL in its form.
//! - A world.json link is checked first: its name, version, download size
//!   and thumbnail show, and its ZIP downloads only after Install. A direct
//!   ZIP link installs at once, as a picked ZIP.
//! - Installed cards show the world's name and version: a catalog world's
//!   installed release, a personal world's manifest. Actions keep using IDs.
//! - A world made for another Graffitty version fails its import with its
//!   own line.
//! - Each installed card has a collapsed "world.json" row. Opening it reads
//!   that world's manifest once and shows it as wrapped monospace text, in
//!   the list's own scroll. It closes on removal, reinstall or a new version.
use super::*;
use crate::text_box::{self, TextBox};
use graffitty_world_installer::{self as wi, CATALOG, Entry};
use crate::world_downloads::{can_cancel, failure, progress};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// How often a running install repaints its progress.
const PROGRESS_TICK: std::time::Duration = std::time::Duration::from_millis(200);
const CARD: u32 = 0x2b2c33;
const MUTED: u32 = 0xa1a1aa;
const THUMBNAIL: f32 = 96.;
/// The file name the manifest row shows. It is never translated.
const MANIFEST_LABEL: &str = "world.json";
/// The app's bundled monospace face.
const MANIFEST_FONT: &str = "JuliaMono";

/// The URL field's label, also the on-screen keyboard's hint.
const URL_HINT: &str = "ZIP, tar.zst or world.json URL";
const BAD_PASSWORD: &str = "Incorrect password or damaged ZIP. Try again.";
const URL_TITLE: &str = "Import a world from a URL";
const BAD_URL: &str = "Enter an https:// link to a ZIP, tar.zst or world.json.";
const ZIP_FAILED: &str = "Could not import this world archive.";
const URL_FAILED: &str = "Could not import a world from this URL.";
const INCOMPATIBLE: &str = "This world is incompatible with this version of Graffitty.";

/// A personal world's status line uses the catalog's texts, with no release size.
const PERSONAL: Entry = Entry { id: "", name: "", manifest_url: "", download_bytes: 0 };

/// What the confirmation over the list removes. It names the world; the
/// removal uses its ID.
#[derive(Clone, Debug, PartialEq)]
enum Confirm {
    Catalog(Entry),
    Personal { id: String, name: String },
}

/// Where an import reads its archive.
enum Source {
    Unlock(u64, zeroize::Zeroizing<String>),
    Zip,
    /// A ZIP link installs at once; a world.json link returns its preview.
    Url(String),
    /// A confirmed world.json preview: download and install its ZIP.
    Preview,
}

/// A catalog card's one action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogAction {
    Nothing,
    Cancel,
    Remove,
    Install,
    Retry,
}

/// Refresh catalog metadata on open unless a job is already running or an
/// explicit install/removal failure needs to remain visible.
fn should_refresh_catalog(status: &wi::Status) -> bool {
    !status.busy && !(status.error && !status.unpublished)
}

/// Catalog worlds only install, retry, stop or remove; they never import.
fn catalog_action(status: &wi::Status) -> CatalogAction {
    if status.busy {
        // Stops the job; nothing was installed yet.
        return if can_cancel(status) { CatalogAction::Cancel } else { CatalogAction::Nothing };
    }
    if status.installed || status.incompatible {
        return CatalogAction::Remove;
    }
    if status.error { CatalogAction::Retry } else { CatalogAction::Install }
}

/// The Import URL or ZIP password form over the list: one text field.
/// Password characters live only here and are zeroized on drop or submit.
#[derive(Default)]
pub(in crate::servers) struct UrlForm {
    password_id: Option<u64>,
    pub(in crate::servers) field: TextBox,
    scroll: Rc<Cell<f32>>,
    pub(in crate::servers) bounds: Rc<Cell<Bounds<Pixels>>>,
    error: Option<&'static str>,
}

impl Drop for UrlForm {
    fn drop(&mut self) {
        if self.password_id.is_some() {
            self.field.wipe();
        }
    }
}

impl UrlForm {
    fn password(id: u64, retry: bool) -> Self {
        let mut form = Self::default();
        form.error = retry.then_some(BAD_PASSWORD);
        form.password_id = Some(id);
        form
    }

    fn is_password(&self) -> bool {
        self.password_id.is_some()
    }

    /// The typed https:// link, or the error line shown under the field.
    fn submit(&mut self) -> Option<String> {
        let url = self.field.text.trim();
        if web_zip(url) {
            return Some(url.to_owned());
        }
        self.error = Some(BAD_URL);
        None
    }
}

/// An explicit https:// link with no spaces. Other schemes never download.
fn web_zip(url: &str) -> bool {
    url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
        && url.len() > 8
        && !url.chars().any(char::is_whitespace)
}

/// The failure line for a personal import. The installer reports a world
/// built for another Graffitty version as `Unsupported`.
fn import_failure(error: &std::io::Error, failed: &'static str) -> &'static str {
    if error.kind() == std::io::ErrorKind::Unsupported { INCOMPATIBLE } else { failed }
}

/// A card's title: the world's name, then its installed version if known.
fn card_title(name: String, version: Option<String>) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .min_w_0()
        .child(div().min_w_0().text_size(px(18.)).overflow_hidden().text_ellipsis().child(name))
        .children(version.map(|version| div().flex_none().text_size(px(13.)).text_color(rgb(MUTED)).child(version)))
}

/// Validate a personal world's assets, under the ID the installer read
/// from the archive, before making it available.
fn validate(id: &str, folder: &std::path::Path) -> std::io::Result<()> {
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    return crate::world_preview::validate_import(id, folder);
    #[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
    Err(std::io::Error::other(format!("World preview unavailable for {id} at {}", folder.display())))
}

/// The open dialog. Personal import progress, prompts and errors live in
/// [`crate::world_downloads`] so closing and reopening keeps them intact.
#[derive(Default)]
pub(in crate::servers) struct Worlds {
    /// The confirmation shown over the list.
    confirm: Option<Confirm>,
    /// The Import URL or ZIP password form shown over the list.
    pub(in crate::servers) form: Option<UrlForm>,
    /// A repaint is already scheduled.
    tick: Rc<Cell<bool>>,
    /// Installed worlds whose world.json row is open, by ID. Read only when opened.
    manifests: RefCell<BTreeMap<String, ManifestCard>>,
}

impl Worlds {
    /// Matches the dialog's password form to the shared challenge without
    /// clobbering active typing or carrying password text across dialogs.
    fn sync_password_form(&mut self, pending: Option<(u64, bool)>) {
        match pending {
            Some((id, retry)) => {
                if self.form.as_ref().and_then(|form| form.password_id) != Some(id) {
                    self.form = Some(UrlForm::password(id, retry));
                }
            }
            None => {
                if self.form.as_ref().is_some_and(UrlForm::is_password) {
                    self.form = None;
                }
            }
        }
    }
}

/// An open world.json row: the text read when it opened, and the installed
/// version it belongs to.
#[derive(Clone, Debug, PartialEq)]
struct ManifestCard {
    version: Option<String>,
    text: SharedString,
}

/// Whether an open row still shows the installed files: the world is
/// installed, idle and at the version the text was read from.
fn manifest_current(card: &ManifestCard, status: &wi::Status, version: Option<&str>) -> bool {
    status.installed && !status.busy && card.version.as_deref() == version
}

/// Opens or closes `id`'s row. Opening reads the manifest now; an unreadable
/// one leaves the row closed. Returns whether the row is open.
fn toggle_manifest(
    cards: &mut BTreeMap<String, ManifestCard>,
    id: &str,
    version: Option<String>,
    read: impl FnOnce() -> Option<String>,
) -> bool {
    if cards.remove(id).is_some() {
        return false;
    }
    let Some(text) = read() else { return false };
    cards.insert(id.to_owned(), ManifestCard { version, text: text.into() });
    true
}

/// The open row's text, or `None`. A row whose world changed closes here.
fn shown_manifest(cards: &RefCell<BTreeMap<String, ManifestCard>>, id: &str, status: &wi::Status, version: Option<&str>) -> Option<SharedString> {
    let mut cards = cards.borrow_mut();
    let card = cards.get(id)?;
    if manifest_current(card, status, version) {
        return Some(card.text.clone());
    }
    cards.remove(id);
    None
}

/// `catalog` with its latest release size once known, and its state.
fn world(catalog: &Entry) -> (Entry, wi::Status) {
    match crate::world_downloads::installer() {
        Some(installer) => (installer.entry(catalog.id).unwrap_or(*catalog), installer.status(catalog.id)),
        None => (*catalog, wi::Status::default()),
    }
}

/// The world to keep once `id`'s files changed under `selection` (a world
/// or one of its presets): the same preset while it remains, else the
/// world's default preset, else the default world.
#[cfg(any(all(feature = "world-preview", wgpu_renderer), test))]
fn reselect<W: Default>(selection: &str, id: &str, find: impl Fn(&str) -> Option<W>) -> W {
    find(selection).or_else(|| find(id)).unwrap_or_default()
}

/// A workspace can stay alive behind Settings. Drop its old GPU scene so
/// reopening it uses the current files, including any bundled copy. A window
/// whose world, or the selected preset, is gone moves on (see [`reselect`]).
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn refresh_previews(id: &str, cx: &mut App) {
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()) {
        let _ = handle.update(cx, |ui, window, cx| {
            // Every preset shares its world's ID.
            if ui.world.path() != id {
                return;
            }
            ui.preview = None;
            ui.preview_selection = None;
            let next = reselect(&ui.world.selection_path(), id, crate::framing::World::from_path);
            if next != ui.world {
                ui.world = next;
                ui.settings.settings.world.get_or_insert_default().path = Some(ui.world.selection_path());
                ui.apply_world_settings();
                if window.is_window_active() {
                    ui.sync_view_menu(cx);
                }
            }
            cx.notify();
        });
    }
}

/// An install, import or removal changed `id`'s files.
fn worlds_changed(id: &str, cx: &mut App) {
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    refresh_previews(id, cx);
    #[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
    let _ = id;
    crate::checkpoints::install(&cx.global::<crate::language::Preference>().0, cx);
}

/// Syncs and repaints every open Install Worlds dialog, including one reopened
/// after the window that started the job closed.
fn notify_worlds(cx: &mut App, changed_id: Option<&str>) {
    let password = crate::world_downloads::personal_snapshot().password;
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
        let _ = handle.update(cx, |ui, _, cx| {
            if let Some(worlds) = ui.worlds.as_mut() {
                if let Some(id) = changed_id {
                    worlds.manifests.get_mut().remove(id);
                }
                worlds.sync_password_form(password);
            }
            cx.notify();
        });
    }
}

impl Chooser {
    /// The Import URL field's label, the on-screen keyboard's hint.
    pub(in crate::servers) const WORLD_URL_HINT: &'static str = URL_HINT;

    /// Settings' "Install Worlds" button.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(in crate::servers) fn worlds_button(&self, section: Div, cx: &mut Context<Self>) -> Div {
        section.child(page_button("home-worlds", self.label("Install Worlds", cx), false, false).on_click(cx.listener(
            |ui, _, _, cx| ui.open_worlds(cx),
        )))
    }

    pub(in crate::servers) fn open_worlds(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if let Some(home) = self.home.as_mut() {
            home.settings_tab = true;
            home.choosing_language = false;
        }
        let mut worlds = Worlds::default();
        worlds.sync_password_form(crate::world_downloads::personal_snapshot().password);
        self.worlds = Some(worlds);
        self.menu = None;
        Self::refresh_catalog(cx);
        cx.notify();
    }

    /// Checks each idle catalog world's release and thumbnail, then repaints
    /// once each check ends, even if the dialog closed meanwhile.
    fn refresh_catalog(cx: &mut Context<Self>) {
        let Some(installer) = crate::world_downloads::installer() else { return };
        let ids: Vec<&'static str> = CATALOG
            .iter()
            .map(|entry| entry.id)
            .filter(|id| should_refresh_catalog(&installer.status(id)))
            .collect();
        for id in &ids {
            installer.refresh(id);
        }
        cx.spawn(async move |ui, cx| {
            while ids.iter().any(|id| installer.status(id).busy) {
                cx.background_executor().timer(PROGRESS_TICK).await;
            }
            let _ = ui.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Escape and Android Back: the form or confirmation first, then the dialog.
    pub(in crate::servers) fn close_worlds(&mut self) -> bool {
        let Some(worlds) = self.worlds.as_mut() else { return false };
        if let Some(form) = worlds.form.take() {
            if let Some(id) = form.password_id {
                crate::world_downloads::cancel_personal_password(id);
            }
        } else if crate::world_downloads::dismiss_personal_preview() {
        } else if worlds.confirm.take().is_some() {
        } else {
            self.worlds = None;
        }
        true
    }

    pub(in crate::servers) fn worlds_key(
        &mut self,
        k: &Keystroke,
        action: graffitty_client_core::input::KeyAction,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.worlds.is_none() { return false; }
        if self.world_url_field().is_some_and(TextBox::close_menu) {
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        let has_form = self.worlds.as_ref().is_some_and(|w| w.form.is_some());
        let has_preview = k.key == "enter" && !has_form && crate::world_downloads::has_personal_preview();
        match worlds_key_op(&k.key, action, has_form, has_preview) {
            WorldsKeyOp::Close => {
                self.close_worlds();
                cx.notify();
            }
            WorldsKeyOp::SubmitForm => {
                self.submit_world_url(cx);
                cx.notify();
            }
            WorldsKeyOp::InstallPreview => {
                self.install_world_preview(cx);
                cx.notify();
            }
            WorldsKeyOp::EditForm => {
                if let Some(form) = self.worlds.as_mut().and_then(|w| w.form.as_mut()) {
                    form.error = None;
                    let secret = form.is_password();
                    form.field.key(k, secret, cx);
                }
                cx.notify();
            }
            WorldsKeyOp::Ignore => {}
        }
        // The dialog is modal: nothing behind it takes keys.
        cx.stop_propagation();
        true
    }

    /// The Import URL form is open, for the on-screen keyboard.
    pub(in crate::servers) fn world_password_open(&self) -> bool {
        self.worlds.as_ref().
            and_then(|w| w.form.as_ref()).is_some_and(UrlForm::is_password)
    }

    pub(in crate::servers) fn world_url_open(&self) -> bool {
        self.worlds.as_ref().is_some_and(|w| w.form.is_some())
    }

    pub(in crate::servers) fn world_url_field(&mut self) -> Option<&mut TextBox> {
        Some(&mut self.worlds.as_mut()?.form.as_mut()?.field)
    }

    pub(in crate::servers) fn world_url_typed(&self) -> Option<&TextBox> {
        Some(&self.worlds.as_ref()?.form.as_ref()?.field)
    }

    pub(in crate::servers) fn world_url_bounds(&self) -> Option<Bounds<Pixels>> {
        Some(self.worlds.as_ref()?.form.as_ref()?.bounds.get())
    }

    pub(in crate::servers) fn worlds_layer(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let worlds = self.worlds.as_ref()?;
        let snapshot = crate::world_downloads::personal_snapshot();
        let statuses: Vec<_> = CATALOG.iter().map(world).collect();
        let installer = crate::world_downloads::installer();
        let personal: Vec<_> = installer
            .map(|i| i.custom_ids().into_iter().map(|id| { let status = i.status(&id); (id, status) }).collect::<Vec<_>>())
            .unwrap_or_default();
        let busy = statuses.iter().map(|(_, s)| s).chain(personal.iter().map(|(_, s)| s)).any(|s| s.busy);
        if (snapshot.importing.is_some() || snapshot.removing_personal.is_some() || busy) && !worlds.tick.replace(true) {
            let tick = worlds.tick.clone();
            cx.spawn(async move |ui, cx| {
                cx.background_executor().timer(PROGRESS_TICK).await;
                tick.set(false);
                let _ = ui.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let lists = self.lists.get("home-worlds", false);
        let mut list = div()
            .id("home-worlds-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .elastic_y(&lists)
            .flex()
            .flex_col()
            .gap(px(12.));
        for (entry, status) in &statuses {
            let removing = installer.is_some_and(|i| i.removal_failed(entry.id));
            list = list.child(self.world_card(entry, status, removing, worlds, cx));
        }
        list = list.child(self.personal_section(&personal, &snapshot, worlds, installer.is_some(), cx));
        let list = list.child(crate::elastic::bar(lists));
        // On desktop the page is its whole window, whose title bar names it.
        // On a phone it is a card over the server list.
        let card = self.is_home();
        let height = f32::from(window.viewport_size().height) * 0.85;
        let panel = div()
            .when(card, |d| d.w(px(560.)).max_w_full().max_h(px(height)).m(px(16.)).rounded(px(8.)))
            .when(!card, |d| d.size_full())
            .p(px(16.))
            .bg(rgb(0x24252b))
            .flex()
            .flex_col()
            .gap(px(14.))
            .when(card, |d| d.child(div().text_size(px(18.)).child(self.label("Install Worlds", cx))))
            .child(div().flex_1().min_h_0().flex().flex_col().child(list))
            .child(
                div().flex().justify_end().child(page_button("home-worlds-close", self.label("Close", cx), false, false).on_click(
                    cx.listener(|ui, _, window, cx| {
                        ui.worlds = None;
                        if !ui.is_home() { Self::close(window); }
                        cx.notify();
                    }),
                )),
            );
        let confirm = worlds.confirm.clone().map(|confirm| self.world_confirm(confirm, cx));
        let form = worlds.form.as_ref().map(|form| self.world_url_form(form, window, cx));
        let preview = snapshot.preview.as_ref().map(|pending| self.world_preview(pending, cx));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x00000080))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(16.))
                .text_color(rgb(TEXT))
                .child(panel)
                .children(confirm)
                .children(form)
                .children(preview),
        )
    }

    fn world_card(&self, entry: &Entry, status: &wi::Status, removing: bool, worlds: &Worlds, cx: &mut Context<Self>) -> Stateful<Div> {
        let line = progress(entry, status);
        let mut text = self.label(line.text, cx);
        if let Some(value) = &line.value {
            text = text.replacen("%s", value, 1);
        }
        // The release's thumbnail, once downloaded into the cache.
        let picture = crate::world_downloads::catalog_thumbnail(entry.id)
            .map(|image| img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover));
        let version = crate::world_downloads::installer().and_then(|installer| {
            if status.installed {
                installer.installed_version(entry.id)
            } else {
                installer.release(entry.id).map(|release| release.manifest.version.clone())
            }
        });
        let mut details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(card_title(entry.name.to_owned(), version.clone()))
            .child(div().text_size(px(14.)).text_color(rgb(MUTED)).child(text.clone()));
        if let Some(fraction) = line.fraction {
            details = details.child(progress_bar(format!("home-world-progress-{}", entry.id), text, fraction));
        }
        details = details.children(self.manifest_row(entry.id, status, version, worlds, cx));
        if status.incompatible && !status.busy && !(removing && status.error) {
            details = details.child(danger(self.label("Installation failed. Incompatible world (missing init.lua).", cx)));
        } else if status.error && !status.busy && !status.unpublished {
            details = details.child(danger(self.label(failure(removing), cx)));
        }
        details = details.child(self.world_actions(entry, status, cx));
        div()
            .id(SharedString::from(format!("home-world-{}", entry.id)))
            .flex()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(rgb(CARD))
            .children(picture.map(|picture| div().flex_none().size(px(THUMBNAIL)).rounded(px(6.)).overflow_hidden().bg(rgb(0x18181b)).child(picture)))
            .child(details)
    }

    fn world_actions(&self, entry: &Entry, status: &wi::Status, cx: &mut Context<Self>) -> Div {
        let available = crate::world_downloads::installer().is_some();
        let row = div().flex().flex_wrap().gap(px(8.)).justify_end();
        let button = |action: &str| SharedString::from(format!("home-world-{action}-{}", entry.id));
        let id = entry.id;
        match catalog_action(status) {
            CatalogAction::Nothing => row,
            CatalogAction::Cancel => row.child(page_button(button("cancel"), self.label("Cancel", cx), false, false).on_click(cx.listener(
                move |_, _, _, cx| {
                    if let Some(installer) = crate::world_downloads::installer() {
                        installer.cancel(id);
                    }
                    cx.notify();
                },
            ))),
            CatalogAction::Remove => row.child(
                remove_button(button("remove"), self.label("Remove", cx), available)
                    .when(available, |b| b.on_click(Self::ask_removal(Confirm::Catalog(*entry), cx))),
            ),
            action @ (CatalogAction::Install | CatalogAction::Retry) => {
                let install = self.label(if action == CatalogAction::Retry { "Retry" } else { "Install" }, cx);
                row.child(
                    page_button(button("install"), install, true, !available)
                        .when(available, |b| b.on_click(Self::world_action(id, false, cx))),
                )
            }
        }
    }

    /// Personal worlds: each imported world, a running import, its failure
    /// line, then Import ZIP and Import URL.
    fn personal_section(
        &self,
        personal: &[(String, wi::Status)],
        snapshot: &crate::world_downloads::PersonalSnapshot,
        worlds: &Worlds,
        available: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().pt(px(4.)).text_size(px(16.)).child(self.label("Personal worlds", cx)));
        for (id, status) in personal {
            section = section.child(self.personal_card(id, status, snapshot, worlds, cx));
        }
        if let Some(status) = &snapshot.importing {
            let line = progress(&PERSONAL, status);
            let mut text = self.label(line.text, cx);
            if let Some(value) = line.value {
                text = text.replacen("%s", &value, 1);
            }
            let mut row = div().id("home-world-personal-importing")
                .flex().flex_col().gap(px(4.)).p(px(12.)).rounded(px(8.))
                .bg(rgb(CARD)).text_size(px(14.)).text_color(rgb(MUTED))
                .child(text.clone());
            if let Some(fraction) = line.fraction {
                row = row.child(progress_bar("home-world-import-progress".into(), text, fraction));
            } else {
                row = row.role(Role::ProgressIndicator).aria_label(text);
            }
            if can_cancel(status) {
                let cancelling = snapshot.import_cancelling;
                row = row.child(
                    div().flex().justify_end().pt(px(4.)).child(
                        page_button("home-world-personal-cancel", self.label("Cancel", cx), false, cancelling)
                            .when(!cancelling, |b| b.on_click(cx.listener(|_, _, _, cx| {
                                crate::world_downloads::cancel_personal_import();
                                cx.notify();
                            }))),
                    ),
                );
            }
            section = section.child(row);
        }
        if let Some(line) = snapshot.import_error.filter(|_| !snapshot.import_active()) {
            section = section.child(danger(self.label(line, cx)));
        }
        // One import at a time.
        let can_import = available && !snapshot.import_active() && snapshot.removing_personal.is_none();
        section.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .justify_end()
                .child(page_button("home-world-personal-zip", self.label("Import ZIP / tar.zst", cx), false, !can_import)
                    .when(can_import, |b| b.on_click(cx.listener(|ui, _, _, cx| ui.start_import(Source::Zip, cx)))))
                .child(page_button("home-world-personal-url", self.label("Import URL", cx), false, !can_import)
                    .when(can_import, |b| b.on_click(Self::open_url_form(cx)))),
        )
    }

    /// A personal world: its manifest's name and version (its ID until
    /// the manifest reads), thumbnail if it has one, storage, failure line
    /// and Remove.
    fn personal_card(
        &self,
        id: &str,
        status: &wi::Status,
        snapshot: &crate::world_downloads::PersonalSnapshot,
        worlds: &Worlds,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let manifest = crate::world_downloads::installer().and_then(|installer| installer.manifest(id));
        let name = manifest.as_ref().map_or_else(|| id.to_owned(), |manifest| manifest.name.clone());
        let version = manifest.as_ref().map(|manifest| manifest.version.clone());
        let picture = crate::world_downloads::personal_thumbnail(id)
            .map(|image| img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover));
        let line = progress(&PERSONAL, status);
        let mut text = self.label(line.text, cx);
        if let Some(value) = &line.value {
            text = text.replacen("%s", value, 1);
        }
        let mut details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(card_title(name.clone(), version.clone()))
            .child(div().text_size(px(14.)).text_color(rgb(MUTED)).child(text.clone()));
        if let Some(fraction) = line.fraction {
            details = details.child(progress_bar(format!("home-world-personal-progress-{id}"), text, fraction));
        }
        details = details.children(self.manifest_row(id, status, version, worlds, cx));
        if snapshot.personal_error.as_deref() == Some(id) {
            details = details.child(danger(self.label(failure(true), cx)));
        } else if status.incompatible && !status.busy {
            details = details.child(danger(self.label("Installation failed. Incompatible world (missing init.lua).", cx)));
        }
        // An import may replace this world's folder; remove only when idle.
        let idle = !status.busy && snapshot.removing_personal.is_none() && !snapshot.import_active();
        if idle && (status.installed || status.incompatible) {
            let confirm = Confirm::Personal { id: id.to_owned(), name };
            details = details.child(div().flex().justify_end().child(
                remove_button(SharedString::from(format!("home-world-personal-remove-{id}")), self.label("Remove", cx), true)
                    .on_click(Self::ask_removal(confirm, cx)),
            ));
        }
        div()
            .id(SharedString::from(format!("home-world-personal-{id}")))
            .flex()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(rgb(CARD))
            .children(picture.map(|picture| div().flex_none().size(px(THUMBNAIL)).rounded(px(6.)).overflow_hidden().bg(rgb(0x18181b)).child(picture)))
            .child(details)
    }

    /// An installed world's "world.json" disclosure row, and its text when
    /// open. The text wraps, long lines included; the list scrolls it.
    fn manifest_row(&self, id: &str, status: &wi::Status, version: Option<String>, worlds: &Worlds, cx: &mut Context<Self>) -> Option<Div> {
        if !status.installed || status.busy {
            worlds.manifests.borrow_mut().remove(id);
            return None;
        }
        let text = shown_manifest(&worlds.manifests, id, status, version.as_deref());
        let open = text.is_some();
        let owner = id.to_owned();
        let toggle = div()
            .id(SharedString::from(format!("home-world-manifest-{id}")))
            .role(Role::Button)
            .aria_label(MANIFEST_LABEL)
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(px(6.))
            .py(px(4.))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(rgb(MUTED))
            .child(div().flex_none().w(px(12.)).child(if open { "▾" } else { "▸" }))
            .child(MANIFEST_LABEL)
            .on_click(cx.listener(move |ui, _, _, cx| {
                if let Some(worlds) = ui.worlds.as_ref() {
                    let installer = crate::world_downloads::installer();
                    toggle_manifest(&mut worlds.manifests.borrow_mut(), &owner, version.clone(), || {
                        installer.and_then(|installer| installer.manifest_text(&owner))
                    });
                }
                cx.notify();
            }));
        Some(div().flex().flex_col().gap(px(4.)).min_w_0().child(toggle).children(text.map(|text| {
            div()
                .id(SharedString::from(format!("home-world-manifest-text-{id}")))
                .w_full()
                .min_w_0()
                .p(px(8.))
                .rounded(px(6.))
                .bg(rgb(0x18181b))
                .font_family(MANIFEST_FONT)
                .text_size(px(12.))
                .line_height(px(17.))
                .whitespace_normal()
                .child(text)
        })))
    }

    /// Opens the Import URL form with an empty link.
    fn open_url_form(cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |ui: &mut Chooser, _: &ClickEvent, window, cx| {
            if crate::world_downloads::personal_busy() {
                return;
            }
            crate::world_downloads::clear_personal_import_error();
            if let Some(worlds) = ui.worlds.as_mut() {
                worlds.form = Some(UrlForm::default());
            }
            if cfg!(any(target_os = "ios", target_os = "android")) && !window.is_soft_keyboard_visible() {
                window.set_soft_keyboard_visible(true);
            }
            cx.notify();
        })
    }

    /// Import URL in the open form: a valid link closes it. A ZIP link
    /// downloads; a world.json link shows its preview first.
    fn submit_world_url(&mut self, cx: &mut Context<Self>) {
        let Some(worlds) = self.worlds.as_mut() else { return };
        if let Some(form) = worlds.form.as_mut()
            && let Some(challenge_id) = form.password_id
        {
            let password = zeroize::Zeroizing::new(std::mem::take(&mut form.field.text));
            form.field.wipe();
            worlds.form = None;
            self.start_import(Source::Unlock(challenge_id, password), cx);
            return;
        }
        if crate::world_downloads::personal_busy() {
            return;
        }
        let Some(url) = worlds.form.as_mut().and_then(UrlForm::submit) else {
            cx.notify();
            return;
        };
        worlds.form = None;
        self.start_import(Source::Url(url), cx);
    }

    /// Install in a world.json preview: downloads its ZIP and installs it.
    fn install_world_preview(&mut self, cx: &mut Context<Self>) {
        if self.worlds.is_none() {
            return;
        }
        self.start_import(Source::Preview, cx);
    }

    /// Imports a personal world from the picked ZIP, a link or a confirmed
    /// preview, off the UI thread. The installer reports the world's ID; a
    /// world.json link reports its preview instead, for confirmation.
    fn start_import(&mut self, source: Source, cx: &mut Context<Self>) {
        let Some(installer) = crate::world_downloads::installer() else { return };
        if self.worlds.is_none() { return; }
        enum Started {
            Unlock(crate::world_downloads::Challenge, zeroize::Zeroizing<String>),
            Zip,
            Url(String),
            Preview(wi::Preview),
        }
        let (job_id, installer, started, failed) = match source {
            Source::Unlock(challenge_id, password) => {
                let Some((job_id, installer, challenge)) =
                    crate::world_downloads::begin_personal_unlock(challenge_id, installer)
                else {
                    return;
                };
                (job_id, installer, Started::Unlock(challenge, password), ZIP_FAILED)
            }
            Source::Preview => {
                let Some((job_id, installer, pending)) =
                    crate::world_downloads::begin_personal_preview_install(installer)
                else {
                    return;
                };
                (job_id, installer, Started::Preview(pending.preview.clone()), URL_FAILED)
            }
            Source::Zip => {
                let Some((job_id, installer)) = crate::world_downloads::begin_personal_import(installer) else {
                    return;
                };
                (job_id, installer, Started::Zip, ZIP_FAILED)
            }
            Source::Url(url) => {
                let Some((job_id, installer)) = crate::world_downloads::begin_personal_import(installer) else {
                    return;
                };
                (job_id, installer, Started::Url(url), URL_FAILED)
            }
        };
        let picker = matches!(started, Started::Zip).then(|| cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: None,
        }));
        cx.notify();
        cx.spawn(async move |_, cx| {
            // `None`: the picker was cancelled, so nothing failed.
            let mut picked = None;
            let result: Option<std::io::Result<wi::Prepared>> = match (started, picker) {
                (Started::Unlock(challenge, password), _) => {
                    picked = challenge.picked;
                    Some(cx.background_executor().spawn(async move {
                        installer.unlock(challenge.archive, &password, validate).map(wi::Prepared::Installed)
                    }).await)
                }
                (Started::Url(url), _) => Some(cx.background_executor().spawn(async move {
                    installer.prepare_url(&url, validate)
                }).await),
                (Started::Preview(preview), _) => Some(cx.background_executor().spawn(async move {
                    installer.install_preview(&preview, validate).map(wi::Prepared::Installed)
                }).await),
                (Started::Zip, Some(picker)) => match picker.await {
                    Ok(Ok(None)) => None,
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                        let path = paths.remove(0);
                        picked = Some(crate::world_downloads::Picked(path.clone()));
                        Some(cx.background_executor().spawn(async move {
                            installer.import_zip(&path, validate).map(wi::Prepared::Installed)
                        }).await)
                    }
                    Ok(Ok(Some(_))) => Some(Err(std::io::Error::other("Pick one world ZIP"))),
                    Ok(Err(error)) => Some(Err(std::io::Error::other(error.to_string()))),
                    Err(_) => Some(Err(std::io::Error::other("The file picker closed"))),
                },
                (Started::Zip, None) => Some(Err(std::io::Error::other("No file picker"))),
            };
            let result = match result {
                Some(Err(error)) => match error.downcast::<wi::LockedArchive>() {
                    Ok(archive) => {
                        crate::world_downloads::request_personal_password(
                            job_id,
                            crate::world_downloads::Challenge { archive, picked },
                        );
                        cx.update(|cx| notify_worlds(cx, None));
                        return;
                    }
                    Err(error) => Some(Err(error)),
                },
                other => other,
            };
            if let Some(Err(error)) = &result
                && error.kind() != std::io::ErrorKind::Interrupted
            {
                // The dialog shows a short line; keep the cause in the log.
                eprintln!("[worlds] Import failed: {error}");
            }
            let installed_id = match result {
                Some(Ok(wi::Prepared::Installed(id))) => {
                    crate::world_downloads::finish_personal_import(job_id, None);
                    Some(id)
                }
                Some(Ok(wi::Prepared::Preview(preview))) => {
                    let image = preview.thumbnail.as_deref().and_then(crate::world_downloads::preview_thumbnail);
                    crate::world_downloads::finish_personal_preview(
                        job_id,
                        crate::world_downloads::PendingPreview { preview, image },
                    );
                    None
                }
                Some(Err(error)) if error.kind() == std::io::ErrorKind::Interrupted => {
                    crate::world_downloads::finish_personal_import(job_id, None);
                    None
                }
                Some(Err(error)) => {
                    crate::world_downloads::finish_personal_import(job_id, Some(import_failure(&error, failed)));
                    None
                }
                None => {
                    crate::world_downloads::finish_personal_import(job_id, None);
                    None
                }
            };
            if let Some(id) = &installed_id {
                cx.update(|cx| worlds_changed(id, cx));
            }
            cx.update(|cx| notify_worlds(cx, installed_id.as_deref()));
        }).detach();
    }

    /// Deletes a personal world's folder off the UI thread.
    fn remove_personal_world(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(installer) = crate::world_downloads::installer() else { return };
        let Some(worlds) = self.worlds.as_mut() else { return };
        if !crate::world_downloads::begin_personal_removal(id.clone()) {
            worlds.confirm = None;
            cx.notify();
            return;
        }
        worlds.confirm = None;
        worlds.manifests.get_mut().remove(&id);
        cx.spawn(async move |_, cx| {
            let job = id.clone();
            let removed = cx.background_executor().spawn(async move { installer.remove_custom(&job) }).await;
            if let Err(error) = &removed {
                eprintln!("[worlds] Removal failed: {error}");
            }
            let removed = removed.is_ok();
            crate::world_downloads::finish_personal_removal(&id, removed);
            if removed {
                cx.update(|cx| worlds_changed(&id, cx));
            }
            cx.update(|cx| notify_worlds(cx, removed.then_some(id.as_str())));
        }).detach();
        cx.notify();
    }

    /// Confirm removal before deleting local files.
    fn ask_removal(confirm: Confirm, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |ui: &mut Chooser, _: &ClickEvent, _, cx| {
            if let Some(worlds) = ui.worlds.as_mut() {
                worlds.confirm = Some(confirm.clone());
            }
            cx.notify();
        })
    }

    fn world_action(id: &'static str, remove: bool, cx: &mut Context<Self>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(
            move |ui: &mut Chooser, _: &ClickEvent, _, cx| {
                if let Some(installer) = crate::world_downloads::installer() {
                    let was_installed = installer.status(id).installed;
                    if remove { installer.remove(id); } else { installer.install(id); }
                    // The dialog may close before the worker completes.
                    cx.spawn(async move |_, cx| {
                        while installer.status(id).busy {
                            cx.background_executor().timer(PROGRESS_TICK).await;
                        }
                        if installer.status(id).installed == was_installed {
                            return;
                        }
                        cx.update(|cx| worlds_changed(id, cx));
                    }).detach();
                }
                if let Some(worlds) = ui.worlds.as_mut() {
                    worlds.confirm = None;
                    // Removal or reinstall replaces the files the row showed.
                    worlds.manifests.get_mut().remove(id);
                }
                cx.notify();
            }
        )
    }

    /// The Import URL form: its title, the link field and any error line.
    /// Import URL is the only action that downloads.
    fn world_url_form(&self, form: &UrlForm, window: &Window, cx: &mut Context<Self>) -> Div {
        let secret = form.is_password();
        let hint = self.label(if secret { "Password" } else { URL_HINT }, cx);
        let field = line_edit("home-world-url-field", &form.field, hint.clone(), secret, true, &form.scroll, &form.bounds, window);
        let hit = line_hit(&form.field.text, secret, &form.scroll, &form.bounds);
        let target = if secret { Typing::WorldPassword } else { Typing::WorldUrl };
        let field = text_box::mouse(field, target, Some(&form.field), secret, hit, cx)
            .flex_none()
            .role(Role::TextInput)
            .aria_label(hint)
            .on_click(cx.listener(|_, _, window, cx| {
                if cfg!(any(target_os = "ios", target_os = "android")) && !window.is_soft_keyboard_visible() {
                    window.set_soft_keyboard_visible(true);
                }
                cx.notify();
            }));
        let mut panel = div()
            .w(px(460.))
            .max_w_full()
            .m(px(16.))
            .p(px(16.))
            .rounded(px(8.))
            .bg(rgb(0x24252b))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex_none().text_size(px(18.)).whitespace_normal().child(self.label(if secret { "ZIP password" } else { URL_TITLE }, cx)))
            .child(field);
        if let Some(error) = form.error {
            panel = panel.child(danger(self.label(error, cx)).flex_none());
        }
        let actions = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .justify_end()
            .child(page_button("home-world-url-cancel", self.label("Cancel", cx), false, false).on_click(cx.listener(
                |ui, _, _, cx| {
                    if let Some(worlds) = ui.worlds.as_mut()
                        && let Some(form) = worlds.form.take()
                        && let Some(id) = form.password_id
                    {
                        crate::world_downloads::cancel_personal_password(id);
                    }
                    cx.notify();
                },
            )))
            .child(page_button("home-world-url-import", self.label(if secret { "Install" } else { "Import URL" }, cx), true, false).on_click(
                cx.listener(|ui, _, _, cx| ui.submit_world_url(cx)),
            ));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .child(panel.child(actions))
    }

    /// A world.json link's preview: thumbnail, name, version and download
    /// size. Nothing downloads until Install.
    fn world_preview(&self, pending: &crate::world_downloads::PendingPreview, cx: &mut Context<Self>) -> Div {
        let release = &pending.preview.release;
        let size = self.label("Download size: %s", cx).replacen("%s", &crate::world_downloads::size(release.size), 1);
        let picture = pending.image.clone().map(|image| {
            div()
                .flex_none()
                .size(px(THUMBNAIL))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(rgb(0x18181b))
                .child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover))
        });
        let details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(card_title(release.manifest.name.clone(), Some(release.manifest.version.clone())))
            .child(div().text_size(px(14.)).text_color(rgb(MUTED)).child(size));
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .justify_end()
            .child(page_button("home-world-preview-cancel", self.label("Cancel", cx), false, false).on_click(cx.listener(
                |_, _, _, cx| {
                    crate::world_downloads::dismiss_personal_preview();
                    cx.notify();
                },
            )))
            .child(page_button("home-world-preview-install", self.label("Install", cx), true, false).on_click(
                cx.listener(|ui, _, _, cx| ui.install_world_preview(cx)),
            ));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("home-world-preview")
                    .w(px(460.))
                    .max_w_full()
                    .m(px(16.))
                    .p(px(16.))
                    .rounded(px(8.))
                    .bg(rgb(0x24252b))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(div().flex().gap(px(12.)).children(picture).child(details))
                    .child(actions),
            )
    }

    fn world_confirm(&self, confirm: Confirm, cx: &mut Context<Self>) -> Div {
        let name = match &confirm {
            Confirm::Catalog(entry) => entry.name.to_owned(),
            Confirm::Personal { name, .. } => name.clone(),
        };
        let question = self.label("Remove %s from this device?", cx).replacen("%s", &name, 1);
        let action = remove_button("home-world-confirm", self.label("Remove", cx), true);
        let action = match confirm {
            Confirm::Catalog(entry) => action.on_click(Self::world_action(entry.id, true, cx)),
            Confirm::Personal { id, .. } => action.on_click(cx.listener(move |ui, _, _, cx| ui.remove_personal_world(id.clone(), cx))),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(400.))
                    .max_w_full()
                    .m(px(16.))
                    .p(px(16.))
                    .rounded(px(8.))
                    .bg(rgb(0x24252b))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(div().whitespace_normal().child(question))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(12.))
                            .justify_end()
                            .child(page_button("home-world-confirm-cancel", self.label("Cancel", cx), false, false).on_click(
                                cx.listener(|ui, _, _, cx| {
                                    if let Some(worlds) = ui.worlds.as_mut() {
                                        worlds.confirm = None;
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(action),
                    ),
            )
    }
}

fn remove_button(id: impl Into<ElementId>, label: String, enabled: bool) -> Stateful<Div> {
    let ink = if enabled { gpui::white() } else { Hsla::from(rgb(0x838c99)) };
    crate::rename::chrome::button_face_scaled(id, enabled, false, 1., Some(DANGER))
        .aria_label(label.clone())
        .h(px(48.))
        .gap(px(6.))
        .child(svg().path("trash-2.svg").size(px(16.)).flex_none().text_color(ink))
        .child(label)
}

/// A red failure line.
fn danger(text: String) -> Div {
    div().text_size(px(13.)).text_color(rgb(DANGER)).whitespace_normal().child(text)
}

fn progress_bar(id: String, label: String, fraction: f32) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .role(Role::ProgressIndicator)
        .aria_label(label)
        .h(px(6.))
        .w_full()
        .rounded(px(3.))
        .bg(rgb(0x3f3f46))
        .child(div().h_full().w(relative(fraction)).rounded(px(3.)).bg(rgb(ACCENT)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorldsKeyOp {
    Ignore,
    Close,
    SubmitForm,
    InstallPreview,
    EditForm,
}

fn worlds_key_op(
    key: &str,
    action: graffitty_client_core::input::KeyAction,
    has_form: bool,
    has_preview: bool,
) -> WorldsKeyOp {
    use graffitty_client_core::input::KeyAction;
    if action == KeyAction::Release {
        return WorldsKeyOp::Ignore;
    }
    match key {
        "escape" => if action == KeyAction::Press { WorldsKeyOp::Close } else { WorldsKeyOp::Ignore },
        "enter" => {
            if action != KeyAction::Press {
                WorldsKeyOp::Ignore
            } else if has_form {
                WorldsKeyOp::SubmitForm
            } else if has_preview {
                WorldsKeyOp::InstallPreview
            } else {
                WorldsKeyOp::Ignore
            }
        }
        _ if has_form => WorldsKeyOp::EditForm,
        _ => WorldsKeyOp::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::{BAD_URL, CatalogAction, INCOMPATIBLE, URL_FAILED, UrlForm, ZIP_FAILED, catalog_action, import_failure, reselect, web_zip};
    use crate::text_box::{self, TextBox};
    use graffitty_world_installer::{Stage, Status};

    /// Reinstalling or removing a world keeps the window's preset while the
    /// world still has it, else its default preset, else the default world.
    #[test]
    fn a_changed_world_keeps_its_preset_or_falls_back() {
        let installed = |presets: &'static [&'static str]| {
            move |path: &str| -> Option<&'static str> {
                let (base, preset) = path.split_once('/').unwrap_or((path, presets.first().copied().unwrap_or("")));
                (base == "bistro").then(|| presets.iter().copied().find(|&p| p == preset)).flatten()
            }
        };
        assert_eq!(reselect("bistro/night", "bistro", installed(&["day", "night"])), "night", "the preset remains");
        assert_eq!(reselect("bistro/night", "bistro", installed(&["day"])), "day", "its default preset");
        assert_eq!(reselect("bistro", "bistro", installed(&["day", "night"])), "day", "a plain ID is the default preset");
        assert_eq!(reselect("bistro/night", "bistro", installed(&[])), "", "a removed world leaves for the default");
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn reselect_with_select_world_never_hijacks_a_removed_preset_to_a_same_named_world() {
        use crate::framing::{World, select_world};
        let preset_removed = [World::Flat2D, World::Preset("bistro", "day"), World::Custom("night")];
        assert_eq!(
            reselect("bistro/night", "bistro", |path| select_world(&preset_removed, path)),
            World::Preset("bistro", "day"),
        );
        let world_removed = [World::Flat2D, World::Custom("night")];
        assert_eq!(
            reselect("bistro/night", "bistro", |path| select_world(&world_removed, path)),
            World::Flat2D,
        );
    }

    #[test]
    fn only_an_explicit_https_link_downloads() {
        for url in ["https://example.com/world.zip", "HTTPS://example.com/w.zip"] {
            assert!(web_zip(url), "{url}");
        }
        for url in ["", "https://", "http://example.com/w.zip", "file:///w.zip", "example.com/w.zip", "https://a b/w.zip", "ftp://x"] {
            assert!(!web_zip(url), "{url:?} never downloads");
        }
    }

    #[test]
    fn the_url_form_takes_only_a_link_and_shows_why_it_refuses() {
        let mut form = UrlForm::default();
        assert_eq!(form.submit(), None, "An empty form never downloads");
        assert_eq!(form.error, Some(BAD_URL));
        form.field = TextBox::new("http://example.com/w.zip".into());
        assert_eq!(form.submit(), None);
        form.field = TextBox::new("  https://example.com/w.zip ".into());
        assert_eq!(form.submit().as_deref(), Some("https://example.com/w.zip"));
    }

    #[test]
    fn a_world_json_link_is_a_link_too() {
        assert!(web_zip("https://example.com/harbor/world.json"));
        let mut form = UrlForm::default();
        form.field = TextBox::new("https://example.com/harbor/world.json".into());
        assert_eq!(form.submit().as_deref(), Some("https://example.com/harbor/world.json"));
    }

    /// Reopening the dialog restores a pending password prompt with an empty
    /// field, never leaking text typed in a previous dialog, and retry prompts
    /// replace the form with the mismatch error.
    #[test]
    fn reopened_dialog_restores_password_prompt_without_stale_password() {
        let mut first = super::Worlds::default();
        first.sync_password_form(Some((1, false)));
        {
            let form = first.form.as_mut().expect("password form opens");
            assert!(form.is_password());
            assert!(form.field.text.is_empty());
            assert_eq!(form.error, None);
            form.field = TextBox::new("typed-secret".into());
        }
        // Repaints for the same challenge never wipe active typing.
        first.sync_password_form(Some((1, false)));
        assert_eq!(first.form.as_ref().unwrap().field.text, "typed-secret");
        drop(first);

        // Reopening for the same pending challenge starts with an empty password field.
        let mut reopened = super::Worlds::default();
        reopened.sync_password_form(Some((1, false)));
        {
            let form = reopened.form.as_ref().expect("reopened dialog restores prompt");
            assert!(form.is_password());
            assert!(form.field.text.is_empty(), "never leaks password text across dialogs");
            assert_eq!(form.error, None);
        }

        // A retry challenge gets a new ID, fresh empty field, and error line.
        reopened.form.as_mut().unwrap().field = TextBox::new("wrong-pass".into());
        reopened.sync_password_form(Some((2, true)));
        {
            let form = reopened.form.as_ref().expect("retry prompt opens");
            assert_eq!(form.password_id, Some(2));
            assert!(form.field.text.is_empty());
            assert_eq!(form.error, Some(super::BAD_PASSWORD));
        }

        // Clearing the challenge closes a password form, but leaves a plain URL form intact.
        reopened.sync_password_form(None);
        assert!(reopened.form.is_none());
        reopened.form = Some(UrlForm::default());
        reopened.sync_password_form(None);
        assert!(reopened.form.as_ref().is_some_and(|form| !form.is_password()));
    }

    #[test]
    fn an_import_for_another_graffitty_version_says_so() {
        let unsupported = std::io::Error::new(std::io::ErrorKind::Unsupported, "manifest");
        assert_eq!(import_failure(&unsupported, ZIP_FAILED), INCOMPATIBLE);
        assert_eq!(import_failure(&unsupported, URL_FAILED), INCOMPATIBLE);
        let other = std::io::Error::other("network");
        assert_eq!(import_failure(&other, ZIP_FAILED), ZIP_FAILED);
        assert_eq!(import_failure(&other, URL_FAILED), URL_FAILED);
    }

    #[test]
    fn a_catalog_world_only_installs_stops_or_removes() {
        let idle = Status::default();
        assert_eq!(catalog_action(&idle), CatalogAction::Install);
        assert_eq!(catalog_action(&Status { error: true, ..idle }), CatalogAction::Retry);
        assert_eq!(catalog_action(&Status { installed: true, ..idle }), CatalogAction::Remove);
        assert_eq!(catalog_action(&Status { incompatible: true, ..idle }), CatalogAction::Remove);
        let downloading = Status { busy: true, stage: Stage::Downloading, ..idle };
        assert_eq!(catalog_action(&downloading), CatalogAction::Cancel);
        let installing = Status { busy: true, stage: Stage::Installing, ..idle };
        assert_eq!(catalog_action(&installing), CatalogAction::Nothing, "Atomic install step cannot be cancelled");
        let removing = Status { busy: true, installed: true, stage: Stage::Removing, ..idle };
        assert_eq!(catalog_action(&removing), CatalogAction::Nothing, "Removal cannot be stopped");
    }

    #[test]
    fn catalog_refresh_on_open_preserves_explicit_failures() {
        use super::should_refresh_catalog;
        let idle = Status::default();
        assert!(should_refresh_catalog(&idle));
        assert!(should_refresh_catalog(&Status { installed: true, ..idle }));
        assert!(should_refresh_catalog(&Status { unpublished: true, ..idle }));
        assert!(should_refresh_catalog(&Status { unpublished: true, error: true, ..idle }));
        assert!(!should_refresh_catalog(&Status { error: true, ..idle }));
        assert!(!should_refresh_catalog(&Status { installed: true, error: true, ..idle }));
        assert!(!should_refresh_catalog(&Status { busy: true, stage: Stage::Downloading, ..idle }));
    }

    #[test]
    fn a_world_json_row_reads_only_when_opened() {
        use super::{ManifestCard, toggle_manifest};
        let mut cards = std::collections::BTreeMap::new();
        let mut reads = 0;
        let json = "{\n  \"id\": \"harbor\"\n}\n";
        assert!(toggle_manifest(&mut cards, "harbor", Some("1.0.0".into()), || { reads += 1; Some(json.into()) }));
        assert_eq!(cards["harbor"], ManifestCard { version: Some("1.0.0".into()), text: json.into() }, "raw text, unchanged");
        assert!(!toggle_manifest(&mut cards, "harbor", Some("1.0.0".into()), || { reads += 1; None }));
        assert!(cards.is_empty());
        assert_eq!(reads, 1, "closing reads nothing");
        assert!(!toggle_manifest(&mut cards, "harbor", None, || None), "an unreadable manifest stays closed");
        assert!(cards.is_empty());
        assert!(super::Worlds::default().manifests.borrow().is_empty(), "every row starts closed");
    }

    #[test]
    fn an_open_world_json_row_closes_once_its_world_changes() {
        use super::{ManifestCard, shown_manifest};
        let open = || {
            let card = ManifestCard { version: Some("1.0.0".into()), text: "{}".into() };
            std::cell::RefCell::new(std::collections::BTreeMap::from([("harbor".to_owned(), card)]))
        };
        let installed = Status { installed: true, ..Status::default() };
        let cards = open();
        assert_eq!(shown_manifest(&cards, "harbor", &installed, Some("1.0.0")).as_deref(), Some("{}"));
        assert_eq!(shown_manifest(&cards, "moon", &installed, Some("1.0.0")), None);
        assert_eq!(cards.borrow().len(), 1, "another world's row is not this one");
        let changes = [
            (Status::default(), Some("1.0.0")),
            (Status { busy: true, stage: Stage::Removing, ..installed }, Some("1.0.0")),
            (installed, Some("1.1.0")),
            (installed, None),
        ];
        for (status, version) in changes {
            let cards = open();
            assert_eq!(shown_manifest(&cards, "harbor", &status, version), None, "{status:?} {version:?}");
            assert!(cards.borrow().is_empty(), "the stale text is dropped");
        }
    }

    #[test]
    fn worlds_key_op_guards_repeat_escape_and_enter_while_allowing_form_editing() {
        use super::{WorldsKeyOp, worlds_key_op};
        use graffitty_client_core::input::KeyAction;

        assert_eq!(worlds_key_op("escape", KeyAction::Press, true, false), WorldsKeyOp::Close);
        assert_eq!(worlds_key_op("escape", KeyAction::Press, false, false), WorldsKeyOp::Close);
        assert_eq!(worlds_key_op("escape", KeyAction::Repeat, true, false), WorldsKeyOp::Ignore);
        assert_eq!(worlds_key_op("escape", KeyAction::Repeat, false, false), WorldsKeyOp::Ignore);
        assert_eq!(worlds_key_op("escape", KeyAction::Release, true, false), WorldsKeyOp::Ignore);

        assert_eq!(worlds_key_op("enter", KeyAction::Press, true, false), WorldsKeyOp::SubmitForm);
        assert_eq!(worlds_key_op("enter", KeyAction::Repeat, true, false), WorldsKeyOp::Ignore);
        assert_eq!(worlds_key_op("enter", KeyAction::Release, true, false), WorldsKeyOp::Ignore);
        assert_eq!(worlds_key_op("enter", KeyAction::Press, false, true), WorldsKeyOp::InstallPreview);
        assert_eq!(worlds_key_op("enter", KeyAction::Repeat, false, true), WorldsKeyOp::Ignore);
        assert_eq!(worlds_key_op("enter", KeyAction::Press, false, false), WorldsKeyOp::Ignore);

        assert_eq!(worlds_key_op("backspace", KeyAction::Press, true, false), WorldsKeyOp::EditForm);
        assert_eq!(worlds_key_op("backspace", KeyAction::Repeat, true, false), WorldsKeyOp::EditForm);
        assert_eq!(worlds_key_op("backspace", KeyAction::Release, true, false), WorldsKeyOp::Ignore);
        assert_eq!(worlds_key_op("backspace", KeyAction::Press, false, false), WorldsKeyOp::Ignore);
    }
}
