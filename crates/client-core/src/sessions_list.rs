//! The Sessions panel's server groups: every connected server, then the saved
//! ones.
//!
//! Presentation only: the server's named sessions stay authoritative, and
//! rows carry ids for every action.
use serde_json::{Value, json};
use std::cmp::Ordering;

/// The local server's group id.
pub const LOCAL: &str = "shared://local";

/// One window's connection.
pub struct Attachment {
    /// The group id: `shared://local` or the server's saved URL.
    pub group: String,
    /// The server's own name for itself (`ConnectionName.display` input).
    pub hostname: String,
    pub platform: String,
    pub connected: bool,
    /// The session this connection holds.
    pub workspace: String,
    /// The server's `session_list` sessions.
    pub sessions: Value,
    /// The window, when it shows `workspace` now.
    pub viewer: Option<u64>,
    /// The server's last `system_usage` message: its whole computer, not the
    /// terminals. Null before the first.
    pub system_usage: Value,
}

/// A saved server from `remote-connections.json`.
pub struct Saved {
    pub url: String,
    pub name: String,
    pub hostname: String,
    pub platform: String,
}

#[derive(Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub attached: bool,
    /// Windows showing this session now.
    pub viewers: Vec<u64>,
}

#[derive(Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub local: bool,
    pub name: String,
    pub platform: String,
    pub connected: bool,
    pub sessions: Vec<Row>,
    /// What a starting connection is doing ("Connecting…"), already
    /// translated; the panel shows it in place of Connect. Empty otherwise.
    pub progress: String,
    pub system_usage: Value,
}

/// `ConnectionName.display`: the name, else the hostname, else the
/// address's host without scheme, credentials, port or path.
pub fn display_name(name: &str, hostname: &str, url: &str) -> String {
    for value in [name, hostname] {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_owned();
        }
    }
    let after = url.split_once("://").map_or("", |(_, rest)| rest);
    let authority = after.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or_default();
    if let Some(rest) = authority.strip_prefix('[')
        && let Some(end) = rest.find(']')
        && end > 0
    {
        return rest[..end].to_owned();
    }
    let host = authority.split(':').next().unwrap_or_default();
    if host.is_empty() { url.to_owned() } else { host.to_owned() }
}

