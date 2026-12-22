//! The pane strip's agent badge, as Godot's `ModService.agent_badge` and
//! `AgentStatusBadge` build it: logo or name, status glyph and colour,
//! spin, when the status began, and the status-history tooltip.

use chrono::{DateTime, FixedOffset, Offset};
use graffitty_protocol::graph::{Icon, Node, is_agent_provider};
use serde_json::{Value, json};

/// Godot's `String.capitalize`: underscores become spaces, a space goes
/// before an upper-case letter inside a word, and each word is lower case
/// with its first letter raised ("open_code" → "Open Code").
pub fn capitalize(text: &str) -> String {
    let mut spaced = String::new();
    let mut previous: Option<char> = None;
    for ch in text.chars() {
        let ch = if ch == '_' { ' ' } else { ch };
        if ch.is_uppercase() && previous.is_some_and(|p| p.is_lowercase()) {
            spaced.push(' ');
        }
        spaced.push(ch);
        previous = Some(ch);
    }
    spaced
        .split(' ')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let lower = word.to_lowercase();
            let mut chars = lower.chars();
            chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `AgentStatusBadge.is_custom`: a node with a manifest and no agent provider.
pub fn is_custom(provider: &str, has_manifest: bool) -> bool {
    has_manifest && !is_agent_provider(&provider.to_lowercase())
}

/// `AgentStatusBadge.status_label`: a stopped custom node is "Not receiving".
pub fn status_label(status: &str, custom: bool, translate: &dyn Fn(&str) -> String) -> String {
    match status {
        "offline" if custom => translate("Not receiving"),
        "busy" | "running" => translate("Running"),
        "idle" => translate("Done"),
        other => translate(&capitalize(other)),
    }
}

fn history(node: &Node) -> &[Value] {
    node.extra.get("status_history").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn parse(at: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(at).ok()
}

/// `AgentStatusBadge.status_since`: the Unix time the current status began,
/// when the last history entry is that status.
pub fn status_since(history: &[Value], status: &str) -> Option<f64> {
    let last = history.last()?;
    if status.is_empty() || last["status"] != status {
        return None;
    }
    let at = parse(last["at"].as_str()?)?;
    Some(at.timestamp_millis() as f64 / 1000.)
}

/// `AgentStatusBadge.history_tooltip`: the title, then the recent status
/// changes newest first in local time (`offset`), each with its provider.
pub fn history_tooltip(title: &str, history: &[Value], offset: FixedOffset, custom: bool, translate: &dyn Fn(&str) -> String) -> String {
    if history.is_empty() {
        return title.to_owned();
    }
    let minutes = offset.local_minus_utc() / 60;
    let zone = format!("UTC{}{:02}:{:02}", if minutes >= 0 { "+" } else { "-" }, minutes.abs() / 60, minutes.abs() % 60);
    let mut lines = vec![title.to_owned(), translate("Recent status changes · Local time (%s)").replace("%s", &zone)];
    for entry in history.iter().rev() {
        let Some(at) = entry["at"].as_str().and_then(parse) else { continue };
        let stamp = at.with_timezone(&offset).format("%Y-%m-%d %H:%M:%S");
        let identity = capitalize(entry["provider"].as_str().unwrap_or_default());
        let label = status_label(entry["status"].as_str().unwrap_or("unknown"), custom, translate);
        let identity = if identity.is_empty() { String::new() } else { format!(" ({identity})") };
        lines.push(format!("{stamp} · {label}{identity}"));
    }
    lines.join("\n")
}

/// `ModService.pane_status`'s agent: a node with a manifest, or an agent
/// (an integrated provider or any program reporting OSC 7501), gets a badge.
pub fn badge(node: &Node, translate: &dyn Fn(&str) -> String) -> Option<Value> {
    let app = node.extra.get("program_status").and_then(|p| p["app"].as_str()).unwrap_or_default();
    let agent = crate::programs::agent(node.provider.as_deref().unwrap_or_default(), app);
    if node.manifest.is_none() && agent.is_none() {
        return None;
    }
    let provider = agent.map_or_else(|| node.provider.clone().unwrap_or_default(), |a| a.key);
    let status = node.extra.get("status").and_then(Value::as_str).unwrap_or("unknown");
    let manifest = node.manifest.as_ref().map(|m| Look { name: &m.name, icon: m.icon.as_ref() });
    Some(agent_badge(&provider, status, manifest, history(node), translate))
}

/// What a node's manifest says about its badge.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub name: &'a str,
    pub icon: Option<&'a Icon>,
}

/// `ModService.agent_badge`: a provider's logo and name, unless the node's
/// manifest names it or draws its own icon (SVG, or a text symbol).
pub fn agent_badge(provider: &str, status: &str, manifest: Option<Look>, history: &[Value], translate: &dyn Fn(&str) -> String) -> Value {
    let shown = crate::programs::shown(provider);
    let mut logo = json!(shown.logo);
    let mut name = if provider.is_empty() { translate("Node") } else { shown.name };
    let manifest_name = manifest.map_or("", |m| m.name);
    if logo.is_null() && !manifest_name.is_empty() {
        name = manifest_name.to_owned();
    }
    let mut symbol = String::new();
    match manifest.and_then(|m| m.icon) {
        Some(Icon::Svg { svg }) if !svg.is_empty() => logo = json!(svg),
        Some(Icon::Text { text, .. }) => symbol = text.clone(),
        _ => {}
    }
    let (icon, tint) = match status {
        "running" | "busy" => ("loader-circle.svg", "#8ab4f8"),
        "idle" => ("circle-check.svg", "#89ddbd"),
        "waiting" | "blocked" => ("circle-pause.svg", "#ffd078"),
        "offline" => ("circle-x.svg", "#a0a0a0"),
        "error" | "failed" => ("circle-alert.svg", "#ff8080"),
        _ => ("circle-question-mark.svg", "#aab3c2"),
    };
    let custom = is_custom(provider, manifest.is_some());
    let label = status_label(status, custom, translate);
    let offset = chrono::Local::now().offset().fix();
    json!({
        "provider": provider, "logo": logo, "name": name, "symbol": symbol,
        "status": status, "status_label": label, "icon": icon, "tint": tint,
        "spinning": matches!(status, "running" | "busy"),
        "since": status_since(history, status),
        "tooltip": history_tooltip(&format!("{name} · {label}"), history, offset, custom, translate),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(value: Value) -> Node {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn capitalizes_like_godot() {
        assert_eq!(capitalize("claude"), "Claude");
        assert_eq!(capitalize("open_code"), "Open Code");
        assert_eq!(capitalize("camelCase"), "Camel Case");
        assert_eq!(capitalize(""), "");
    }

    #[test]
    fn badges_follow_mod_service() {
        let same = |s: &str| s.to_owned();
        assert!(badge(&node(json!({"node": "t1", "provider": "shell"})), &same).is_none());
        let offline = badge(&node(json!({"node": "t1", "provider": "claude", "status": "offline"})), &same).unwrap();
        assert_eq!(offline["name"], "Claude");
        assert_eq!(offline["icon"], "circle-x.svg");
        assert_eq!(offline["spinning"], false);
        let custom = json!({"name": "Relay", "inputs": [], "outputs": []});
        let running = badge(&node(json!({"node": "t1", "provider": "custom", "status": "running", "manifest": custom})), &same).unwrap();
        assert_eq!(running["spinning"], true);
        assert_eq!(running["logo"], Value::Null);
        assert_eq!(running["tooltip"], "Relay · Running");
        // AgentStatusBadge.status_label: a stopped custom node is not receiving.
        let stopped = badge(&node(json!({"node": "t1", "provider": "custom", "status": "offline", "manifest": custom})), &same).unwrap();
        assert_eq!(stopped["status_label"], "Not receiving");
        let claude = badge(&node(json!({"node": "t1", "provider": "claude", "status": "offline", "manifest": custom})), &same).unwrap();
        assert_eq!(claude["status_label"], "Offline");
        let unknown = badge(&node(json!({"node": "t1", "provider": "codex"})), &same).unwrap();
        assert_eq!(unknown["status"], "unknown");
        assert_eq!(badge(&node(json!({"node": "t1", "provider": "x", "status": "failed", "manifest": custom})), &same).unwrap()["icon"], "circle-alert.svg");
        // Any program reporting OSC 7501 gets a badge; Antigravity and Copilot have logos.
        let agy = badge(&node(json!({"node": "t1", "provider": "shell", "status": "busy", "program_status": {"app": "agy", "state": "working"}})), &same).unwrap();
        assert_eq!((agy["provider"].as_str(), agy["logo"].as_str(), agy["name"].as_str()), (Some("antigravity"), Some("antigravity.svg"), Some("Antigravity")));
        let other = badge(&node(json!({"node": "t1", "provider": "shell", "program_status": {"app": "my-agent", "state": "idle"}})), &same).unwrap();
        assert_eq!((other["logo"].clone(), other["name"].as_str()), (Value::Null, Some("my-agent")));
    }

    #[test]
    fn server_offsets_render_as_the_same_local_time_across_midnight() {
        for at in [
            "2030-01-01T00:30:15.123+00:00", "2030-01-01T09:30:15+09:00",
            "2029-12-31T19:00:15-05:30", "2030-01-01T00:30:15Z",
        ] {
            let history = [json!({"status": "idle", "at": at})];
            assert_eq!(status_since(&history, "busy"), None);
            for (minutes, zone, local) in [
                (540, "+09:00", "2030-01-01 09:30:15"),
                (-480, "-08:00", "2029-12-31 16:30:15"),
                (345, "+05:45", "2030-01-01 06:15:15"),
            ] {
                let offset = FixedOffset::east_opt(minutes * 60).unwrap();
                assert_eq!(
                    history_tooltip("Agent", &history, offset, false, &|s| s.to_owned()),
                    format!("Agent\nRecent status changes · Local time (UTC{zone})\n{local} · Done"),
                    "{at}"
                );
            }
        }
    }

    #[test]
    fn tooltip_lists_history_newest_first() {
        let same = |s: &str| s.to_owned();
        let history = vec![
            json!({"status": "busy", "at": "2026-01-01T00:00:00Z", "provider": "claude"}),
            json!({"status": "idle", "at": "2026-01-01T00:05:00Z"}),
        ];
        let utc = FixedOffset::east_opt(0).unwrap();
        assert_eq!(
            history_tooltip("Claude · Done", &history, utc, false, &same),
            "Claude · Done\nRecent status changes · Local time (UTC+00:00)\n2026-01-01 00:05:00 · Done\n2026-01-01 00:00:00 · Running (Claude)"
        );
        assert_eq!(status_since(&history, "idle"), Some(1767225900.));
    }

    #[test]
    fn badge_omits_session_id_from_tooltip() {
        let same = |s: &str| s.to_owned();
        let agent = badge(
            &node(json!({
                "node": "t1",
                "provider": "claude",
                "status": "idle",
                "session_id": "smoke-session",
                "status_history": [
                    {"status": "busy", "at": "2026-01-01T00:00:00Z", "provider": "claude"},
                    {"status": "idle", "at": "2026-01-01T00:05:00Z", "provider": "claude"}
                ]
            })),
            &same,
        )
        .unwrap();
        assert_eq!(agent["provider"], "claude");
        assert_eq!(agent["status"], "idle");
        assert_eq!(agent["status_label"], "Done");
        let tooltip = agent["tooltip"].as_str().unwrap();
        assert!(tooltip.contains("Claude · Done"), "tooltip: {tooltip}");
        assert!(!tooltip.contains("smoke-session"), "tooltip must omit session ID: {tooltip}");
    }

    #[test]
    fn all_statuses_providers_and_custom_svg_icon_follow_badge_contract() {
        let same = |s: &str| s.to_owned();

        // Stationary statuses use their dedicated non-spinning icons.
        for (status, expected_icon, expected_label) in [
            ("idle", "circle-check.svg", "Done"),
            ("waiting", "circle-pause.svg", "Waiting"),
            ("blocked", "circle-pause.svg", "Blocked"),
            ("offline", "circle-x.svg", "Offline"),
            ("error", "circle-alert.svg", "Error"),
            ("failed", "circle-alert.svg", "Failed"),
            ("unknown", "circle-question-mark.svg", "Unknown"),
        ] {
            let b = agent_badge("codex", status, None, &[], &same);
            assert_eq!(b["icon"], expected_icon, "status {status}");
            assert_eq!(b["spinning"], false, "status {status}");
            assert_eq!(b["status_label"], expected_label, "status {status}");
        }

        // Busy / running spin, and returning after shell resumes spinning.
        for status in ["busy", "running"] {
            let active = badge(&node(json!({"node": "t1", "provider": "codex", "status": status})), &same).unwrap();
            assert_eq!(active["icon"], "loader-circle.svg");
            assert_eq!(active["spinning"], true);
            assert_eq!(active["status_label"], "Running");
        }
        assert!(badge(&node(json!({"node": "t1", "provider": "shell", "status": ""})), &same).is_none());
        let resumed = badge(&node(json!({"node": "t1", "provider": "codex", "status": "busy"})), &same).unwrap();
        assert_eq!(resumed["icon"], "loader-circle.svg");
        assert_eq!(resumed["spinning"], true);

        // Built-in inbox providers keep their own logo and name even when a manifest names the pane.
        let dashboard = json!({"name": "Build a dashboard", "inputs": [], "outputs": []});
        for (provider, expected_logo, expected_name) in [
            ("codex", "codex.png", "Codex"),
            ("claude", "claude-code.svg", "Claude"),
            ("opencode", "opencode.svg", "OpenCode"),
            ("pi", "pi.svg", "Pi"),
            ("antigravity", "antigravity.svg", "Antigravity"),
        ] {
            let b = badge(
                &node(json!({"node": "t1", "provider": provider, "status": "busy", "manifest": dashboard})),
                &same,
            )
            .unwrap();
            assert_eq!(b["logo"], expected_logo, "{provider}");
            assert_eq!(b["name"], expected_name, "{provider}");
            assert!(!is_custom(provider, true), "{provider}");
            let stopped = agent_badge(provider, "offline", Some(Look { name: "Build a dashboard", icon: None }), &[], &same);
            assert_eq!(stopped["status_label"], "Offline", "{provider}");
        }

        // Unknown providers keep their identity with no built-in logo.
        let gemini = agent_badge("gemini", "waiting", None, &[], &same);
        assert_eq!(gemini["logo"], Value::Null);
        assert_eq!(gemini["name"], "gemini");
        assert_eq!(gemini["icon"], "circle-pause.svg");
        assert_eq!(gemini["spinning"], false);

        // Custom node manifest inline SVG icon replaces the provider logo, and text icon sets symbol.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><circle cx="32" cy="32" r="28" fill="#ffd078"/></svg>"##;
        let svg_icon = Icon::Svg { svg: svg.to_owned() };
        let custom_svg = agent_badge(
            "",
            "idle",
            Some(Look { name: "Manual Prompt", icon: Some(&svg_icon) }),
            &[],
            &same,
        );
        assert!(custom_svg["logo"].as_str().is_some_and(|s| s.starts_with("<svg")));
        assert_eq!(custom_svg["name"], "Manual Prompt");
        assert_eq!(custom_svg["symbol"], "");
        assert_eq!(custom_svg["spinning"], false);
        assert_eq!(custom_svg["status_label"], "Done");

        let from_node = badge(
            &node(json!({
                "node": "t1",
                "provider": "",
                "status": "idle",
                "manifest": {"name": "Manual Prompt", "icon": {"svg": svg}, "inputs": [], "outputs": []}
            })),
            &same,
        )
        .unwrap();
        assert_eq!(from_node["logo"], svg);
        assert_eq!(from_node["name"], "Manual Prompt");

        let text_icon = Icon::Text { text: "⚡".to_owned(), font: String::new() };
        let custom_text = agent_badge(
            "",
            "idle",
            Some(Look { name: "Trigger", icon: Some(&text_icon) }),
            &[],
            &same,
        );
        assert_eq!(custom_text["logo"], Value::Null);
        assert_eq!(custom_text["symbol"], "⚡");
        assert_eq!(custom_text["name"], "Trigger");
    }
}
