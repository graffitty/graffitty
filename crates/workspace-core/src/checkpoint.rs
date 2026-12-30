//! Shared version-1 checkpoint document validation, independent of any frontend.
use serde_json::Value;
use std::collections::HashSet;
use graffitty_protocol::pane_id::CHROMIUM_BASE;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
/// The most windows one `checkpoint_save` may describe in `shown`.
pub const MAX_SHOWN_WINDOWS: usize = 64;
/// The most UTF-8 bytes of a shown window's world name.
pub const MAX_SHOWN_PLUGIN_BYTES: usize = 100;
/// A world name a shown window may carry: at most 100 bytes and no control
/// characters (`char::is_control`). Clients omit any other; the server
/// refuses it.
pub fn shown_plugin(plugin: &str) -> bool {
    plugin.len() <= MAX_SHOWN_PLUGIN_BYTES && !plugin.chars().any(char::is_control)
}
/// Window metadata shared by CLI and server checkpoint captures.
pub const PRESENTATION_FIELDS: [&str; 5] = ["position", "size", "scale_factor", "mode", "plugin"];

pub fn valid_scale(value: &Value) -> bool {
    value.as_f64().is_some_and(|n| {
        let scale = n as f32;
        scale.is_finite() && scale > 0.
    })
}

/// Each captured session takes the presentation of the shown window that
/// holds one of its tabs. Sessions without one keep the server's.
pub fn apply_presentations(document: &mut Value, shown: &[Value]) {
    let Some(windows) = document["windows"].as_array_mut() else { return };
    for window in windows {
        let tabs: Vec<u64> = window["tabs"].as_array().into_iter().flatten().filter_map(|t| t["id"].as_u64()).collect();
        let Some(meta) = shown.iter().find(|meta| meta["tabs"].as_array().into_iter().flatten().filter_map(Value::as_u64).any(|id| tabs.contains(&id))) else {
            continue;
        };
        for key in PRESENTATION_FIELDS {
            if let Some(value) = meta.get(key) {
                window[key] = value.clone();
            }
        }
        if meta["active"].as_u64().is_some_and(|tab| tabs.contains(&tab)) {
            window["active"] = meta["active"].clone();
        }
        for tab in window["tabs"].as_array_mut().into_iter().flatten() {
            if let Some(navigation) = tab["id"].as_u64().and_then(|id| meta["navigation"].get(id.to_string())) {
                tab["navigation"] = navigation.clone();
            }
        }
    }
}

