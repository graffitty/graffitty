//! Shared translations using the client preference or its system locale.
mod notice;
pub use notice::NoticeBody;

use serde::Deserialize;
use std::{borrow::Cow, collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
pub struct Catalog {
    /// Languages in the catalog's order, which menus list them in.
    pub locales: indexmap::IndexMap<String, String>,
    messages: BTreeMap<String, BTreeMap<String, String>>,
}

pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| serde_json::from_str(include_str!(
        "../localization.json"
    )).expect("Invalid shared translation catalog"))
}

pub fn supported(language: &str) -> bool {
    language == "auto" || catalog().locales.contains_key(language)
}

pub fn resolve(language: &str, system: &str) -> &'static str {
    let requested = if language == "auto" { system } else { language };
    let locales = &catalog().locales;
    if let Some((key, _)) = locales.get_key_value(requested) {
        return key;
    }
    let normalized = requested.split('.').next().unwrap_or(requested).replace('_', "-").to_lowercase();
    let normalized = match normalized.as_str() {
        "jp" | "jp-jp" => "ja",
        value if value == "no" || value.starts_with("no-") => "nb",
        value => value,
    };
    locales.keys().find(|key| key.eq_ignore_ascii_case(normalized))
        .or_else(|| locales.keys().find(|key| key.split('-').next().unwrap().eq_ignore_ascii_case(normalized.split('-').next().unwrap())))
        .map_or("en-US", String::as_str)
}

pub fn effective(_server: Option<&str>, local: &str) -> &'static str {
    if local == "auto" {
        static SYSTEM: OnceLock<&'static str> = OnceLock::new();
        return SYSTEM.get_or_init(|| resolve("auto", &sys_locale::get_locale().unwrap_or_default()));
    }
    resolve(local, "")
}

/// Whether the catalog has translations of this app text.
pub fn has(source: &str) -> bool {
    catalog().messages.contains_key(key(source))
}

/// Equivalent native chrome labels use the reference catalog without
/// duplicating translations or translating terminal titles/user input.
fn key(source: &str) -> &str {
    match source {
        "File" => "Shell",
        "Rendering" => "Settings",
        "New Terminal Tab" | "New Shell" => "New Terminal",
        "Split Right" | "Split ↔" => "New Pane Right",
        "Split Below" | "Split ↕" => "New Pane Below",
        "Connect to Host…" | "Connect to host" | "Remote connections" => "Connect to Graffitty",
        "Server URL" | "ws:// or wss:// server address" => "Server address",
        "Workspace" => "Session name",
        "Back to local" => "Back to workspace",
        "Telegram code" | "Telegram 2FA code" => "Enter the Telegram code",
        "Host remote access" | "Access settings" => "Remote Access",
        "Close all workspaces in this window? Running programs and unsaved chromium state will be lost." =>
            "Close all workspaces in this window? Running processes and unsaved chromium state will be lost.",
        _ => source,
    }
}

