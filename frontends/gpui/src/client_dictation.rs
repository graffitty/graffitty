//! Client-side dictation (UI-06C): the device transcribes with its own
//! Gemini or OpenAI key, as Godot's `ClientDictation.gd`.
//!
//! - The chosen provider and each provider's model live in
//!   `<config_dir>/client-dictation.conf` (INI `[dictation]` / `provider=...`,
//!   `[models]` / `<provider>=...`); no file means the server transcribes.
//! - The key lives only in the device vault (`vault::SERVICE`, account
//!   `"client-dictation-<provider>"`). Changing only the model reuses it
//!   there; it never returns to the UI.
//! - A failure never falls back to the server's key.
//!
//! The microphone streams to `graffitty_dictation_audio::realtime`.
use anyhow::{Context as _, Result};
use graffitty_dictation_audio::client_provider::{self as provider, BAD_KEY, PROVIDERS};
use std::{collections::BTreeMap, path::PathBuf};

/// Who transcribes: the server, or this device with a saved key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Server,
    Client(&'static str),
}

fn preference_path() -> Result<PathBuf> {
    Ok(crate::commands::platform_dirs().config.context("Missing config directory")?.join("client-dictation.conf"))
}

/// The saved choice and each provider's chosen model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preference {
    pub(crate) choice: Choice,
    models: BTreeMap<&'static str, &'static str>,
}

impl Default for Preference {
    fn default() -> Self {
        Self { choice: Choice::Server, models: BTreeMap::new() }
    }
}

impl Preference {
    /// `provider`'s saved model, or its default (the first it offers).
    pub(crate) fn model(&self, provider: &str) -> &'static str {
        self.models.get(provider).copied().or_else(|| provider::models(provider).first().copied()).unwrap_or("")
    }

    /// Choose `choice`; a provider also keeps `model` as its own.
    /// Other providers' models stay saved.
    fn choose(&mut self, choice: Choice, model: &str) -> Result<()> {
        if let Choice::Client(name) = choice {
            let model = provider::models(name).iter().find(|m| **m == model).context("Unknown model")?;
            self.models.insert(name, *model);
        }
        self.choice = choice;
        Ok(())
    }
}

fn known(name: &str) -> Option<&'static str> {
    PROVIDERS.iter().find(|p| **p == name).copied()
}

/// A Godot ConfigFile (`client-dictation.conf`): `[dictation]` /
/// `provider="gemini"` (or unquoted), and `[models]` / `gemini="<model>"`.
/// The provider is required. A model the provider no longer offers is its default.
fn parse(document: &str) -> Option<Preference> {
    let mut section = "";
    let mut choice = None;
    let mut models = BTreeMap::new();
    for raw in document.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(value);
        match section {
            "dictation" if key.trim() == "provider" && choice.is_none() => {
                choice = Some(if value == "server" { Choice::Server } else { Choice::Client(known(value)?) });
            }
            "models" => {
                if let Some(name) = known(key.trim())
                    && let Some(model) = provider::models(name).iter().find(|m| **m == value)
                {
                    models.insert(name, *model);
                }
            }
            _ => {}
        }
    }
    Some(Preference { choice: choice?, models })
}

#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn document(preference: &Preference) -> String {
    let name = match preference.choice {
        Choice::Server => "server",
        Choice::Client(name) => name,
    };
    let mut text = format!("[dictation]\n\nprovider=\"{name}\"\n");
    if !preference.models.is_empty() {
        text.push_str("\n[models]\n\n");
        for name in PROVIDERS {
            if let Some(model) = preference.models.get(name) {
                text.push_str(&format!("{name}=\"{model}\"\n"));
            }
        }
    }
    text
}

/// The saved preference. An unreadable or unknown preference is an error, so
/// a broken setting never quietly sends audio to the server instead.
pub(crate) fn preference() -> Result<Preference, &'static str> {
    let path = preference_path().map_err(|_| BAD_KEY)?;
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).ok_or(BAD_KEY),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Preference::default()),
        Err(_) => Err(BAD_KEY),
    }
}

