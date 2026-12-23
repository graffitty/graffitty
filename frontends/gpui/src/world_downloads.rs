//! Keep installs alive across settings dialogs and separate from Graffitty
//! packs.
use graffitty_world_installer::Installer;
use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard, OnceLock},
};

pub(crate) fn directory() -> Option<PathBuf> {
    Some(crate::commands::platform_dirs().data?.join("worlds/bevy"))
}

pub(crate) fn installer() -> Option<&'static Installer> {
    static INSTALLER: OnceLock<Installer> = OnceLock::new();
    let root = directory()?;
    Some(INSTALLER.get_or_init(|| Installer::new(root)))
}

/// Custom worlds imported into the managed folder, as `World::Custom` IDs.
/// Listing names never executes scripts. Opening a world runs its restricted init.lua.
pub(crate) fn custom_worlds() -> Vec<&'static str> {
    let ids = installer().map(Installer::custom_ids).unwrap_or_default();
    custom_ids(ids, graffitty_world_installer::custom_id)
}

/// `ids` that `custom` accepts, sorted once each, each a `'static` copy.
fn custom_ids(ids: Vec<String>, custom: fn(&str) -> bool) -> Vec<&'static str> {
    let mut ids: Vec<_> = ids.iter().filter(|id| custom(id)).map(|id| intern(id)).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// One `'static` copy per distinct ID, as `World::Custom` needs. Imports
/// are few, so the set stays small for the app's lifetime.
fn intern(id: &str) -> &'static str {
    use std::{collections::BTreeSet, sync::Mutex};
    static IDS: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut ids = IDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&known) = ids.get(id) {
        return known;
    }
    let id: &'static str = Box::leak(id.to_owned().into_boxed_str());
    ids.insert(id);
    id
}

use gpui::{Image, ImageFormat};
use graffitty_world_installer::{self as wi, Entry, Stage};
use std::sync::Arc;
/// One stage's line: its catalog text, the value for its `%s`, and the
/// bar's fraction when the total is known.
#[derive(Debug, PartialEq)]
pub(crate) struct Progress {
    pub(crate) text: &'static str,
    pub(crate) value: Option<String>,
    pub(crate) fraction: Option<f32>,
}

pub(crate) fn size(bytes: u64) -> String {
    const MIB: f64 = 1024. * 1024.;
    let mib = bytes as f64 / MIB;
    if mib >= 1024. {
        format!("{:.2} GiB", mib / 1024.)
    } else {
        format!("{mib:.1} MiB")
    }
}

/// Done so far, and of how much when known.
fn amount(status: &wi::Status) -> (String, Option<f32>) {
    if status.total_bytes == 0 {
        return (size(status.bytes), None);
    }
    let fraction = (status.bytes as f64 / status.total_bytes as f64).clamp(0., 1.) as f32;
    let percent = (fraction * 100.).floor() as u32;
    (
        format!(
            "{} / {} · {percent}%",
            size(status.bytes),
            size(status.total_bytes)
        ),
        Some(fraction),
    )
}

pub(crate) fn progress(entry: &Entry, status: &wi::Status) -> Progress {
    let line = |text, value: Option<String>| Progress {
        text,
        value,
        fraction: None,
    };
    match status.stage {
        Stage::Idle if status.incompatible => line("Storage used: %s", Some(size(status.bytes))),
        Stage::Idle if status.installed => line("Installed · %s", Some(size(status.bytes))),
        // The catalog's size is 0 until its release is published.
        Stage::Idle if status.unpublished => line("The latest release has no mobile world package.", None),
        Stage::Idle if entry.download_bytes > 0 => {
            line("Download size: %s", Some(size(entry.download_bytes)))
        }
        Stage::Idle => line("Not installed", None),
        Stage::Checking => line("Checking release…", None),
        Stage::Downloading | Stage::Extracting => {
            let (value, fraction) = amount(status);
            let text = if matches!(status.stage, Stage::Downloading) {
                "Downloading %s"
            } else {
                "Extracting %s"
            };
            Progress {
                text,
                value: Some(value),
                fraction,
            }
        }
        Stage::Verifying if status.total_bytes > 0 && status.bytes < status.total_bytes => {
            let (value, fraction) = amount(status);
            Progress {
                text: "Verifying %s",
                value: Some(value),
                fraction,
            }
        }
        Stage::Verifying => line("Verifying download…", None),
        Stage::Installing => line("Installing…", None),
        Stage::Removing => line("Removing…", None),
    }
}

