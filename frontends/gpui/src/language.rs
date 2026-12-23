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

    /// Calls whose text arguments are translated before they are shown.
    const TRANSLATED: [&str; 9] =
        ["label", "tr", "translate", "text", "error_notice", "form_label", "hinted", "checkpoint_message", "localized"];

    /// The app's source without its unit tests.
    fn sources() -> Vec<(String, String)> {
        fn visit(dir: &std::path::Path, found: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let (mut code, mut testing) = (String::new(), false);
                    let text = std::fs::read_to_string(&path).unwrap();
                    let mut lines = text.lines().peekable();
                    while let Some(line) = lines.next() {
                        if line.starts_with("#[cfg(") && line.contains("test")
                            && lines.peek().is_some_and(|next| next.contains("mod ") && next.ends_with('{'))
                        {
                            testing = true;
                        }
                        // Keep the lines, so that messages name the right one.
                        code.push_str(if testing { "" } else { line });
                        code.push('\n');
                        testing &= line != "}";
                    }
                    found.push((path.file_name().unwrap().to_string_lossy().into_owned(), code));
                }
            }
        }
        let mut found = Vec::new();
        visit(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        found
    }

    /// The text literals directly between a call's parentheses.
    fn literals(arguments: &str) -> Vec<String> {
        let (mut depth, mut found) = (1, Vec::new());
        let mut rest = arguments;
        while depth > 0 && !rest.is_empty() {
            if rest.starts_with("//") {
                rest = rest.find('\n').map_or("", |end| &rest[end..]);
                continue;
            }
            let c = rest.chars().next().unwrap();
            let mut length = c.len_utf8();
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                '\'' if rest[1..].starts_with('\\') => length = 3 + rest[3..].find('\'').unwrap_or(0),
                '\'' => {
                    // A character, not a lifetime.
                    let next = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                    if rest[next..].starts_with('\'') {
                        length = next + 1;
                    }
                }
                '"' => {
                    let mut escaped = false;
                    let end = rest[1..].find(|c| {
                        let ends = c == '"' && !escaped;
                        escaped = c == '\\' && !escaped;
                        ends
                    });
                    let Some(end) = end else { break };
                    if depth == 1 {
                        found.push(rest[1..=end].replace("\\n", "\n").replace("\\\"", "\""));
                    }
                    length = end + 2;
                }
                _ => {}
            }
            rest = &rest[length..];
        }
        found
    }

    #[test]
    fn every_translated_text_in_the_app_has_a_catalog_entry() {
        let (mut checked, mut missing) = (0, Vec::new());
        for (file, code) in sources() {
            for call in TRANSLATED {
                for (at, _) in code.match_indices(&format!("{call}(")) {
                    let before = &code[..at];
                    if before.ends_with(|c: char| c.is_alphanumeric() || c == '_') || before.ends_with("fn ") {
                        continue;
                    }
                    for text in literals(&code[at + call.len() + 1..]) {
                        // Words start with a capital here: `text("url")` reads a JSON field.
                        if !text.trim_start().starts_with(|c: char| c.is_uppercase() || c == '%') || !text.contains(char::is_alphabetic) {
                            continue;
                        }
                        checked += 1;
                        if !super::localization::has(&text) {
                            missing.push(format!("{file}:{}: {text:?}", before.matches('\n').count() + 1));
                        }
                    }
                }
            }
        }
        assert!(checked > 400, "the search found only {checked} texts");
        assert!(missing.is_empty(), "Add these to crates/client-core/localization.json:\n{}", missing.join("\n"));
    }

    #[test]
    fn notice_delivery_prefers_active_desktop_then_first_available() {
        assert_eq!(super::pick_notice_window(Some(2_u64), [1, 2, 3]), Some(2));
        assert_eq!(super::pick_notice_window(None, [1_u64, 2]), Some(1));
        assert_eq!(super::pick_notice_window::<u64>(None, []), None);
    }
}