/// The provider, its model and its key, or None when the server transcribes.
pub(crate) fn credential() -> Result<Option<(&'static str, &'static str, String)>, &'static str> {
    let preference = preference()?;
    let Choice::Client(name) = preference.choice else { return Ok(None) };
    let key = crate::vault::dictation_entry(name).and_then(|e| e.get_password()).map_err(|_| BAD_KEY)?;
    if key.trim().is_empty() {
        return Err(BAD_KEY);
    }
    Ok(Some((name, preference.model(name), key)))
}

/// What saving a provider does with the vault.
#[derive(Debug, PartialEq, Eq)]
enum KeyUse {
    /// Store the typed key.
    Store,
    /// Keep the provider's saved key: only its model changes.
    Keep,
}

/// An empty key keeps the saved key only for the provider already chosen,
/// so another provider never silently picks up a leftover key.
fn key_use(saved: Option<Choice>, name: &'static str, key: &str) -> Result<KeyUse> {
    if !key.is_empty() {
        return Ok(KeyUse::Store);
    }
    anyhow::ensure!(saved == Some(Choice::Client(name)), "Missing key");
    Ok(KeyUse::Keep)
}

/// ClientDictation.save_selection. Server deletes the previous provider's
/// key. Changing only the provider's model may leave `key` empty: the vault
/// keeps the key it already has. `model` is the provider's (unused for Server).
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn save(choice: Choice, model: &str, key: &str) -> Result<()> {
    static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SAVE.lock().unwrap_or_else(|e| e.into_inner());
    // A broken file is replaced; its models start over at their defaults.
    let saved = preference().ok();
    let mut next = saved.clone().unwrap_or_default();
    next.choose(choice, model)?;
    match choice {
        Choice::Server => {
            if let Some(Preference { choice: Choice::Client(previous), .. }) = saved {
                match crate::vault::dictation_entry(previous).and_then(|e| e.delete_credential()) {
                    Ok(()) | Err(crate::vault::Error::NoEntry) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Choice::Client(name) => {
            let entry = crate::vault::dictation_entry(name)?;
            match key_use(saved.map(|p| p.choice), name, key)? {
                KeyUse::Store => entry.set_password(key)?,
                KeyUse::Keep => anyhow::ensure!(!entry.get_password()?.trim().is_empty(), "Missing key"),
            }
        }
    }
    write_preference(&preference_path()?, &next)
}

fn write_preference(path: &std::path::Path, preference: &Preference) -> Result<()> {
    let directory = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(directory)?;
    use std::io::Write;
    let mut temporary = create_staged_file(directory)?;
    temporary.write_all(document(preference).as_bytes())?;
    temporary.flush()?;
    // Close our handle before replacing `path`: on Windows, keeping a handle
    // open on the renamed file blocks concurrent replacements with os error 5.
    let staged = temporary.into_temp_path();
    replace_atomically(staged, path)?;
    Ok(())
}

#[cfg(not(windows))]
fn create_staged_file(directory: &std::path::Path) -> std::io::Result<tempfile::NamedTempFile> {
    tempfile::NamedTempFile::new_in(directory)
}

#[cfg(windows)]
fn create_staged_file(directory: &std::path::Path) -> std::io::Result<tempfile::NamedTempFile> {
    // `NamedTempFile::new_in` marks Windows files with `FILE_ATTRIBUTE_TEMPORARY`;
    // create with normal attributes so `std::fs::rename` publishes a regular file.
    tempfile::Builder::new().make_in(directory, |candidate| {
        std::fs::OpenOptions::new().write(true).create_new(true).open(candidate)
    })
}

#[cfg(not(windows))]
fn replace_atomically(staged: tempfile::TempPath, path: &std::path::Path) -> std::io::Result<()> {
    staged.persist(path).map_err(|e| e.error)
}

#[cfg(windows)]
fn replace_atomically(mut staged: tempfile::TempPath, path: &std::path::Path) -> std::io::Result<()> {
    // `NamedTempFile::persist` only calls `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING)`,
    // which returns ERROR_ACCESS_DENIED (5) whenever a concurrent reader or writer holds `path`.
    // `std::fs::rename` upgrades ERROR_ACCESS_DENIED to `FileRenameInfoEx` with
    // `FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS`, atomically
    // replacing `path` even while readers hold `FILE_SHARE_DELETE` handles. Bounded retries
    // absorb transient sharing contention without any non-atomic delete-then-rename fallback.
    retry_transient_replace(
        || std::fs::rename(&*staged, path),
        is_transient_windows_replace_error,
        |attempt| {
            if attempt < 4 {
                std::thread::yield_now();
            } else {
                let millis = (attempt - 3).min(10) as u64;
                std::thread::sleep(std::time::Duration::from_millis(millis));
            }
        },
    )?;
    staged.disable_cleanup(true);
    Ok(())
}

#[cfg(any(windows, test))]
fn is_transient_windows_replace_error(error: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    matches!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))
}

#[cfg(any(windows, test))]
fn retry_transient_replace(
    mut replace: impl FnMut() -> std::io::Result<()>,
    is_transient: impl Fn(&std::io::Error) -> bool,
    mut pause: impl FnMut(usize),
) -> std::io::Result<()> {
    const MAX_ATTEMPTS: usize = 32;
    for attempt in 0..MAX_ATTEMPTS {
        match replace() {
            Ok(()) => return Ok(()),
            Err(error) if is_transient(&error) && attempt + 1 < MAX_ATTEMPTS => pause(attempt),
            Err(error) => return Err(error),
        }
    }
    unreachable!("MAX_ATTEMPTS is non-zero")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_preference_writers_publish_complete_documents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-dictation.conf");
        let old_temp = path.with_extension("conf.tmp");
        std::fs::write(&old_temp, "untouched").unwrap();
        write_preference(&path, &Preference::default()).unwrap();
        let start = std::sync::Barrier::new(PROVIDERS.len() + 2);
        std::thread::scope(|scope| {
            for choice in PROVIDERS.iter().map(|p| Choice::Client(*p)).chain([Choice::Server]) {
                let (start, path) = (&start, &path);
                scope.spawn(move || {
                    let mut preference = Preference::default();
                    let model = match choice { Choice::Client(name) => provider::models(name)[0], Choice::Server => "" };
                    preference.choose(choice, model).unwrap();
                    start.wait();
                    for _ in 0..32 { write_preference(path, &preference).unwrap(); }
                });
            }
            start.wait();
            for _ in 0..128 {
                let published = std::fs::read_to_string(&path).unwrap();
                assert_eq!(published, document(&parse(&published).unwrap()));
            }
        });
        assert_eq!(std::fs::read_to_string(old_temp).unwrap(), "untouched");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn transient_windows_replace_errors_retry_until_atomic_rename_succeeds() {
        assert!(is_transient_windows_replace_error(&std::io::Error::from_raw_os_error(5)));
        assert!(is_transient_windows_replace_error(&std::io::Error::from_raw_os_error(32)));
        assert!(!is_transient_windows_replace_error(&std::io::Error::from_raw_os_error(2)));
        assert!(!is_transient_windows_replace_error(&std::io::Error::from(std::io::ErrorKind::NotFound)));

        let mut failures = [5, 32].into_iter();
        let mut pauses = Vec::new();
        retry_transient_replace(
            || match failures.next() {
                Some(code) => Err(std::io::Error::from_raw_os_error(code)),
                None => Ok(()),
            },
            is_transient_windows_replace_error,
            |attempt| pauses.push(attempt),
        )
        .unwrap();
        assert_eq!(pauses, [0, 1]);

        let mut pauses = Vec::new();
        let error = retry_transient_replace(
            || Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
            is_transient_windows_replace_error,
            |attempt| pauses.push(attempt),
        )
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(pauses.is_empty());

        let mut attempts = 0;
        let mut pauses = Vec::new();
        let error = retry_transient_replace(
            || {
                attempts += 1;
                Err(std::io::Error::from_raw_os_error(5))
            },
            is_transient_windows_replace_error,
            |attempt| pauses.push(attempt),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
        assert_eq!(attempts, 32);
        assert_eq!(pauses.len(), 31);
    }

    #[test]
    fn failed_write_cleans_up_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("client-dictation.conf");
        std::fs::create_dir(&target).unwrap();
        assert!(write_preference(&target, &Preference::default()).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    fn chosen(text: &str) -> Option<Choice> {
        parse(text).map(|p| p.choice)
    }

    #[test]
    fn preference_names_a_known_provider_or_the_server() {
        assert_eq!(PROVIDERS, ["gemini", "openai"]);
        for choice in PROVIDERS.iter().map(|p| Choice::Client(*p)).chain([Choice::Server]) {
            let preference = Preference { choice, models: BTreeMap::new() };
            assert_eq!(parse(&document(&preference)), Some(preference));
        }
        // Accepts both Godot ConfigFile quoted strings and plain INI values.
        assert_eq!(chosen("[dictation]\nprovider=gemini\n"), Some(Choice::Client("gemini")));
        assert_eq!(chosen("[dictation]\n\nprovider=\"openai\"\n"), Some(Choice::Client("openai")));
        assert_eq!(chosen("[dictation]\nprovider=openrouter\n"), None);
        assert_eq!(chosen("[dictation]\nprovider=server\n"), Some(Choice::Server));
        assert_eq!(chosen("[dictation]\nprovider=\"elsewhere\"\n"), None);
        assert_eq!(chosen("[other]\nprovider=\"gemini\"\n"), None);
        assert_eq!(chosen("[models]\ngemini=\"x\"\n"), None, "the provider is required");
        assert_eq!(chosen("not ini"), None);
        // The key is never part of the document.
        let gemini = Preference { choice: Choice::Client("gemini"), models: BTreeMap::new() };
        assert_eq!(document(&gemini), "[dictation]\n\nprovider=\"gemini\"\n");
    }

    #[test]
    fn switching_providers_persists_both_models_and_rejects_invalid_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-dictation.conf");
        let mut preference = Preference::default();
        for name in ["gemini", "openai", "gemini"] {
            let model = *provider::models(name).last().unwrap();
            preference.choose(Choice::Client(name), model).unwrap();
            write_preference(&path, &preference).unwrap();
            let saved = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(saved, preference);
            assert!(preference.choose(Choice::Client("openai"), "not-a-model").is_err());
            assert_eq!(preference, saved);
            preference = saved;
        }
        preference.choose(Choice::Server, "").unwrap();
        write_preference(&path, &preference).unwrap();
        assert_eq!(parse(&std::fs::read_to_string(&path).unwrap()), Some(preference));
    }

    #[test]
    fn each_provider_keeps_its_own_model() {
        let mut preference = Preference::default();
        for name in PROVIDERS {
            assert_eq!(preference.model(name), provider::models(name)[0], "the first model is the default");
        }
        let last = |name: &str| *provider::models(name).last().unwrap();
        preference.choose(Choice::Client("openai"), last("openai")).unwrap();
        preference.choose(Choice::Client("gemini"), last("gemini")).unwrap();
        assert!(preference.choose(Choice::Client("openai"), "not-a-model").is_err());
        // Going back to the server keeps every provider's model for later.
        preference.choose(Choice::Server, "").unwrap();
        let text = document(&preference);
        let read = parse(&text).unwrap();
        assert_eq!(read, preference);
        assert_eq!(read.choice, Choice::Server);
        assert_eq!(read.model("openai"), last("openai"));
        assert_eq!(read.model("gemini"), last("gemini"));
        // A model the provider no longer offers falls back to its default.
        let stale = parse("[dictation]\nprovider=gemini\n[models]\ngemini=\"retired\"\nelsewhere=\"x\"\n").unwrap();
        assert_eq!(stale.model("gemini"), provider::models("gemini")[0]);
        assert_eq!(document(&stale), "[dictation]\n\nprovider=\"gemini\"\n");
    }

    #[test]
    fn only_the_chosen_provider_reuses_its_saved_key() {
        let openai = Some(Choice::Client("openai"));
        // A model change on the same provider keeps the vault's key.
        assert_eq!(key_use(openai, "openai", "").unwrap(), KeyUse::Keep);
        // Another provider, or none yet, needs its own key typed.
        assert!(key_use(openai, "gemini", "").is_err());
        assert!(key_use(Some(Choice::Server), "gemini", "").is_err());
        assert!(key_use(None, "gemini", "").is_err());
        assert_eq!(key_use(openai, "gemini", "typed").unwrap(), KeyUse::Store);
        assert_eq!(key_use(openai, "openai", "typed").unwrap(), KeyUse::Store);
    }
}
