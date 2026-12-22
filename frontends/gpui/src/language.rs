//! The user config takes priority over the last language selected in the UI.
use super::*;
use graffitty_client_core::localization;
use std::path::Path;

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = view, no_json)]
pub(super) struct SelectLanguage(pub String);

pub(super) struct Preference(pub String);
impl Global for Preference {}

#[cfg(test)]
fn load(path: &Path) -> Option<String> {
    use graffitty_client_config::{bindings::Platform, config, remembered};
    remembered::load(&[], Some(path), Platform::Linux, &config::Dirs::default()).ok()?.settings.language
}

fn save(path: &Path, choice: &str) -> Result<()> {
    anyhow::ensure!(localization::supported(choice), "Unknown language: {choice}");
    graffitty_client_config::remembered::remember(
        path, toml::Table::from_iter([("language".to_owned(), toml::Value::from(choice))]),
    ).map_err(anyhow::Error::msg)
}

fn pick_notice_window<T: Copy>(active: Option<T>, windows: impl IntoIterator<Item = T>) -> Option<T> {
    active.or_else(|| windows.into_iter().next())
}

pub(super) fn register(choice: String, cx: &mut App) {
    cx.set_global(Preference(choice));
    cx.on_action(move |action: &SelectLanguage, cx| {
        if let Some(path) = cx.global::<commands::RememberedFile>().0.as_deref()
            && let Err(err) = save(path, &action.0) {
            let locale = localization::effective(None, &cx.global::<Preference>().0);
            let message = localization::text(locale, "Could not save language preference.");
            let id = cx
                .default_global::<notifications::History>()
                .post("Language", format!("{message} {err}"));
            cx.defer(move |cx| {
                let target = pick_notice_window(
                    cx.active_window().and_then(|w| w.downcast::<Desktop>()),
                    cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()),
                );
                if let Some(handle) = target {
                    let _ = handle.update(cx, |ui, _, cx| {
                        ui.deliver_notice(id, cx);
                        cx.notify();
                    });
                }
            });
            return;
        }
        cx.set_global(Preference(action.0.clone()));
        checkpoints::install(&action.0, cx);
        cx.refresh_windows();
    });
}

pub(super) fn choices() -> impl Iterator<Item = (&'static str, &'static str)> {
    std::iter::once(("auto", "Automatic (system language)")).chain(
        localization::catalog()
            .locales
            .iter()
            .map(|(code, name)| (code.as_str(), name.as_str())),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_language_precedes_all_locales_and_korean_reloads_without_server_settings() {
        use super::localization;
        let choices: Vec<_> = super::choices().collect();
        assert_eq!(choices.len(), 12);
        assert_eq!(choices[0].0, "auto");
        let locales = localization::catalog().locales.iter().map(|(code, name)| (code.as_str(), name.as_str()));
        assert!(choices[1..].iter().copied().eq(locales));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        assert_eq!(super::load(&path), None);
        assert!(!path.exists());
        super::save(&path, "ko").unwrap();
        let choice = super::load(&path).unwrap();
        assert_eq!(choice, "ko");
        let locale = localization::effective(None, &choice);
        assert_eq!(localization::text(locale, "Settings"), "설정");
        assert!(!dir.path().join("remote.json").exists());
    }

    #[test]
    fn font_progress_uses_the_saved_french_choice_with_or_without_a_server_locale() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        super::save(&path, "fr").unwrap();
        let original = std::fs::read(&path).unwrap();
        let progress = crate::server_fonts::Progress::Loading(Some(42)).status().unwrap();
        for server in [None, Some("ja"), None, Some("ko"), None] {
            let choice = super::load(&path).unwrap();
            let locale = super::localization::effective(server, &choice);
            assert_eq!(locale, "fr");
            assert_eq!(progress.text(locale), "Chargement des polices du serveur… 42%");
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }

    #[test]
    fn notice_delivery_prefers_active_desktop_then_first_available() {
        assert_eq!(super::pick_notice_window(Some(2_u64), [1, 2, 3]), Some(2));
        assert_eq!(super::pick_notice_window(None, [1_u64, 2]), Some(1));
        assert_eq!(super::pick_notice_window::<u64>(None, []), None);
    }
}