fn canonical_id(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let id = uuid::Uuid::parse_str(s).ok()?.hyphenated().to_string();
    (id == s).then_some(id)
}
/// Discovered agent conversations (Claude, Codex, Antigravity) have UUIDs.
/// Integrations that speak the graph protocol declare their own relaunch.
pub fn agent_id(value: &Value) -> Option<String> {
    canonical_id(value)
}
/// The agent whose saved conversation a restore resumes in this pane. Claude,
/// Codex and plain Antigravity are found by discovery. Pi, OpenCode and
/// `gft agent run agy` declare their relaunch.
pub fn pane_agent(pane: &Value) -> Option<&str> {
    if agent_id(&pane["agent"]["session_id"]).is_some() {
        return pane["agent"]["kind"].as_str();
    }
    let command = pane["node"]["command"].as_array()?;
    if command.get(1..4).is_some_and(|args| args == ["agent", "run", "agy"]) {
        return command.iter().any(|arg| arg == "--conversation").then_some("antigravity");
    }
    let program = command.first()?.as_str()?.rsplit(['/', '\\']).next()?;
    let name = program.split_once('.').map_or(program, |(name, _)| name);
    (["pi", "opencode"].contains(&name) && command.get(1).is_some_and(|arg| arg == "--session")).then_some(name)
}
/// The most characters in a checkpoint's name.
pub const MAX_NAME: usize = 80;
/// The name a user typed, trimmed; `None` when blank.
pub fn checkpoint_name(typed: &str) -> std::result::Result<Option<String>, String> {
    let name = typed.trim();
    if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("A checkpoint name has at most {MAX_NAME} characters and no control characters"));
    }
    Ok((!name.is_empty()).then(|| name.to_owned()))
}
/// A checkpoint's size as listed to users: windows (one per session), tabs,
/// panes (terminals and chromiums) and resumable agent conversations.
pub fn summary_counts(v: &Value) -> (usize, usize, usize, usize) {
    let windows = v["windows"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let count = |key: &str| windows.iter().map(|w| w[key].as_array().map_or(0, Vec::len)).sum::<usize>();
    let agents = windows.iter().flat_map(|w| w["panes"].as_array().into_iter().flatten())
        .filter(|p| pane_agent(p).is_some())
        .count();
    (windows.len(), count("tabs"), count("panes") + count("chromiums"), agents)
}
/// The variables that choose where a discovered agent keeps its account and
/// conversations. A checkpoint records the ones the agent process had and
/// resumes with exactly those, removing the rest.
pub fn agent_locations(kind: &str) -> &'static [&'static str] {
    match kind {
        "claude" => &["CLAUDE_CONFIG_DIR"],
        "codex" => &["CODEX_HOME", "CODEX_SQLITE_HOME"],
        // Whether its sign-in is a file in the profile or in the OS keychain.
        "antigravity" => &["AGY_CLI_FORCE_FILE_TOKEN_STORAGE"],
        _ => &[],
    }
}
/// Largest JSON state a node may ask a checkpoint to keep for its relaunch.
pub const NODE_STATE_BYTES: usize = 64 * 1024;
/// How a checkpoint relaunches an opted-in node: its command line, and
/// optionally its directory and environment, where null removes a variable.
///
/// These never hold secret values: a node saves a reference, such as a
/// credential name in secrets.toml, and resolves it again.
pub fn node_restore(value: &Value) -> std::result::Result<(), String> {
    let restore = value.as_object().ok_or("restore must be an object")?;
    if let Some(field) = restore.keys().find(|key| !["command", "cwd", "env"].contains(&key.as_str())) {
        return Err(format!("Unknown restore field: {field}"));
    }
    fn text(v: &Value) -> Option<&str> {
        v.as_str().filter(|s| s.len() <= 4096 && !s.contains('\0'))
    }
    let command = restore.get("command").and_then(Value::as_array)
        .filter(|command| !command.is_empty() && command.len() <= 64)
        .ok_or("restore.command must list 1–64 arguments")?;
    if !command.iter().all(|arg| text(arg).is_some()) || text(&command[0]).is_none_or(str::is_empty) {
        return Err("restore.command arguments must be strings of at most 4096 bytes, starting with a program".into());
    }
    if let Some(cwd) = restore.get("cwd").filter(|v| !v.is_null()) {
        if !text(cwd).is_some_and(|cwd| std::path::Path::new(cwd).is_absolute()) {
            return Err("restore.cwd must be an absolute directory".into());
        }
    }
    if let Some(env) = restore.get("env").filter(|v| !v.is_null()) {
        let env = env.as_object().filter(|env| env.len() <= 32).ok_or("restore.env must map at most 32 variables")?;
        for (name, value) in env {
            if !restored_variable(name) {
                return Err(format!("restore.env cannot set {name}"));
            }
            if !value.is_null() && text(value).is_none() {
                return Err("restore.env values must be null or strings of at most 4096 bytes".into());
            }
        }
    }
    Ok(())
}
/// Loader variables could inject code, and restore supplies the pane's own
/// Graffitty capability and state file; a node's settings file may be kept.
fn restored_variable(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty() && bytes.len() <= 64
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && !name.starts_with("LD_") && !name.starts_with("DYLD_")
        && (!name.starts_with("GRAFFITTY_") || matches!(name, "GRAFFITTY_NODE_CONFIG" | "GRAFFITTY_SECRETS_CONFIG"))
}
/// The latest state a node reported for its relaunch: any JSON, kept small.
pub fn node_state(value: &Value) -> std::result::Result<(), String> {
    if serde_json::to_vec(value).map_err(|e| e.to_string())?.len() > NODE_STATE_BYTES {
        return Err(format!("Checkpoint state exceeds {} KiB", NODE_STATE_BYTES / 1024));
    }
    Ok(())
}
/// Pages a chromium reopens: what `chromium.create` and `tab-new` accept.
pub fn chromium_page(url: &str) -> bool {
    url == "about:blank" || ((url.starts_with("http://") || url.starts_with("https://")) && url.len() <= 8192)
}
fn numbers(value: &Value, count: usize) -> bool {
    value.as_array().is_some_and(|a| {
        a.len() == count
            && a.iter()
                .all(|v| v.as_f64().is_some_and(|n| n.is_finite() && n.abs() < 1e7))
    })
}
fn layout_types(value: &Value, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match value {
        Value::Object(map) => map.iter().all(|(key, v)| match key.as_str() {
            "rect2" => {
                numbers(v, 4) && v[2].as_f64().unwrap() > 0.0 && v[3].as_f64().unwrap() > 0.0
            }
            "pane" | "axis" | "split" => v.is_string(),
            "expanded" => v.is_null() || v.is_string(),
            "shown" | "stashed" | "tiling" => v.is_boolean(),
            "windows" | "children" => v.is_array() && layout_types(v, depth + 1),
            "tiles" | "rect" => v.is_object() && layout_types(v, depth + 1),
            _ => layout_types(v, depth + 1),
        }),
        Value::Array(a) => a.iter().all(|v| layout_types(v, depth + 1)),
        _ => true,
    }
}

