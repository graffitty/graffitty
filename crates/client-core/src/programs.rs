//! An agent's shown name and logo.
//!
//! Which pane is an agent is [`program_status::agent_key`]. Names and the
//! Antigravity and Copilot logos come from herdr-app's defaults/programs.json
//! and defaults/icons (Apache-2.0; icons LobeHub, MIT).
use graffitty_terminal_core::program_status;
use serde::Serialize;

const KNOWN: [(&str, &str, &str); 6] = [
    ("claude", "Claude", "claude-code.svg"),
    ("codex", "Codex", "codex.png"),
    ("opencode", "OpenCode", "opencode.svg"),
    ("pi", "Pi", "pi.svg"),
    ("antigravity", "Antigravity", "antigravity.svg"),
    ("copilot", "Copilot", "copilot.svg"),
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Program {
    pub key: String,
    pub name: String,
    /// An icon file next to the built-in provider logos; none for unknown programs.
    pub logo: Option<&'static str>,
}

/// Name and logo for an agent key; an unknown program keeps the name it reports.
pub fn shown(key: &str) -> Program {
    match KNOWN.iter().find(|(k, ..)| *k == key) {
        Some((_, name, logo)) => Program { key: key.into(), name: (*name).into(), logo: Some(logo) },
        None => Program { key: key.into(), name: key.into(), logo: None },
    }
}

/// The agent a pane shows, from its provider and reported `app`.
pub fn agent(provider: &str, app: &str) -> Option<Program> {
    program_status::agent_key(provider, app).map(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_apps_name_their_agent() {
        assert_eq!(agent("shell", "agy").unwrap(), Program { key: "antigravity".into(), name: "Antigravity".into(), logo: Some("antigravity.svg") });
        assert_eq!(agent("shell", "github-copilot").unwrap().logo, Some("copilot.svg"));
        assert_eq!(agent("", "claude-code").unwrap().name, "Claude");
        assert_eq!(agent("shell", "my-agent").unwrap(), Program { key: "my-agent".into(), name: "my-agent".into(), logo: None });
        assert_eq!(agent("pi", "").unwrap().name, "Pi");
        assert_eq!(agent("shell", ""), None);
    }
}