pub fn text<'a>(language: &str, source: &'a str) -> Cow<'a, str> {
    if language == "en-US" { return Cow::Borrowed(source); }
    catalog().messages.get(key(source)).and_then(|message| message.get(language))
        .filter(|translated| !translated.is_empty())
        .map_or(Cow::Borrowed(source), |translated| Cow::Borrowed(translated.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_locales_and_aliases_match_the_reference_client() {
        for (system, expected) in [("ko_KR.UTF-8", "ko"), ("en_GB", "en-US"),
            ("pt_PT", "pt-BR"), ("jp-JP", "ja"), ("no_NO", "nb"), ("zz_ZZ", "en-US")] {
            assert_eq!(resolve("auto", system), expected);
        }
    }

    #[test]
    fn every_entry_is_complete_in_every_language() {
        let catalog = catalog();
        let mut wrong = Vec::new();
        for (source, messages) in &catalog.messages {
            for locale in catalog.locales.keys() {
                let Some(text) = messages.get(locale).filter(|text| !text.trim().is_empty()) else {
                    wrong.push(format!("{locale} is missing: {source}"));
                    continue;
                };
                if ["%s", "%d"].iter().any(|mark| text.matches(mark).count() != source.matches(mark).count()) {
                    wrong.push(format!("{locale} has other placeholders: {source}"));
                }
            }
            wrong.extend(messages.keys().filter(|l| !catalog.locales.contains_key(*l)).map(|l| format!("{l} is no language: {source}")));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn server_language_never_overrides_local_choice() {
        assert_eq!(effective(Some("ja"), "ko"), "ko");
        assert_eq!(effective(Some("future-locale"), "ko"), "ko");
        assert_eq!(effective(Some("auto"), "ko"), "ko");
        assert_eq!(effective(None, "pt-BR"), "pt-BR");
    }

    #[test]
    fn list_windows_and_docks_have_every_supported_translation() {
        let catalog = catalog();
        for source in [
            "Agents", "Sessions", "Pinned", "Needs you", "Working", "Idle", "Done",
            "No agent status yet. Agents show up here when they report their status.",
            "Unpin", "Pin to the top", "This Computer", "Servers…", "New Session",
            "New session on %s", "Connected", "Not connected",
            "Connect to a server…",
            "Could not switch session", "Could not create session", "Could not rename session",
            "Rename", "Rename Session", "Rename Session…", "Automatic name", "Server is not connected",
            "Panels", "Sessions Panel", "Agents Panel", "Pane Status Panel",
            "Resource Monitor Panel", "Messages Panel", "Notifications Panel", "Switch Session",
            "Agent sounds", "Close", "Quit", "Unknown effect: %s",
            "The session owner did not respond.", "Drag to move or undock", "Resize sidebar",
            "Resize stacked panels", "Drag to resize width and height", "Collapse sidebar", "Expand sidebar",
        ] {
            let messages = catalog.messages.get(source).unwrap_or_else(|| panic!("Missing UI message: {source}"));
            for locale in catalog.locales.keys() {
                let text = messages.get(locale).unwrap_or_else(|| panic!("Missing {locale}: {source}"));
                assert!(!text.trim().is_empty(), "Empty {locale}: {source}");
                assert_eq!(text.matches("%s").count(), source.matches("%s").count(), "Placeholder mismatch {locale}: {source}");
            }
        }
    }

    #[test]
    fn chromium_presentation_strings_have_every_supported_translation() {
        let catalog = catalog();
        for source in [
            "More options",
            "Presentation mode",
            "Session information",
            "Exit presentation mode",
            "Exit presentation mode (hold Esc)",
        ] {
            let messages = catalog
                .messages
                .get(source)
                .unwrap_or_else(|| panic!("Missing UI message: {source}"));
            for locale in catalog.locales.keys() {
                let text = messages
                    .get(locale)
                    .unwrap_or_else(|| panic!("Missing {locale}: {source}"));
                assert!(!text.trim().is_empty(), "Empty {locale}: {source}");
            }
        }
    }

    #[test]
    fn queue_message_inspection_labels_have_every_supported_translation() {
        let catalog = catalog();
        for source in [
            "Message",
            "Payload",
            "Message unavailable",
            "Message truncated",
            "Loading…",
        ] {
            let messages = catalog
                .messages
                .get(source)
                .unwrap_or_else(|| panic!("Missing UI message: {source}"));
            assert_eq!(messages.get("en-US").map(String::as_str), Some(source));
            for locale in catalog.locales.keys() {
                let translated = messages
                    .get(locale)
                    .unwrap_or_else(|| panic!("Missing {locale}: {source}"));
                assert!(!translated.trim().is_empty(), "Empty {locale}: {source}");
                assert_eq!(text(locale, source), translated.as_str());
            }
            assert!(
                catalog
                    .locales
                    .keys()
                    .filter(|locale| locale.as_str() != "en-US")
                    .any(|locale| messages[locale] != source),
                "Every non-English locale copied source: {source}"
            );
        }
    }

    #[test]
    fn catalog_translates_messages_without_changing_user_content() {
        assert_eq!(text("ko", "Connect"), "연결");
        let path = "/tmp/Connect/사용자";
        assert_eq!(text("ko", path), path);
        assert_eq!(text("unknown", "Connect"), "Connect");
        assert!(catalog().locales.len() >= 11);
    }

    #[test]
    fn connection_page_actions_and_titles_have_every_supported_translation() {
        let catalog = catalog();
        let endpoint = "ws://host:7183 or ssh://user@host";
        assert_eq!(text("ko", endpoint), "ws://host:7183 또는 ssh://user@host");
        assert!(supported("auto"));
        assert_eq!(catalog.locales.len(), 11);
        for source in [
            "Add server", "Edit server", "Save and connect", "Back", endpoint,
            "Graffitty server's password (not SSH password)",
            "Connection", "Return to This Computer", "Open in this window",
            "Open in new window", "Saved servers", "Opening SSH tunnel…",
        ] {
            let messages = catalog
                .messages
                .get(source)
                .unwrap_or_else(|| panic!("Missing UI message: {source}"));
            assert_eq!(messages.get("en-US").map(String::as_str), Some(source));
            for locale in catalog.locales.keys() {
                let translated = messages
                    .get(locale)
                    .unwrap_or_else(|| panic!("Missing {locale}: {source}"));
                assert!(!translated.trim().is_empty(), "Empty {locale}: {source}");
                assert_eq!(text(locale, source), translated.as_str());
            }
            assert!(
                catalog
                    .locales
                    .keys()
                    .filter(|locale| locale.as_str() != "en-US")
                    .any(|locale| messages[locale] != source),
                "Every non-English locale copied source: {source}"
            );
        }
        assert_eq!(text("fr", "Save and connect"), "Enregistrer et se connecter");
        assert_eq!(text("fr", "Back"), "Retour");
        assert_eq!(text("de", "Save and connect"), "Speichern und verbinden");
        assert_eq!(text("de", "Back"), "Zurück");
    }

    /// Responsive dialogs and UI-05: every close/confirmation
    /// dialog title, warning message and action label has a non-empty translation
    /// across all supported locales.
    #[test]
    fn confirmation_dialog_labels_have_every_supported_translation() {
        let catalog = catalog();
        for source in [
            "Close window?",
            "Detach keeps the session running for later.",
            "Detach keeps every session running for later. Kill Server ends every session on this computer, including detached sessions.",
            "Detach",
            "Cancel",
            "Kill Server",
            "Close Session",
            "Quit Graffitty?",
            "Detach and Quit",
        ] {
            let messages = catalog
                .messages
                .get(source)
                .unwrap_or_else(|| panic!("Missing UI message: {source}"));
            assert_eq!(messages.get("en-US").map(String::as_str), Some(source));
            for locale in catalog.locales.keys() {
                let translated = messages
                    .get(locale)
                    .unwrap_or_else(|| panic!("Missing {locale}: {source}"));
                assert!(!translated.trim().is_empty(), "Empty {locale}: {source}");
                assert_eq!(text(locale, source), translated.as_str());
            }
            assert!(
                catalog
                    .locales
                    .keys()
                    .filter(|locale| locale.as_str() != "en-US")
                    .any(|locale| messages[locale] != source),
                "Every non-English locale copied source: {source}"
            );
        }
        assert_eq!(text("fr", "Cancel"), "Annuler");
        assert_eq!(text("ko", "Detach"), "연결만 끊기");
        assert_eq!(text("ko", "Kill Server"), "서버 강제 종료");
        assert_eq!(text("ko", "Close Session"), "세션 종료");
    }
}