/// Each install has its own manifest Arc, even when the ID is reused.
pub(crate) fn personal_thumbnail(id: &str) -> Option<Arc<Image>> {
    use std::{cell::RefCell, collections::HashMap, sync::Weak};
    type Cached = (Weak<wi::Manifest>, Option<Arc<Image>>);
    thread_local! {
        static CACHE: RefCell<HashMap<String, Cached>> = RefCell::new(HashMap::new());
    }
    let installer = installer()?;
    let manifest = installer.manifest(id)?;
    let key = Arc::downgrade(&manifest);
    CACHE.with_borrow_mut(|cache| {
        if let Some((known, image)) = cache.get(id)
            && known.ptr_eq(&key)
        {
            return image.clone();
        }
        cache.retain(|_, (known, _)| known.strong_count() > 0);
        let path = installer.custom_folder(id)?.join(&manifest.thumbnail);
        let image = read_thumbnail(&path);
        cache.insert(id.to_owned(), (key, image.clone()));
        image
    })
}

/// Thumbnails larger than this are skipped, wherever they come from.
const THUMBNAIL_MAX_BYTES: u64 = 4 << 20;

/// A personal world's thumbnail file: a regular file, never a link.
fn read_thumbnail(path: &std::path::Path) -> Option<Arc<Image>> {
    use std::io::Read;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > THUMBNAIL_MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(THUMBNAIL_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    decode_thumbnail(bytes)
}

/// A JPEG, PNG or WebP image within the size and pixel limits.
fn decode_thumbnail(bytes: Vec<u8>) -> Option<Arc<Image>> {
    if bytes.len() as u64 > THUMBNAIL_MAX_BYTES {
        return None;
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok()?;
    let format = match reader.format()? {
        image::ImageFormat::Jpeg => ImageFormat::Jpeg,
        image::ImageFormat::Png => ImageFormat::Png,
        image::ImageFormat::WebP => ImageFormat::Webp,
        _ => return None,
    };
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 4096 * 4096 {
        return None;
    }
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

/// A thumbnail from outside the installer, such as an import preview.
pub(crate) fn preview_thumbnail(bytes: &[u8]) -> Option<Arc<Image>> {
    if bytes.len() as u64 > THUMBNAIL_MAX_BYTES {
        return None;
    }
    decode_thumbnail(bytes.to_vec())
}

/// A catalog world's thumbnail, decoded once per byte buffer the installer
/// hands out.
pub(crate) fn catalog_thumbnail(id: &str) -> Option<Arc<Image>> {
    thread_local! {
        static CACHE: std::cell::RefCell<ByteCache> = Default::default();
    }
    let bytes = installer()?.catalog_thumbnail(id)?;
    CACHE.with_borrow_mut(|cache| cached_thumbnail(cache, id, &bytes))
}

type ByteCache = std::collections::HashMap<String, (std::sync::Weak<Vec<u8>>, Option<Arc<Image>>)>;

/// The image decoded from this very `bytes` buffer, decoding a new buffer.
/// Entries whose buffer the installer dropped are forgotten.
fn cached_thumbnail(cache: &mut ByteCache, id: &str, bytes: &Arc<Vec<u8>>) -> Option<Arc<Image>> {
    let key = Arc::downgrade(bytes);
    if let Some((known, image)) = cache.get(id)
        && known.ptr_eq(&key)
    {
        return image.clone();
    }
    cache.retain(|_, (known, _)| known.strong_count() > 0);
    let image = preview_thumbnail(bytes);
    cache.insert(id.to_owned(), (key, image.clone()));
    image
}

/// Only an active install or release check for an uninstalled world may be
/// cancelled here; removal and the final atomic install step run to completion.
pub(crate) fn can_cancel(status: &wi::Status) -> bool {
    status.busy
        && !status.installed
        && !status.incompatible
        && !matches!(status.stage, Stage::Installing | Stage::Removing)
}

/// The failed job's line: a removal asked for here, or a release check or download.
pub(crate) fn failure(removing: bool) -> &'static str {
    if removing {
        "Could not remove world."
    } else {
        "World download unavailable."
    }
}

/// The native picker hands us a private copy on mobile. Its lifetime spans retries.
pub(crate) struct Picked(pub(crate) PathBuf);

impl Drop for Picked {
    fn drop(&mut self) {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = std::fs::remove_file(&self.0);
        #[cfg(target_os = "android")]
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

/// An encrypted personal archive waiting for its password. Dropping it
/// releases any staged download and mobile picker copy.
pub(crate) struct Challenge {
    pub(crate) archive: wi::LockedArchive,
    pub(crate) picked: Option<Picked>,
}

/// A world.json link's preflight, waiting for Install. Its thumbnail is
/// decoded once, so a repaint copies no image bytes.
pub(crate) struct PendingPreview {
    pub(crate) preview: wi::Preview,
    pub(crate) image: Option<Arc<Image>>,
}

struct PendingPassword<C> {
    id: u64,
    retry: bool,
    challenge: C,
}

enum ImportPhase<C> {
    Idle,
    Running {
        job_id: u64,
        progress: wi::ImportProgress,
    },
    Password(PendingPassword<C>),
    Preview(Arc<PendingPreview>),
}

/// Read-only view of personal world background work for the open dialog.
pub(crate) struct PersonalSnapshot {
    pub(crate) importing: Option<wi::Status>,
    pub(crate) import_cancelling: bool,
    /// Pending password challenge `(id, retry)`. Password text is never stored here.
    pub(crate) password: Option<(u64, bool)>,
    pub(crate) preview: Option<Arc<PendingPreview>>,
    pub(crate) import_error: Option<&'static str>,
    pub(crate) removing_personal: Option<String>,
    pub(crate) personal_error: Option<String>,
}

impl PersonalSnapshot {
    pub(crate) fn import_active(&self) -> bool {
        self.importing.is_some() || self.password.is_some() || self.preview.is_some()
    }
}

/// Process-wide owner of personal world imports and removals so closing and
/// reopening the Install Worlds dialog keeps progress, pending prompts and
/// errors intact while preventing duplicate jobs.
struct PersonalState<C = Challenge> {
    next_id: u64,
    phase: ImportPhase<C>,
    import_error: Option<&'static str>,
    removing_personal: Option<String>,
    personal_error: Option<String>,
}

impl<C> PersonalState<C> {
    const fn new() -> Self {
        Self {
            next_id: 1,
            phase: ImportPhase::Idle,
            import_error: None,
            removing_personal: None,
            personal_error: None,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    fn busy(&self) -> bool {
        !matches!(self.phase, ImportPhase::Idle) || self.removing_personal.is_some()
    }

    fn has_preview(&self) -> bool {
        matches!(self.phase, ImportPhase::Preview(_))
    }

    fn snapshot(&self) -> PersonalSnapshot {
        let (importing, import_cancelling, password, preview) = match &self.phase {
            ImportPhase::Idle => (None, false, None, None),
            ImportPhase::Running { progress, .. } => {
                (Some(progress.status()), progress.is_cancelled(), None, None)
            }
            ImportPhase::Password(pending) => (None, false, Some((pending.id, pending.retry)), None),
            ImportPhase::Preview(pending) => (None, false, None, Some(pending.clone())),
        };
        PersonalSnapshot {
            importing,
            import_cancelling,
            password,
            preview,
            import_error: self.import_error,
            removing_personal: self.removing_personal.clone(),
            personal_error: self.personal_error.clone(),
        }
    }

    fn begin_import<T>(&mut self, track: impl FnOnce() -> (T, wi::ImportProgress)) -> Option<(u64, T)> {
        if self.busy() {
            return None;
        }
        let (token, progress) = track();
        let job_id = self.alloc_id();
        self.phase = ImportPhase::Running { job_id, progress };
        self.import_error = None;
        self.personal_error = None;
        Some((job_id, token))
    }

    fn begin_unlock<T>(
        &mut self,
        challenge_id: u64,
        track: impl FnOnce() -> (T, wi::ImportProgress),
    ) -> Option<(u64, T, C)> {
        if self.removing_personal.is_some()
            || !matches!(&self.phase, ImportPhase::Password(pending) if pending.id == challenge_id)
        {
            return None;
        }
        let (token, progress) = track();
        let job_id = self.alloc_id();
        let prev = std::mem::replace(&mut self.phase, ImportPhase::Running { job_id, progress });
        let ImportPhase::Password(pending) = prev else { unreachable!() };
        self.import_error = None;
        self.personal_error = None;
        Some((job_id, token, pending.challenge))
    }

    fn begin_preview_install<T>(
        &mut self,
        track: impl FnOnce() -> (T, wi::ImportProgress),
    ) -> Option<(u64, T, Arc<PendingPreview>)> {
        if self.removing_personal.is_some() || !matches!(&self.phase, ImportPhase::Preview(_)) {
            return None;
        }
        let (token, progress) = track();
        let job_id = self.alloc_id();
        let prev = std::mem::replace(&mut self.phase, ImportPhase::Running { job_id, progress });
        let ImportPhase::Preview(pending) = prev else { unreachable!() };
        self.import_error = None;
        self.personal_error = None;
        Some((job_id, token, pending))
    }

    fn cancel_import(&mut self) -> bool {
        let ImportPhase::Running { progress, .. } = &self.phase else {
            return false;
        };
        if !can_cancel(&progress.status()) {
            return false;
        }
        progress.cancel();
        true
    }

    fn request_password(&mut self, job_id: u64, retry: bool, challenge: C) -> Result<(), C> {
        let ImportPhase::Running { job_id: current, progress } = &self.phase else {
            return Err(challenge);
        };
        if *current != job_id {
            return Err(challenge);
        }
        if progress.is_cancelled() {
            self.phase = ImportPhase::Idle;
            self.import_error = None;
            return Err(challenge);
        }
        let id = self.alloc_id();
        self.phase = ImportPhase::Password(PendingPassword { id, retry, challenge });
        self.import_error = None;
        Ok(())
    }

    fn finish_preview(&mut self, job_id: u64, preview: PendingPreview) -> bool {
        let ImportPhase::Running { job_id: current, progress } = &self.phase else {
            return false;
        };
        if *current != job_id {
            return false;
        }
        if progress.is_cancelled() {
            self.phase = ImportPhase::Idle;
            self.import_error = None;
            return false;
        }
        self.phase = ImportPhase::Preview(Arc::new(preview));
        self.import_error = None;
        true
    }

    fn finish_import(&mut self, job_id: u64, error: Option<&'static str>) -> bool {
        let ImportPhase::Running { job_id: current, progress } = &self.phase else {
            return false;
        };
        if *current != job_id {
            return false;
        }
        let cancelled = progress.is_cancelled();
        self.phase = ImportPhase::Idle;
        self.import_error = if cancelled { None } else { error };
        true
    }

    fn cancel_password(&mut self, challenge_id: u64) -> Option<C> {
        if !matches!(&self.phase, ImportPhase::Password(pending) if pending.id == challenge_id) {
            return None;
        }
        let prev = std::mem::replace(&mut self.phase, ImportPhase::Idle);
        self.import_error = None;
        let ImportPhase::Password(pending) = prev else { unreachable!() };
        Some(pending.challenge)
    }

    fn dismiss_preview(&mut self) -> Option<Arc<PendingPreview>> {
        if !matches!(&self.phase, ImportPhase::Preview(_)) {
            return None;
        }
        let prev = std::mem::replace(&mut self.phase, ImportPhase::Idle);
        self.import_error = None;
        let ImportPhase::Preview(pending) = prev else { unreachable!() };
        Some(pending)
    }

    fn clear_import_error(&mut self) {
        self.import_error = None;
    }

    fn begin_removal(&mut self, id: String) -> bool {
        if self.busy() {
            return false;
        }
        self.removing_personal = Some(id);
        self.personal_error = None;
        self.import_error = None;
        true
    }

    fn finish_removal(&mut self, id: &str, removed: bool) {
        if self.removing_personal.as_deref() == Some(id) {
            self.removing_personal = None;
            self.personal_error = (!removed).then(|| id.to_owned());
        }
    }
}

fn personal() -> MutexGuard<'static, PersonalState> {
    static PERSONAL: Mutex<PersonalState> = Mutex::new(PersonalState::new());
    PERSONAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn personal_snapshot() -> PersonalSnapshot {
    personal().snapshot()
}

pub(crate) fn personal_busy() -> bool {
    personal().busy()
}

pub(crate) fn has_personal_preview() -> bool {
    personal().has_preview()
}

pub(crate) fn begin_personal_import(installer: &'static Installer) -> Option<(u64, Installer)> {
    personal().begin_import(|| installer.track_import())
}

pub(crate) fn begin_personal_unlock(
    challenge_id: u64,
    installer: &'static Installer,
) -> Option<(u64, Installer, Challenge)> {
    personal().begin_unlock(challenge_id, || installer.track_import())
}

pub(crate) fn begin_personal_preview_install(
    installer: &'static Installer,
) -> Option<(u64, Installer, Arc<PendingPreview>)> {
    personal().begin_preview_install(|| installer.track_import())
}

pub(crate) fn request_personal_password(job_id: u64, challenge: Challenge) -> bool {
    let retry = challenge.archive.retry;
    let result = personal().request_password(job_id, retry, challenge);
    result.is_ok()
}

pub(crate) fn finish_personal_preview(job_id: u64, preview: PendingPreview) -> bool {
    personal().finish_preview(job_id, preview)
}

pub(crate) fn finish_personal_import(job_id: u64, error: Option<&'static str>) -> bool {
    personal().finish_import(job_id, error)
}

pub(crate) fn cancel_personal_import() -> bool {
    personal().cancel_import()
}

pub(crate) fn cancel_personal_password(challenge_id: u64) -> bool {
    let dropped = personal().cancel_password(challenge_id);
    dropped.is_some()
}

pub(crate) fn dismiss_personal_preview() -> bool {
    let dropped = personal().dismiss_preview();
    dropped.is_some()
}

pub(crate) fn clear_personal_import_error() {
    personal().clear_import_error();
}

pub(crate) fn begin_personal_removal(id: String) -> bool {
    personal().begin_removal(id)
}

pub(crate) fn finish_personal_removal(id: &str, removed: bool) {
    personal().finish_removal(id, removed);
}

#[cfg(test)]
mod tests {
    use super::{Entry, Progress, Stage, can_cancel, custom_ids, failure, intern, progress, wi};
    use wi::CATALOG;

    #[test]
    fn thumbnails_skip_missing_invalid_and_linked_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("thumbnail.jpg");
        assert!(super::read_thumbnail(&file).is_none());
        std::fs::write(&file, b"bad image").unwrap();
        assert!(super::read_thumbnail(&file).is_none());
        for ext in ["jpg", "png", "webp"] {
            let path = file.with_extension(ext);
            image::RgbImage::new(2, 1).save(&path).unwrap();
            assert!(super::read_thumbnail(&path).is_some(), "{ext}");
        }
        #[cfg(unix)]
        {
            let link = file.with_file_name("link.jpg");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(super::read_thumbnail(&link).is_none());
        }
    }


    #[test]
    fn discovered_custom_ids_keep_only_accepted_names_once_each() {
        let ids = ["moon", "../escape", "harbor", "moon", "Bad\"id"].map(String::from).to_vec();
        let plain = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase());
        assert_eq!(custom_ids(ids, plain), ["harbor", "moon"]);
        // One leaked copy per ID: rediscovery reuses it.
        assert!(std::ptr::eq(intern("harbor"), intern(&String::from("harbor"))));
        assert!(custom_ids(Vec::new(), plain).is_empty());
    }

    fn bistro() -> &'static Entry {
        CATALOG
            .iter()
            .find(|e| e.id == "bistro")
            .expect("Bistro is in the catalog")
    }

    fn status(stage: Stage, bytes: u64, total_bytes: u64) -> wi::Status {
        wi::Status {
            stage,
            bytes,
            total_bytes,
            busy: !matches!(stage, Stage::Idle),
            ..Default::default()
        }
    }

    #[test]
    fn missing_package_explains_why_the_world_is_unavailable() {
        let state = wi::Status { unpublished: true, ..Default::default() };
        assert_eq!(progress(&wi::CATALOG[0], &state).text, "The latest release has no mobile world package.");
    }

    #[test]
    fn an_incompatible_world_still_uses_storage() {
        let mut entry = *bistro();
        entry.download_bytes = 5 << 20;
        let state = wi::Status { incompatible: true, bytes: 9 << 20, ..Default::default() };
        let line = progress(&entry, &state);
        assert_eq!(line.text, "Storage used: %s");
        assert_eq!(line.value.as_deref(), Some("9.0 MiB"));
    }

    #[test]
    fn idle_shows_the_installed_size_or_the_download_size() {
        let installed = wi::Status {
            installed: true,
            ..status(Stage::Idle, 3 << 20, 0)
        };
        assert_eq!(
            progress(bistro(), &installed).value.as_deref(),
            Some("3.0 MiB")
        );
        assert_eq!(progress(bistro(), &installed).text, "Installed · %s");
        let mut unpublished = *bistro();
        unpublished.download_bytes = 0;
        assert_eq!(
            progress(&unpublished, &status(Stage::Idle, 0, 0)).text,
            "Not installed"
        );
        let mut published = *bistro();
        published.download_bytes = 5 << 20;
        let published = progress(&published, &status(Stage::Idle, 0, 0));
        assert_eq!(
            (
                published.text,
                published.value.as_deref(),
                published.fraction
            ),
            ("Download size: %s", Some("5.0 MiB"), None)
        );
    }

    #[test]
    fn download_and_extraction_show_a_bar_only_when_the_total_is_known() {
        let half = progress(bistro(), &status(Stage::Downloading, 512 << 20, 1 << 30));
        assert_eq!(half.text, "Downloading %s");
        assert_eq!(half.value.as_deref(), Some("512.0 MiB / 1.00 GiB · 50%"));
        assert_eq!(half.fraction, Some(0.5));
        let unknown = progress(bistro(), &status(Stage::Extracting, 5 << 20, 0));
        assert_eq!(
            (unknown.text, unknown.value.as_deref(), unknown.fraction),
            ("Extracting %s", Some("5.0 MiB"), None)
        );
        // A count past its total never overfills the bar.
        assert_eq!(
            progress(bistro(), &status(Stage::Extracting, 9, 4)).fraction,
            Some(1.)
        );
    }

    #[test]
    fn every_other_stage_names_itself() {
        for (stage, text) in [
            (Stage::Checking, "Checking release…"),
            (Stage::Verifying, "Verifying download…"),
            (Stage::Installing, "Installing…"),
            (Stage::Removing, "Removing…"),
        ] {
            assert_eq!(
                progress(bistro(), &status(stage, 9, 9)),
                Progress {
                    text,
                    value: None,
                    fraction: None
                }
            );
        }
    }

    #[test]
    fn verifying_shows_progress_bar_while_scanning_bytes() {
        let scanning = progress(bistro(), &status(Stage::Verifying, 256 << 20, 512 << 20));
        assert_eq!(scanning.text, "Verifying %s");
        assert_eq!(scanning.value.as_deref(), Some("256.0 MiB / 512.0 MiB · 50%"));
        assert_eq!(scanning.fraction, Some(0.5));
        assert_eq!(
            progress(bistro(), &status(Stage::Verifying, 0, 0)),
            Progress { text: "Verifying download…", value: None, fraction: None }
        );
    }

    #[test]
    fn an_installed_world_never_offers_cancel() {
        // Cancelling removes; a release check or reinstall must not delete the world.
        for stage in [Stage::Checking, Stage::Downloading, Stage::Extracting] {
            assert!(can_cancel(&status(stage, 0, 0)), "{stage:?}");
            assert!(
                !can_cancel(&wi::Status {
                    installed: true,
                    ..status(stage, 0, 0)
                }),
                "{stage:?}"
            );
        }
        assert!(!can_cancel(&status(Stage::Installing, 0, 0)));
        assert!(!can_cancel(&status(Stage::Removing, 0, 0)));
        assert!(!can_cancel(&status(Stage::Idle, 0, 0)));
    }

    #[test]
    fn failures_show_a_short_line_for_the_job_asked_for() {
        assert_eq!(failure(false), "World download unavailable.");
        assert_eq!(failure(true), "Could not remove world.");
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::GrayImage::new(width, height)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn previews_take_only_supported_images_within_the_limits() {
        use super::{THUMBNAIL_MAX_BYTES, preview_thumbnail};
        let image = preview_thumbnail(&png(2, 1)).expect("a small PNG");
        assert!(image.bytes.starts_with(b"\x89PNG"));
        assert!(preview_thumbnail(b"bad image").is_none());
        assert!(preview_thumbnail(&[]).is_none());
        assert!(preview_thumbnail(b"GIF89a\x02\x00\x01\x00\x00\x00\x00;").is_none(), "GIF is not a thumbnail format");
        assert!(preview_thumbnail(&png(4097, 4096)).is_none(), "too many pixels");
        let mut large = png(2, 1);
        large.resize(THUMBNAIL_MAX_BYTES as usize + 1, 0);
        assert!(preview_thumbnail(&large).is_none(), "too many bytes");
    }

    #[test]
    fn a_catalog_thumbnail_decodes_once_per_buffer() {
        use super::{ByteCache, cached_thumbnail};
        use std::sync::Arc;
        let mut cache = ByteCache::default();
        let bytes = Arc::new(png(2, 1));
        let first = cached_thumbnail(&mut cache, "bistro", &bytes).expect("decoded");
        let again = cached_thumbnail(&mut cache, "bistro", &bytes).expect("cached");
        assert!(Arc::ptr_eq(&first, &again), "the same buffer is not decoded again");
        let fresh = Arc::new(png(2, 1));
        let next = cached_thumbnail(&mut cache, "bistro", &fresh).expect("decoded");
        assert!(!Arc::ptr_eq(&first, &next), "a new buffer is decoded");
        drop(bytes);
        let bad = Arc::new(b"bad image".to_vec());
        assert!(cached_thumbnail(&mut cache, "harbor", &bad).is_none());
        assert!(cached_thumbnail(&mut cache, "harbor", &bad).is_none(), "a bad buffer stays skipped");
        assert_eq!(cache.len(), 2, "both live buffers are kept");
    }

    struct TrackedDrop(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Drop for TrackedDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn sample_preview() -> super::PendingPreview {
        let body = r#"{
            "id": "harbor",
            "name": "Harbor",
            "version": "1.0.0",
            "engines": { "graffitty": "*" },
            "dist": {
                "url": "harbor.zip",
                "size": 1024,
                "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            }
        }"#;
        let release = wi::Release::parse(body, "https://example.com/harbor/world.json", None).unwrap();
        super::PendingPreview {
            preview: wi::Preview { release, thumbnail: None },
            image: None,
        }
    }

    #[test]
    fn personal_import_state_survives_reopen_and_blocks_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let installer = wi::Installer::new(dir.path().to_path_buf());
        let mut state: super::PersonalState<TrackedDrop> = super::PersonalState::new();

        let (job, _) = state.begin_import(|| installer.track_import()).expect("starts when idle");
        assert!(state.busy());
        assert!(state.snapshot().importing.is_some());
        assert!(state.begin_import(|| installer.track_import()).is_none(), "blocks duplicate import");
        assert!(!state.begin_removal("harbor".into()), "blocks removal during import");
        assert!(!state.finish_import(job + 99, Some("stale")), "ignores mismatched job id");
        assert!(state.snapshot().importing.is_some());

        assert!(state.finish_import(job, Some("Could not import this world archive.")));
        let reopened = state.snapshot();
        assert!(!reopened.import_active());
        assert_eq!(reopened.import_error, Some("Could not import this world archive."));

        // Starting a fresh import clears the prior error.
        let (job2, _) = state.begin_import(|| installer.track_import()).expect("idle again");
        assert_eq!(state.snapshot().import_error, None);
        assert!(state.finish_import(job2, None));
        assert_eq!(state.snapshot().import_error, None);
    }

    #[test]
    fn personal_password_challenge_persists_until_unlocked_or_cancelled() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let dir = tempfile::tempdir().unwrap();
        let installer = wi::Installer::new(dir.path().to_path_buf());
        let mut state: super::PersonalState<TrackedDrop> = super::PersonalState::new();
        let drops = Arc::new(AtomicUsize::new(0));

        let (job1, _) = state.begin_import(|| installer.track_import()).unwrap();
        assert!(state.request_password(job1, false, TrackedDrop(drops.clone())).is_ok());
        let (id1, retry1) = state.snapshot().password.expect("pending password survives reopen");
        assert!(!retry1);
        assert_eq!(drops.load(Ordering::Relaxed), 0, "staged archive stays alive across dialog close");
        assert!(state.begin_import(|| installer.track_import()).is_none(), "blocks duplicate import while locked");
        assert!(state.cancel_password(id1 + 1).is_none(), "wrong id never cancels challenge");
        assert_eq!(drops.load(Ordering::Relaxed), 0);

        let (job2, _, first) = state.begin_unlock(id1, || installer.track_import()).expect("unlocks matching challenge");
        assert!(state.begin_unlock(id1, || installer.track_import()).is_none(), "blocks double submit");
        drop(first);
        assert_eq!(drops.load(Ordering::Relaxed), 1);

        // Wrong password issues a fresh challenge ID with retry = true.
        assert!(state.request_password(job2, true, TrackedDrop(drops.clone())).is_ok());
        let (id2, retry2) = state.snapshot().password.expect("retry prompt pending");
        assert_ne!(id2, id1);
        assert!(retry2);

        // Explicit cancel immediately releases staged archive/picked resources.
        assert!(state.cancel_password(id2).is_some());
        assert_eq!(drops.load(Ordering::Relaxed), 2);
        assert!(state.snapshot().password.is_none());
        assert!(!state.busy());
    }

    #[test]
    fn personal_preview_and_removal_persist_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let installer = wi::Installer::new(dir.path().to_path_buf());
        let mut state: super::PersonalState<TrackedDrop> = super::PersonalState::new();

        let (job1, _) = state.begin_import(|| installer.track_import()).unwrap();
        assert!(state.finish_preview(job1, sample_preview()));
        assert!(state.has_preview());
        assert!(state.snapshot().preview.is_some());
        assert!(state.begin_import(|| installer.track_import()).is_none(), "blocks duplicate import during preview");

        let (job2, _, pending) = state.begin_preview_install(|| installer.track_import()).expect("starts preview install");
        assert_eq!(pending.preview.release.manifest.id, "harbor");
        assert!(state.begin_preview_install(|| installer.track_import()).is_none(), "blocks double install");
        assert!(state.finish_preview(job2, sample_preview()));
        assert!(state.dismiss_preview().is_some());
        assert!(state.dismiss_preview().is_none());

        assert!(state.begin_removal("harbor".into()));
        assert_eq!(state.snapshot().removing_personal.as_deref(), Some("harbor"));
        assert!(!state.begin_removal("other".into()));
        assert!(state.begin_import(|| installer.track_import()).is_none());
        state.finish_removal("harbor", false);
        assert_eq!(state.snapshot().removing_personal, None);
        assert_eq!(state.snapshot().personal_error.as_deref(), Some("harbor"));
    }

    #[test]
    fn cancelling_personal_import_clears_error_preview_and_password_prompts() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let dir = tempfile::tempdir().unwrap();
        let installer = wi::Installer::new(dir.path().to_path_buf());
        let mut state: super::PersonalState<TrackedDrop> = super::PersonalState::new();
        assert!(!state.cancel_import());

        // Cancelling a running import suppresses late failure messages.
        let (job1, _) = state.begin_import(|| installer.track_import()).unwrap();
        assert!(!state.snapshot().import_cancelling);
        assert!(state.cancel_import());
        assert!(state.snapshot().import_cancelling);
        assert!(state.finish_import(job1, Some("Could not import this world archive.")));
        assert!(!state.busy());
        assert_eq!(state.snapshot().import_error, None);

        // Cancelling drops a late password challenge instead of opening the prompt.
        let drops = Arc::new(AtomicUsize::new(0));
        let (job2, _) = state.begin_import(|| installer.track_import()).unwrap();
        assert!(state.cancel_import());
        assert!(state.request_password(job2, false, TrackedDrop(drops.clone())).is_err());
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert!(!state.busy());
        assert!(state.snapshot().password.is_none());

        // Cancelling rejects a late preview instead of opening the preview modal.
        let (job3, _) = state.begin_import(|| installer.track_import()).unwrap();
        assert!(state.cancel_import());
        assert!(!state.finish_preview(job3, sample_preview()));
        assert!(!state.busy());
        assert!(state.snapshot().preview.is_none());
    }
}