pub fn validate(v: &Value) -> Result<()> {
    if v["version"] != 1 {
        return Err("unsupported checkpoint version".into());
    }
    if let Some(name) = v.get("name") {
        let name = name.as_str().ok_or("invalid checkpoint name")?;
        if checkpoint_name(name)?.as_deref() != Some(name) {
            return Err("invalid checkpoint name".into());
        }
    }
    let windows = v["windows"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 100)
        .ok_or("empty or invalid windows")?;
    let mut ids = HashSet::new();
    for w in windows {
        if !numbers(&w["position"], 2)
            || !numbers(&w["size"], 2)
            || w["size"][0].as_f64().unwrap() < 1.0
            || w["size"][1].as_f64().unwrap() < 1.0
        {
            return Err("invalid window geometry".into());
        }
        if w.get("scale_factor").is_some_and(|v| !valid_scale(v)) {
            return Err("invalid window scale".into());
        }
        if w.get("mode")
            .is_some_and(|m| m.as_i64().is_none_or(|n| !(0..=4).contains(&n)))
        {
            return Err("invalid window mode".into());
        }
        // An auto-named session saves its current label for readers only;
        // restore uses session_name, so a named session has no label.
        let name = |field: &str| w.get(field).filter(|v| !v.is_null());
        if ["session_name", "automatic_name"].iter().any(|field| name(field).is_some_and(|v| !v.is_string())) {
            return Err("session names must be strings or null".into());
        }
        if name("automatic_name").is_some() && name("session_name").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
            return Err("automatic_name is only saved for an auto-named session".into());
        }
        let panes = w["panes"]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 1000)
            .ok_or("invalid panes")?;
        let mut keys = HashSet::new();
        let mut filetree_owners = HashSet::new();
        let mut trees = std::collections::HashMap::new();
        let pane_ids: HashSet<_> = panes.iter().filter_map(|p| p["id"].as_i64()).collect();
        let ordinary: HashSet<_> = panes.iter().filter(|p| p.get("filetree").is_none())
            .filter_map(|p| p["id"].as_i64()).collect();
        for p in panes {
            let id = p["id"]
                .as_i64()
                .filter(|id| (1..CHROMIUM_BASE as i64).contains(id))
                .ok_or("invalid pane ID")?;
            if !ids.insert(id) {
                return Err("duplicate pane ID".into());
            }
            keys.insert(format!("t{id}"));
            if let Some(shell) = p.get("shell") {
                let shell: graffitty_protocol::spawn::CheckpointShell = serde_json::from_value(shell.clone())?;
                shell.validate()?;
            }
            if !p["cwd"].is_string() {
                return Err("invalid cwd".into());
            }
            if let Some(parent) = p.get("spawned_by").filter(|v| !v.is_null()) {
                let parent = parent.as_i64().ok_or("invalid spawned_by")?;
                if parent == id || !pane_ids.contains(&parent) {
                    return Err("spawned_by must reference another pane in its window".into());
                }
            }
            if let Some(tree) = p.get("filetree") {
                let owner = tree["owner"].as_i64().ok_or("invalid filetree owner")?;
                if owner == id || !filetree_owners.insert(owner)
                    || !ordinary.contains(&owner) {
                    return Err("filetree must reference an ordinary owner pane in its window".into());
                }
                trees.insert(format!("t{id}"), format!("t{owner}"));
                if tree["root"].as_str().is_none_or(|s| !std::path::Path::new(s).is_absolute() || s.contains('\0')) {
                    return Err("invalid filetree root".into());
                }
            }
            if let Some(agent) = p.get("agent").filter(|a| !a.is_null()) {
                let kind = agent["kind"].as_str().unwrap_or("");
                if !["codex", "claude", "antigravity"].contains(&kind) {
                    return Err("unsupported agent".into());
                }
                let antigravity = kind == "antigravity";
                let fields = agent.as_object().ok_or("invalid agent")?;
                if let Some(field) = fields.keys()
                    .find(|key| !["kind", "session_id", "executable", "env", "pid", "started"].contains(&key.as_str())
                        && !(antigravity && ["profile", "shared"].contains(&key.as_str()))) {
                    return Err(format!("Unknown agent field: {field}").into());
                }
                if !agent["session_id"].is_null() && agent_id(&agent["session_id"]).is_none() {
                    return Err("invalid conversation ID".into());
                }
                // Antigravity chooses its account with an argument.
                if antigravity && (!agent["shared"].is_boolean() || agent["profile"].as_str()
                    .is_none_or(|s| s.len() > 4096 || s.contains('\0') || !std::path::Path::new(s).is_absolute())) {
                    return Err("an antigravity agent needs an absolute profile and a shared flag".into());
                }
                let env = agent["env"].as_object().ok_or("agent.env must be an object")?;
                for (name, value) in env {
                    if !agent_locations(kind).contains(&name.as_str()) {
                        return Err(format!("agent.env cannot set {name} for {kind}").into());
                    }
                    if value.as_str().is_none_or(|s| s.len() > 4096 || s.contains('\0')) {
                        return Err("agent.env values must be strings of at most 4096 bytes".into());
                    }
                }
            }
            // An opted-in node relaunches from its declared command and state.
            if let Some(node) = p.get("node").filter(|n| !n.is_null()) {
                if p.get("filetree").is_some() || p.get("agent").is_some_and(|a| !a.is_null()) {
                    return Err("a node pane cannot also be a filetree or an agent".into());
                }
                let mut restore = node.as_object().cloned().ok_or("invalid node")?;
                let state = restore.remove("state");
                if restore.remove("pid").is_some_and(|pid| pid.as_i64().is_none_or(|pid| pid <= 0)) {
                    return Err("invalid node pid".into());
                }
                node_restore(&Value::Object(restore))?;
                if let Some(state) = state {
                    node_state(&state)?;
                }
            }
        }
        // Chromium panes reopen from their pages and profile; page state is
        // not saved. Their keys share the pane namespace and layout.
        let chromiums = w["chromiums"]
            .as_array()
            .filter(|a| a.len() <= 100)
            .ok_or("invalid chromiums")?;
        for c in chromiums {
            let id = c["id"].as_i64().filter(|id| (CHROMIUM_BASE as i64 + 1..2 * CHROMIUM_BASE as i64).contains(id)).ok_or("invalid chromium ID")?;
            if !ids.insert(id) {
                return Err("duplicate pane ID".into());
            }
            keys.insert(crate::pane_id::address(id as u64));
            let urls = c["urls"]
                .as_array()
                .filter(|a| !a.is_empty() && a.len() <= 32)
                .ok_or("invalid chromium pages")?;
            if !urls.iter().all(|url| url.as_str().is_some_and(chromium_page)) {
                return Err("chromium pages must be http, https or about:blank".into());
            }
            // A chromium shares its owner's session, so its window. Restore
            // opens one without an owner through its window's first terminal.
            if c.get("owner").is_some_and(|owner| !owner.is_null())
                && !panes.iter().any(|p| p["id"] == c["owner"] && p.get("filetree").is_none()) {
                return Err("chromium owner must be an ordinary pane in its window".into());
            }
            let path = |field: &str| c.get(field).filter(|v| !v.is_null());
            if path("profile").is_some() && path("profile_template").is_some() {
                return Err("chromium has both a profile and a profile template".into());
            }
            for field in ["profile", "profile_template"] {
                if let Some(value) = path(field) {
                    // An empty profile is a temporary one; a path must be absolute.
                    let text = value.as_str().ok_or("invalid chromium profile")?;
                    if (field == "profile_template" || !text.is_empty())
                        && (!std::path::Path::new(text).is_absolute() || text.contains('\0')) {
                        return Err("invalid chromium profile".into());
                    }
                }
            }
        }
        let tabs = w["tabs"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("invalid tabs")?;
        let mut placed = HashSet::new();
        let mut tab_ids = HashSet::new();
        for tab in tabs {
            let id = tab["id"]
                .as_i64()
                .filter(|id| *id >= 0)
                .ok_or("invalid tab ID")?;
            if !tab_ids.insert(id) {
                return Err("duplicate tab ID".into());
            }
            let tree = &tab["tree"];
            if !layout_types(tree, 0) {
                return Err("invalid layout field types".into());
            }
            let mut tab_keys = HashSet::new();
            let leaves = if tree.get("pane").is_some() {
                vec![tree]
            } else {
                tree["windows"]
                    .as_array()
                    .ok_or("invalid layout")?
                    .iter()
                    .collect()
            };
            for leaf in leaves {
                let key = leaf["pane"].as_str().ok_or("invalid pane reference")?;
                tab_keys.insert(key.to_owned());
                if !keys.contains(key) || !placed.insert(key.to_owned()) {
                    return Err("missing or duplicate pane reference".into());
                }
            }
            if !tab_keys.contains(tab["focused"].as_str().unwrap_or("")) {
                return Err("invalid focused pane".into());
            }
            for key in &tab_keys {
                if trees.get(key).is_some_and(|owner| !tab_keys.contains(owner)) {
                    return Err("filetree and owner must be in the same tab".into());
                }
            }
        }
        if placed != keys || !tab_ids.contains(&w["active"].as_i64().unwrap_or(-1)) {
            return Err("incomplete layout".into());
        }
    }
    let mapping: std::collections::HashMap<_, _> = ids.iter().map(|id| {
        let key = crate::pane_id::address(*id as u64);
        (key.clone(), key)
    }).collect();
    for window in windows {
        if let Some(saved) = window.get("graph") {
            let mut graph = crate::graph::Graph::default();
            // Only saved nodes can participate. Keep the document-wide ID check.
            for node in saved["nodes"].as_array().into_iter().flatten() {
                if let Some(id) = node["node"].as_str().and_then(crate::pane_id::parse)
                    && ids.contains(&(id as i64))
                {
                    graph.add(id, String::new());
                }
            }
            graph.restore_checkpoint(saved, &mapping)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CHROMIUM_BASE, MAX_SHOWN_PLUGIN_BYTES, shown_plugin, summary_counts, validate};

    #[test]
    fn a_shown_world_name_has_at_most_100_bytes_and_no_control_characters() {
        assert!(shown_plugin("") && shown_plugin("flat-3d") && shown_plugin("bistro"));
        assert!(shown_plugin(&"x".repeat(MAX_SHOWN_PLUGIN_BYTES)));
        assert!(!shown_plugin(&"x".repeat(MAX_SHOWN_PLUGIN_BYTES + 1)));
        // Bytes, not characters: 34 three-byte characters are 102 bytes.
        assert!(shown_plugin(&"世".repeat(33)) && !shown_plugin(&"世".repeat(34)));
        for control in ["a\nb", "\u{0}", "\u{1f}", "\u{7f}", "\u{85}", "\u{9f}"] {
            assert!(!shown_plugin(control), "accepted {control:?}");
        }
        assert!(shown_plugin("\u{a0}world"), "U+00A0 is not a control character");
    }

    #[test]
    fn summary_counts_sessions_tabs_panes_and_resumable_agents() {
        let mut v = serde_json::json!({"version":1,"windows":[
            {"tabs":[{"id":1},{"id":2}],"panes":[{"id":1},{"id":2}],"chromiums":[{"id":9}]},
            {"tabs":[{"id":3}],"panes":[{"id":3}]}]});
        assert_eq!(summary_counts(&v), (2, 3, 4, 0));
        v["windows"][0]["panes"][0]["agent"] = serde_json::json!({"kind":"claude","session_id":"22222222-2222-4222-8222-222222222222"});
        v["windows"][1]["panes"][0]["agent"] = serde_json::json!({"session_id":"not-a-uuid"});
        assert_eq!(summary_counts(&v), (2, 3, 4, 1));
        assert_eq!(summary_counts(&serde_json::json!({})), (0, 0, 0, 0));
    }

    #[test]
    fn an_agent_is_a_pane_with_a_conversation_to_resume() {
        use super::pane_agent;
        let id = "22222222-2222-4222-8222-222222222222";
        for (pane, agent) in [
            (json!({"agent":{"kind":"claude","session_id":id}}), Some("claude")),
            (json!({"agent":{"kind":"codex","session_id":null}}), None),
            (json!({"node":{"command":["/opt/bin/pi","--session","/tmp/s.jsonl"]}}), Some("pi")),
            (json!({"node":{"command":[r"C:\npm\opencode.cmd","--session","ses_1"]}}), Some("opencode")),
            (json!({"node":{"command":["pi"]}}), None),
            (json!({"agent":{"kind":"antigravity","session_id":id}}), Some("antigravity")),
            (json!({"node":{"command":["gft","agent","run","agy","--home","/p","--","--conversation",id]}}), Some("antigravity")),
            (json!({"node":{"command":["gft","agent","run","agy"]}}), None),
            (json!({"node":{"command":["judge","--session","x"]}}), None),
            (json!({"id":1}), None),
        ] {
            assert_eq!(pane_agent(&pane), agent, "{pane}");
        }
    }

    #[test]
    fn a_name_is_optional_trimmed_and_short() {
        use super::checkpoint_name;
        assert_eq!(checkpoint_name("  Before the upgrade "), Ok(Some("Before the upgrade".into())));
        assert_eq!(checkpoint_name(" \n "), Ok(None));
        assert_eq!(checkpoint_name(&"한".repeat(80)), Ok(Some("한".repeat(80))), "characters, not bytes");
        assert!(checkpoint_name(&"x".repeat(81)).is_err() && checkpoint_name("a\tb").is_err());
        let mut v = fixture();
        v["name"] = json!("Release");
        validate(&v).unwrap();
        for bad in [json!(null), json!(""), json!(" a"), json!(3), json!("a\nb"), json!("x".repeat(81))] {
            rejected(|v| v["name"] = bad);
        }
    }
    use serde_json::{Value, json};

    fn absolute_path(name: &str) -> String {
        std::env::temp_dir().join(name).to_string_lossy().into_owned()
    }

    /// A terminal and its chromium side by side, and a window whose
    /// chromium has a tab of its own and no owner.
    fn fixture() -> Value {
        json!({"version":1,"windows":[
            {"active":1,"position":[0,0],"size":[900,700],
             "tabs":[{"id":1,"focused":"t1","tree":{"windows":[{"pane":"t1"},{"pane":"c2"}]}}],
             "panes":[{"id":1,"pid":-1,"cwd":"/tmp"}],
             "chromiums":[{"id":(CHROMIUM_BASE + 2),"owner":1,"urls":["https://example.com/a","about:blank"],"profile":""}]},
            {"active":4,"position":[40,40],"size":[900,700],
             "tabs":[{"id":4,"focused":"t4","tree":{"pane":"t4"}},{"id":5,"focused":"c3","tree":{"windows":[{"pane":"c3"}]}}],
             "panes":[{"id":4,"pid":-1,"cwd":"/tmp"}],
             "chromiums":[{"id":(CHROMIUM_BASE + 3),"owner":null,"urls":["http://127.0.0.1:8000/"],"profile_template":absolute_path("template")}]}]})
    }
    fn rejected(change: impl FnOnce(&mut Value)) -> String {
        let mut v = fixture();
        change(&mut v);
        validate(&v).expect_err("checkpoint should be rejected").to_string()
    }

    #[test]
    fn window_scale_is_positive_when_supplied() {
        for bad in [json!(0), json!(-1), json!("2"), json!(null)] {
            assert_eq!(rejected(|v| v["windows"][0]["scale_factor"] = bad), "invalid window scale");
        }
    }

    #[test]
    fn chromiums_are_part_of_every_window() {
        validate(&fixture()).unwrap();
        let mut v = fixture();
        v["windows"][0]["chromiums"][0]["owner"] = Value::Null;
        v["windows"][1]["chromiums"][0]["owner"] = json!(4);
        v["windows"][1]["chromiums"][0]["profile_template"] = Value::Null;
        validate(&v).unwrap();
        rejected(|v| { v["windows"][0].as_object_mut().unwrap().remove("chromiums"); });
        // Every chromium must be placed, and every placed key must exist.
        rejected(|v| v["windows"][0]["tabs"][0]["tree"]["windows"].as_array_mut().unwrap().truncate(1));
        rejected(|v| v["windows"][1]["chromiums"] = json!([]));
        rejected(|v| v["windows"][1]["chromiums"][0]["id"] = json!(4));
    }

    #[test]
    fn only_auto_named_sessions_keep_a_reference_label() {
        let mut v = fixture();
        v["windows"][0]["session_name"] = Value::Null;
        v["windows"][0]["automatic_name"] = json!("graffitty-16");
        v["windows"][1]["session_name"] = json!("work");
        v["windows"][1]["automatic_name"] = Value::Null;
        validate(&v).unwrap();
        assert_eq!(rejected(|v| { v["windows"][0]["session_name"] = json!("work"); v["windows"][0]["automatic_name"] = json!("graffitty-16"); }),
            "automatic_name is only saved for an auto-named session");
        assert_eq!(rejected(|v| v["windows"][0]["automatic_name"] = json!(3)), "session names must be strings or null");
        assert_eq!(rejected(|v| v["windows"][0]["session_name"] = json!(["work"])), "session names must be strings or null");
    }

    #[test]
    fn chromium_pages_are_web_pages() {
        for url in ["file:///etc/passwd", "javascript:alert(1)", "chrome://settings", ""] {
            rejected(|v| v["windows"][0]["chromiums"][0]["urls"][0] = json!(url));
        }
        rejected(|v| v["windows"][0]["chromiums"][0]["urls"] = json!([]));
        rejected(|v| v["windows"][0]["chromiums"][0]["urls"] = json!(vec!["about:blank"; 33]));
        rejected(|v| v["windows"][0]["chromiums"][0]["urls"][0] = json!(format!("https://{}", "a".repeat(8192))));
    }

    #[test]
    fn chromium_profiles_and_owners_are_checked() {
        rejected(|v| v["windows"][0]["chromiums"][0]["profile"] = json!("relative/profile"));
        rejected(|v| v["windows"][1]["chromiums"][0]["profile_template"] = json!(""));
        rejected(|v| v["windows"][0]["chromiums"][0]["profile_template"] = json!("/tmp/template"));
        rejected(|v| v["windows"][0]["chromiums"][0]["owner"] = json!(9));
        rejected(|v| v["windows"][0]["chromiums"][0]["owner"] = json!("1"));
        // Ownership cannot cross sessions, so it cannot cross windows.
        rejected(|v| v["windows"][1]["chromiums"][0]["owner"] = json!(1));
        // A filetree is not an owner: closing it must not close the browser.
        let message = rejected(|v| {
            v["windows"][0]["panes"].as_array_mut().unwrap().push(json!({"id":4,"pid":-1,"cwd":"/tmp","filetree":{"owner":1,"root":absolute_path("filetree")}}));
            v["windows"][0]["tabs"][0]["tree"]["windows"].as_array_mut().unwrap().push(json!({"pane":"t4"}));
            v["windows"][0]["chromiums"][0]["owner"] = json!(4);
        });
        assert_eq!(message, "chromium owner must be an ordinary pane in its window");
    }

    #[test]
    fn opted_in_nodes_carry_a_relaunch_and_state_but_not_alongside_an_agent() {
        let node = json!({"command":["gft","node","payload-inspector"],"cwd":absolute_path("work"),"env":{"GRAFFITTY_NODE_CONFIG":"/work/n.json","GRAFFITTY_SECRETS_CONFIG":"/config/secrets.toml"},
                          "state":{"seen":3},"pid":42});
        let mut v = fixture();
        v["windows"][0]["panes"][0]["node"] = node.clone();
        validate(&v).unwrap();
        rejected(|v| { v["windows"][0]["panes"][0]["node"] = node.clone(); v["windows"][0]["panes"][0]["agent"] = json!({"kind":"codex"}); });
        rejected(|v| v["windows"][0]["panes"][0]["node"] = json!({"command":["gft"],"env":{"LD_PRELOAD":"/tmp/x.so"}}));
        // Null removes a variable the node did not have from the restoring shell.
        v["windows"][0]["panes"][0]["node"] = json!({"command":["opencode"],"env":{"XDG_DATA_HOME":"/data","OPENCODE_DB":null}});
        validate(&v).unwrap();
        rejected(|v| v["windows"][0]["panes"][0]["node"] = json!({"command":["gft"],"env":{"MODE":1}}));
        rejected(|v| v["windows"][0]["panes"][0]["node"] = json!({"command":["gft"],"pid":0}));
        rejected(|v| v["windows"][0]["panes"][0]["node"] = json!({"command":["gft"],"state":"x".repeat(64 * 1024)}));
        // Only process discovery's agents remain: integrations declare relaunches.
        rejected(|v| v["windows"][0]["panes"][0]["agent"] = json!({"kind":"pi","session_id":"abc"}));
    }

    #[test]
    fn discovered_agents_keep_only_their_own_provider_locations() {
        let mut v = fixture();
        v["windows"][0]["panes"][0]["agent"] = json!({"kind":"claude","session_id":"22222222-2222-4222-8222-222222222222",
            "executable":"/bin/claude","env":{"CLAUDE_CONFIG_DIR":"/accounts/work"},"pid":7,"started":"Mon Sep 21 10:01:00 2026"});
        validate(&v).unwrap();
        v["windows"][0]["panes"][0]["agent"] = json!({"kind":"codex","session_id":null,"env":{"CODEX_HOME":"/c","CODEX_SQLITE_HOME":"/s"}});
        validate(&v).unwrap();
        let agent = |agent: Value| rejected(move |v| v["windows"][0]["panes"][0]["agent"] = agent);
        // Each provider keeps its own locations; credentials are never among them.
        assert_eq!(agent(json!({"kind":"claude","env":{"CODEX_HOME":"/c"}})), "agent.env cannot set CODEX_HOME for claude");
        agent(json!({"kind":"codex","env":{"CODEX_API_KEY":"secret"}}));
        agent(json!({"kind":"codex","env":{"CODEX_HOME":null}}));
        // Discovery always records the environment, so a resume knows what to remove.
        assert_eq!(agent(json!({"kind":"codex","session_id":null})), "agent.env must be an object");
        assert_eq!(agent(json!({"kind":"codex","env":{},"home":"/c"})), "Unknown agent field: home");
        // Antigravity's account is the profile it was started with.
        let profile = if cfg!(windows) { r"C:\gemini" } else { "/gemini" };
        v["windows"][0]["panes"][0]["agent"] = json!({"kind":"antigravity","session_id":null,"env":{"AGY_CLI_FORCE_FILE_TOKEN_STORAGE":"true"},"profile":profile,"shared":true});
        validate(&v).unwrap();
        for (profile, shared) in [(json!("gemini"), json!(true)), (Value::Null, json!(true)), (json!(profile), Value::Null)] {
            agent(json!({"kind":"antigravity","env":{},"profile":profile,"shared":shared}));
        }
        agent(json!({"kind":"antigravity","env":{"GEMINI_API_KEY":"secret"},"profile":profile,"shared":true}));
        assert_eq!(agent(json!({"kind":"codex","env":{},"profile":profile})), "Unknown agent field: profile");
    }

    #[test]
    fn a_window_opens_its_chromiums_through_its_own_terminal() {
        let message = rejected(|v| {
            v["windows"][1]["panes"] = json!([]);
            v["windows"][1]["tabs"].as_array_mut().unwrap().remove(0);
            v["windows"][1]["active"] = json!(5);
        });
        assert_eq!(message, "invalid panes");
    }

    /// A shown window presents only the captured session holding one of its
    /// tabs; an active tab it does not hold is ignored; other sessions keep
    /// the server's presentation.
    #[test]
    fn presentations_change_only_the_session_holding_a_shown_tab() {
        let mut document = json!({"windows":[
            {"active":1,"position":[0,0],"size":[800,600],"tabs":[{"id":1},{"id":2}]},
            {"active":3,"position":[5,5],"size":[640,480],"tabs":[{"id":3}]}]});
        let shown = [json!({"tabs":[2],"active":2,"position":[100,50],"size":[1200,900],"scale_factor":2,"mode":2,"plugin":"flat-3d",
            "navigation":{"2":{"zoom":1.5}}}), json!({"tabs":[99],"active":3,"position":[9,9]})];
        super::apply_presentations(&mut document, &shown);
        let first = &document["windows"][0];
        assert_eq!((first["active"].clone(), first["position"].clone(), first["size"].clone()), (json!(2), json!([100,50]), json!([1200,900])));
        assert_eq!(first["scale_factor"], 2);
        assert_eq!((first["mode"].clone(), first["plugin"].clone()), (json!(2), json!("flat-3d")));
        assert_eq!(first["tabs"][1]["navigation"], json!({"zoom":1.5}));
        assert!(first["tabs"][0].get("navigation").is_none());
        assert_eq!(document["windows"][1], json!({"active":3,"position":[5,5],"size":[640,480],"tabs":[{"id":3}]}), "an unshown session keeps the server's presentation");
        let mut foreign = json!({"windows":[{"active":1,"tabs":[{"id":1}]}]});
        super::apply_presentations(&mut foreign, &[json!({"tabs":[1],"active":7})]);
        assert_eq!(foreign["windows"][0]["active"], json!(1), "an active tab the session does not hold is ignored");
    }

    #[test]
    fn expanded_pane_field_is_string_or_null() {
        let mut v = fixture();
        v["windows"][0]["tabs"][0]["tree"]["expanded"] = json!("t1");
        validate(&v).unwrap();
        v["windows"][0]["tabs"][0]["tree"]["expanded"] = Value::Null;
        validate(&v).unwrap();
        for bad in [json!(true), json!(1), json!(["t1"])] {
            assert_eq!(
                rejected(|doc| doc["windows"][0]["tabs"][0]["tree"]["expanded"] = bad),
                "invalid layout field types"
            );
        }
    }
}