/// `SessionLabel.name_of`: the manual name, else the automatic one.
pub fn session_name(session: &Value) -> String {
    ["name", "automatic_name"]
        .into_iter()
        .filter_map(|field| session[field].as_str())
        .find(|name| !name.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// `naturalnocasecmp_to`: case-insensitive, digit runs by value.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(c);
                        it.next();
                    }
                    digits
                };
                let (x, y) = (number(&mut a), number(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// `SessionsList.collect`: connected servers first by window, then saved
/// servers, then (with `include_local`) this computer when nothing shows it.
/// Local sorts first, then the saved order, then name and id.
pub fn collect(attachments: &[Attachment], saved: &[Saved], include_local: bool, local_platform: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for attachment in attachments {
        if attachment.group.is_empty() {
            continue;
        }
        let local = attachment.group == LOCAL;
        let index = match groups.iter().position(|g| g.id == attachment.group) {
            Some(index) => index,
            None => {
                groups.push(Group {
                    id: attachment.group.clone(),
                    local,
                    name: if local { "This computer".into() } else { display_name("", &attachment.hostname, &attachment.group) },
                    platform: String::new(),
                    connected: false,
                    sessions: Vec::new(),
                    progress: String::new(),
                    system_usage: Value::Null,
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[index];
        group.connected |= attachment.connected;
        if attachment.connected || group.platform.is_empty() {
            group.platform = attachment.platform.clone();
        }
        if !attachment.connected {
            continue;
        }
        if !attachment.system_usage.is_null() {
            group.system_usage = attachment.system_usage.clone();
        }
        for session in attachment.sessions.as_array().into_iter().flatten() {
            let Some(id) = session["id"].as_str() else { continue };
            let attached = id == attachment.workspace;
            let viewers: Vec<u64> = attachment.viewer.filter(|_| attached).into_iter().collect();
            let row = Row { id: id.to_owned(), name: session_name(session), attached, viewers };
            match group.sessions.iter_mut().find(|r| r.id == id) {
                None => group.sessions.push(row),
                Some(existing) => {
                    let mut viewers = std::mem::take(&mut existing.viewers);
                    viewers.extend(&row.viewers);
                    if !row.viewers.is_empty() || (attached && viewers.is_empty()) {
                        *existing = row;
                    }
                    existing.viewers = viewers;
                }
            }
        }
    }
    for settings in saved {
        if settings.url.is_empty() || (!include_local && settings.url.starts_with("ssh://")) {
            continue;
        }
        if let Some(group) = groups.iter_mut().find(|g| g.id == settings.url) {
            if !group.local && !settings.name.trim().is_empty() {
                group.name = settings.name.clone();
            }
            if group.platform.is_empty() {
                group.platform = settings.platform.clone();
            }
            continue;
        }
        groups.push(Group {
            id: settings.url.clone(),
            local: false,
            name: display_name(&settings.name, &settings.hostname, &settings.url),
            platform: settings.platform.clone(),
            connected: false,
            sessions: Vec::new(),
            progress: String::new(),
            system_usage: Value::Null,
        });
    }
    if include_local && !groups.iter().any(|g| g.id == LOCAL) {
        // This computer can still create a session; it has no list yet.
        groups.push(Group {
            id: LOCAL.into(),
            local: true,
            name: "This computer".into(),
            platform: local_platform.into(),
            connected: false,
            sessions: Vec::new(),
            progress: String::new(),
            system_usage: Value::Null,
        });
    }
    let order: Vec<&str> = saved.iter().map(|s| s.url.as_str()).collect();
    let rank = |id: &str| order.iter().position(|url| *url == id);
    groups.sort_by(|a, b| {
        b.local.cmp(&a.local)
            .then_with(|| match (rank(&a.id), rank(&b.id)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            })
            .then_with(|| natural(&a.name, &b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    groups
}

/// `SessionsList.rows`: the public list as `window` sees it; `viewing` is
/// the session that window shows (any window's, with none).
pub fn rows(groups: &[Group], saved: &[Saved], window: Option<u64>) -> Value {
    Value::Array(
        groups
            .iter()
            .map(|group| {
                let sessions: Vec<Value> = group
                    .sessions
                    .iter()
                    .map(|row| {
                        let viewing = match window {
                            Some(window) => row.viewers.contains(&window),
                            None => !row.viewers.is_empty(),
                        };
                        json!({"id": row.id, "name": row.name, "viewing": viewing})
                    })
                    .collect();
                json!({"id": group.id, "name": group.name, "local": group.local, "connected": group.connected,
                    "platform": group.platform, "saved": saved.iter().any(|s| s.url == group.id), "sessions": sessions,
                    "progress": group.progress, "system_usage": group.system_usage})
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::{Attachment, LOCAL, Saved, collect, display_name, rows};
    use serde_json::{Value, json};

    fn saved(url: &str, name: &str) -> Saved {
        Saved { url: url.into(), name: name.into(), hostname: String::new(), platform: "linux".into() }
    }

    #[test]
    fn names_follow_connection_name_display() {
        assert_eq!(display_name(" Lab ", "host", "wss://x"), "Lab");
        assert_eq!(display_name("", "box.local", "wss://x"), "box.local");
        assert_eq!(display_name("", "MyMac", "ws://192.0.2.1:8080"), "MyMac");
        assert_eq!(display_name("  Work Mac  ", "MyMac", "ws://192.0.2.1:8080"), "Work Mac");
        assert_eq!(display_name("   ", "MyMac", "ws://192.0.2.1:8080"), "MyMac");
        assert_eq!(display_name("", "", "wss://MyMac.local:443/ws"), "MyMac.local");
        assert_eq!(display_name("", "", "ws://192.0.2.1:8080"), "192.0.2.1");
        assert_eq!(display_name("", "", "ws://[2001:db8::1]:8080"), "2001:db8::1");
        assert_eq!(display_name("", "", "wss://user:password@MyMac.local/path"), "MyMac.local");
        assert_eq!(display_name("", "", "wss://user@Build.Example:8443/path?q"), "Build.Example");
        assert_eq!(display_name("", "", "ws://[fe80::1]:80/"), "fe80::1");
        assert_eq!(display_name("", "", "plain"), "plain");
    }

    #[test]
    fn groups_list_local_then_saved_order_with_each_windows_view() {
        let local = Attachment {
            group: LOCAL.into(), hostname: "mac".into(), platform: "macos".into(), connected: true,
            workspace: "$1".into(), sessions: json!([{"id": "$1", "name": "main"}, {"id": "$2", "automatic_name": "build"}]),
            viewer: Some(10), system_usage: Value::Null,
        };
        let second_window = Attachment { workspace: "$2".into(), viewer: Some(11), ..local_clone(&local) };
        let remote = Attachment {
            group: "wss://b.example".into(), hostname: "b-host".into(), platform: "linux".into(), connected: true,
            workspace: "$7".into(), sessions: json!([{"id": "$7", "name": ""}]), viewer: None, system_usage: Value::Null,
        };
        let saved = [saved("wss://c.example", ""), saved("wss://b.example", "Bee"), saved("wss://a.example", "Ay")];
        let mut groups = collect(&[remote, local, second_window], &saved, true, "macos");
        let ids: Vec<&str> = groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, [LOCAL, "wss://c.example", "wss://b.example", "wss://a.example"]);
        assert_eq!(groups[2].name, "Bee", "a saved name replaces the hostname");
        assert_eq!(groups[1].name, "c.example");
        assert!(!groups[1].connected);
        let list = rows(&groups, &saved, Some(11));
        assert_eq!(list[0]["sessions"], json!([{"id": "$1", "name": "main", "viewing": false}, {"id": "$2", "name": "build", "viewing": true}]));
        assert_eq!(list[0]["saved"], false);
        assert_eq!(list[2]["saved"], true);
        let any = rows(&groups, &saved, None);
        assert_eq!(any[0]["sessions"][0]["viewing"], true);
        assert_eq!(any[1]["progress"], "", "only a starting connection has progress");
        groups[1].progress = "Connecting…".into();
        assert_eq!(rows(&groups, &saved, None)[1]["progress"], "Connecting…");
    }

    #[test]
    fn this_computer_is_offered_when_nothing_shows_it() {
        let groups = collect(&[], &[saved("wss://z", "Zed"), saved("ssh://h", "")], true, "linux");
        assert_eq!(groups[0].id, LOCAL);
        assert_eq!(groups[0].platform, "linux");
        assert!(!groups[0].connected);
        assert_eq!(groups.len(), 3);
        // Without the local entry, SSH profiles stay out.
        assert_eq!(collect(&[], &[saved("ssh://h", "")], false, "linux").len(), 0);
    }

    #[test]
    fn unsaved_servers_sort_by_natural_name() {
        let attach = |group: &str, host: &str| Attachment {
            group: group.into(), hostname: host.into(), platform: String::new(), connected: true,
            workspace: String::new(), sessions: json!([]), viewer: None, system_usage: Value::Null,
        };
        let groups = collect(&[attach("wss://1", "host10"), attach("wss://2", "Host9")], &[], false, "");
        assert_eq!(groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Host9", "host10"]);
    }

    fn local_clone(a: &Attachment) -> Attachment {
        Attachment {
            group: a.group.clone(), hostname: a.hostname.clone(), platform: a.platform.clone(), connected: a.connected,
            workspace: a.workspace.clone(), sessions: a.sessions.clone(), viewer: a.viewer, system_usage: Value::Null,
        }
    }

    #[test]
    fn three_computers_keep_local_first_after_disconnect_and_separate_unviewed_sessions() {
        let local_one = Attachment {
            group: LOCAL.into(), hostname: "workstation".into(), platform: "macos".into(), connected: true,
            workspace: "$1".into(),
            sessions: json!([{"id": "$1", "name": "alpha"}, {"id": "$2", "name": "beta"}, {"id": "$3", "name": "gamma"}]),
            viewer: Some(10), system_usage: Value::Null,
        };
        let local_two = Attachment { workspace: "$2".into(), viewer: Some(11), ..local_clone(&local_one) };
        let remote_a = Attachment {
            group: "wss://alpha.test".into(), hostname: "alpha-box".into(), platform: "linux".into(), connected: true,
            workspace: "$1".into(), sessions: json!([{"id": "$1", "name": "main"}]), viewer: Some(20), system_usage: Value::Null,
        };
        let remote_b = Attachment {
            group: "wss://beta.test".into(), hostname: "beta-box".into(), platform: "linux".into(), connected: true,
            workspace: "$1".into(), sessions: json!([{"id": "$1", "name": "build"}]), viewer: Some(30), system_usage: Value::Null,
        };

        // Three computers connected: This computer stays first.
        let all = collect(&[local_clone(&remote_a), local_clone(&local_one), local_clone(&remote_b)], &[], true, "macos");
        assert_eq!(all.len(), 3);
        assert!(all[0].local && all[0].connected);
        assert!(all[1].connected && all[2].connected);

        // Disconnecting one remote preserves local first and the surviving remote's sessions.
        let disconnected_a = Attachment { connected: false, ..local_clone(&remote_a) };
        let after_disconnect = collect(&[disconnected_a, local_clone(&local_one), local_clone(&remote_b)], &[], true, "macos");
        assert!(after_disconnect[0].local && after_disconnect[0].connected);
        let surviving = after_disconnect.iter().find(|g| g.id == remote_b.group).unwrap();
        assert!(surviving.connected && surviving.sessions.len() == 1);

        // Closing the local view leaves the surviving remote active while keeping This computer first.
        let remote_only = collect(&[local_clone(&remote_b)], &[], true, "macos");
        assert_eq!(remote_only.len(), 2);
        assert!(remote_only[0].local && !remote_only[0].connected && remote_only[0].sessions.is_empty());
        assert_eq!(remote_only[1].id, remote_b.group);

        // Two local windows track distinct viewing flags while leaving an unviewed session unselected.
        let two_windows = collect(&[local_one, local_two, remote_b], &[], true, "macos");
        let w1 = rows(&two_windows, &[], Some(10));
        let w2 = rows(&two_windows, &[], Some(11));
        let any = rows(&two_windows, &[], None);
        assert_eq!(w1[0]["sessions"][0]["viewing"], true);
        assert_eq!(w1[0]["sessions"][1]["viewing"], false);
        assert_eq!(w1[0]["sessions"][2]["viewing"], false);
        assert_eq!(w2[0]["sessions"][0]["viewing"], false);
        assert_eq!(w2[0]["sessions"][1]["viewing"], true);
        assert_eq!(w2[0]["sessions"][2]["viewing"], false);
        assert_eq!(any[0]["sessions"][0]["viewing"], true);
        assert_eq!(any[0]["sessions"][1]["viewing"], true);
        assert_eq!(any[0]["sessions"][2]["viewing"], false);
    }

    #[test]
    fn disconnected_server_drops_stale_sessions_and_connected_ssh_keeps_saved_name() {
        let stale_disconnected = Attachment {
            group: "wss://peer.example".into(),
            hostname: "peer-host".into(),
            platform: "linux".into(),
            connected: false,
            workspace: "$1".into(),
            sessions: json!([{"id": "$1", "name": "first"}, {"id": "$2", "name": "second"}]),
            viewer: Some(10), system_usage: Value::Null,
        };
        let saved_list = [
            saved("wss://peer.example", "Remote fixture"),
            saved("wss://saved.example", "Saved fixture"),
            saved("ssh://fixture", "Development server"),
        ];
        let mut groups = collect(&[stale_disconnected], &saved_list, true, "macos");
        let peer_group = groups.iter().find(|g| g.id == "wss://peer.example").unwrap();
        assert!(!peer_group.connected);
        assert!(peer_group.sessions.is_empty(), "disconnected server must not expose stale sessions");
        let saved_group = groups.iter().find(|g| g.id == "wss://saved.example").unwrap();
        assert_eq!(saved_group.name, "Saved fixture");
        assert!(!saved_group.connected);

        // Starting SSH shows progress while disconnected.
        let ssh_group = groups.iter_mut().find(|g| g.id == "ssh://fixture").unwrap();
        ssh_group.progress = "Checking SSH connection…".into();
        let starting_rows = rows(&groups, &saved_list, Some(10));
        let ssh_starting = starting_rows
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == "ssh://fixture")
            .unwrap();
        assert_eq!(ssh_starting["connected"], false);
        assert_eq!(ssh_starting["progress"], "Checking SSH connection…");

        // Once connected, the SSH group keeps its saved server name and live sessions.
        let ssh_connected = Attachment {
            group: "ssh://fixture".into(),
            hostname: "fixture-host".into(),
            platform: "linux".into(),
            connected: true,
            workspace: "$1".into(),
            sessions: json!([{"id": "$1", "name": "main"}]),
            viewer: Some(20), system_usage: Value::Null,
        };
        let connected_groups = collect(&[ssh_connected], &saved_list, true, "macos");
        let connected_rows = rows(&connected_groups, &saved_list, Some(20));
        let ssh_ready = connected_rows
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == "ssh://fixture")
            .unwrap();
        assert_eq!(ssh_ready["connected"], true);
        assert_eq!(ssh_ready["name"], "Development server");
        assert_eq!(ssh_ready["sessions"], json!([{"id": "$1", "name": "main", "viewing": true}]));
    }

    #[test]
    fn multi_view_attaches_both_rows_deduplicates_saved_order_and_prefers_live_platform() {
        let saved_with_platform = |url: &str, name: &str, platform: &str| Saved {
            url: url.into(),
            name: name.into(),
            hostname: String::new(),
            platform: platform.into(),
        };
        let sessions = json!([
            {"id": "$1", "name": null, "automatic_name": "~"},
            {"id": "$2", "name": "work", "automatic_name": "project"}
        ]);
        let a1 = Attachment {
            group: "wss://remote.example".into(),
            hostname: "remote-host".into(),
            platform: "linux".into(),
            connected: true,
            workspace: "$1".into(),
            sessions: sessions.clone(),
            viewer: Some(1), system_usage: Value::Null,
        };
        let a2 = Attachment {
            workspace: "$2".into(),
            viewer: None, system_usage: Value::Null,
            ..local_clone(&a1)
        };
        let saved_order = [
            saved_with_platform("wss://z.example", "Z", "macos"),
            saved_with_platform("wss://a.example", "A", "windows"),
            saved_with_platform("wss://z.example", "Z second session", "linux"),
            saved_with_platform("wss://remote.example", "Remote fixture", "windows"),
            saved_with_platform("wss://off-linux.example", "Linux box", "linux"),
            saved_with_platform("wss://off-unknown.example", "Unknown box", ""),
        ];

        let groups = collect(&[a1, a2], &saved_order, true, "macos");
        assert_eq!(
            groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            [
                LOCAL,
                "wss://z.example",
                "wss://a.example",
                "wss://remote.example",
                "wss://off-linux.example",
                "wss://off-unknown.example",
            ],
            "local stays first, saved order wins over alphabetic order, and duplicate saved URLs stay grouped"
        );

        let offline_platforms: Vec<(&str, &str, bool, bool)> = groups
            .iter()
            .filter(|g| !g.local && g.id != "wss://remote.example")
            .map(|g| (g.id.as_str(), g.platform.as_str(), g.connected, g.sessions.is_empty()))
            .collect();
        assert_eq!(
            offline_platforms,
            [
                ("wss://z.example", "macos", false, true),
                ("wss://a.example", "windows", false, true),
                ("wss://off-linux.example", "linux", false, true),
                ("wss://off-unknown.example", "", false, true),
            ]
        );

        let remote = groups.iter().find(|g| g.id == "wss://remote.example").unwrap();
        assert!(remote.connected);
        assert_eq!(remote.platform, "linux", "live platform takes precedence over saved metadata");
        assert_eq!(remote.sessions.len(), 2, "multiple views do not duplicate sessions");
        assert!(
            remote.sessions.iter().all(|row| row.attached),
            "every attached session retains attached=true across views"
        );
        assert_eq!(remote.sessions[0].id, "$1");
        assert_eq!(remote.sessions[0].name, "~");
        assert_eq!(remote.sessions[0].viewers, [1]);
        assert_eq!(remote.sessions[1].id, "$2");
        assert_eq!(remote.sessions[1].name, "work");
        assert!(remote.sessions[1].viewers.is_empty());

        let w1 = rows(&groups, &saved_order, Some(1));
        assert_eq!(w1[3]["sessions"][0]["viewing"], true);
        assert_eq!(w1[3]["sessions"][1]["viewing"], false);

        let reordered = [
            saved_with_platform("wss://a.example", "A", "windows"),
            saved_with_platform("wss://z.example", "Z", "macos"),
            saved_with_platform("wss://z.example", "Z second session", "linux"),
        ];
        let next = collect(&[], &reordered, true, "macos");
        assert_eq!(
            next.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            [LOCAL, "wss://a.example", "wss://z.example"],
            "reordering saved servers is reflected immediately while keeping local first"
        );
    }

    #[test]
    fn a_connected_server_carries_its_whole_computers_usage() {
        let attach = |connected, system_usage| Attachment {
            group: "wss://a.example".into(), hostname: "a".into(), platform: "linux".into(), connected,
            workspace: "$1".into(), sessions: json!([{"id": "$1"}]), viewer: Some(1), system_usage,
        };
        let usage = json!({"system_cpu_percent": 40.0});
        let shown = |attachments: &[Attachment]| rows(&collect(attachments, &[], false, ""), &[], None)[0]["system_usage"].clone();
        assert_eq!(shown(&[attach(true, usage.clone()), attach(true, Value::Null)]), usage, "A second window has no sample yet");
        assert_eq!(shown(&[attach(false, usage)]), Value::Null, "An old reading is not shown after the connection ends");
    }
}
