//! A single history per connected server, shared by the native and touch menus.
use super::*;
use std::time::{Duration, Instant, SystemTime};

gpui::actions!(sessions, [EmptyHistory]);
type Rows = Vec<(RowLabel, String, i64)>;
type Stamp = [Option<SystemTime>; 2];

const RETRY: Duration = Duration::from_secs(5);
const REFRESH: Duration = Duration::from_secs(60);
/// Matches the history request timeout of connected servers.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(10);

struct History {
    descriptor: PathBuf,
    name: Option<String>,
    /// Whether the server is currently connected. False while preserving
    /// cached rows in memory during a temporary reconnect retry.
    connected: bool,
    /// Window and connection generation the pending request uses.
    connection: Option<(u64, u64)>,
    rows: Option<[Rows; 2]>,
    published: u64,
    pending: Option<u64>,
    last_request: Option<(u64, Stamp)>,
    next: Option<Instant>,
}

impl History {
    fn new(descriptor: PathBuf, name: Option<String>) -> Self {
        Self {
            descriptor,
            name,
            connected: true,
            connection: None,
            rows: None,
            published: 0,
            pending: None,
            last_request: None,
            next: None,
        }
    }

    /// Hides a temporarily retrying server from menus while preserving cached
    /// rows and cancelling any in-flight pre-disconnect request.
    fn disconnect(&mut self) {
        self.connected = false;
        self.connection = None;
        self.pending = None;
        self.last_request = None;
    }

    /// A reconnect or another window abandons the old request and refreshes now.
    fn attach(&mut self, connection: Option<(u64, u64)>) {
        if self.connection != connection {
            self.connection = connection;
            self.pending = None;
            self.last_request = None;
        }
    }

    fn start(&mut self, now: Instant, revision: u64, stamp: Stamp, ticket: u64) -> bool {
        if self.pending.is_some()
            || (self.last_request == Some((revision, stamp))
                && self.next.is_some_and(|due| now < due))
        {
            return false;
        }
        self.pending = Some(ticket);
        self.last_request = Some((revision, stamp));
        true
    }

    fn finish(&mut self, now: Instant, ticket: u64, rows: Option<[Rows; 2]>) -> bool {
        // A reconnect may have replaced the entry for this same descriptor.
        if self.pending != Some(ticket) {
            return false;
        }
        self.pending = None;
        let Some(rows) = rows else {
            let first_failure = self.next.is_none();
            self.next = Some(now + RETRY);
            return first_failure;
        };
        self.next = Some(now + REFRESH);
        if self.rows.as_ref() == Some(&rows) {
            return false;
        }
        self.published = ticket;
        self.rows = Some(rows);
        true
    }

    fn placeholder(&self) -> &'static str {
        if self.rows.is_some() {
            "No checkpoints"
        } else if self.next.is_some() {
            "History unavailable"
        } else {
            "Loading checkpoint history…"
        }
    }
}

/// One connected server as the watcher sees it on this pass.
#[derive(Clone)]
struct Source {
    descriptor: PathBuf,
    name: Option<String>,
    connection: Option<(u64, u64)>,
    stamp: Stamp,
}

/// Rebuilds the history list in place and starts due refreshes.
/// - Each server refreshes on its own, so a slow one never delays another.
/// - A server temporarily retrying a lost connection stays cached in memory
///   with its rows preserved, but hidden from menus until it reconnects.
/// - Once recovery stops or the window closes, its entry is removed.
/// - This Computer stays first; servers follow by name.
///
/// Returns the sources to fetch and whether the visible menu layout changed.
fn reconcile(
    entries: &mut Vec<History>,
    sources: &[Source],
    waiting: &[PathBuf],
    now: Instant,
    revision: u64,
    ticket: u64,
) -> (Vec<usize>, bool) {
    let visible = |entries: &[History]| -> Vec<(PathBuf, Option<String>)> {
        entries
            .iter()
            .filter(|e| e.connected)
            .map(|e| (e.descriptor.clone(), e.name.clone()))
            .collect()
    };
    let before = visible(entries);
    let mut previous = std::mem::take(entries);
    let mut requests = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let mut entry = match previous
            .iter()
            .position(|e| e.descriptor == source.descriptor)
        {
            Some(i) => previous.remove(i),
            None => History::new(source.descriptor.clone(), None),
        };
        entry.connected = true;
        entry.name.clone_from(&source.name);
        entry.attach(source.connection);
        if entry.start(now, revision, source.stamp, ticket) {
            requests.push(index);
        }
        entries.push(entry);
    }
    entries.extend(previous.into_iter().filter_map(|mut e| {
        if !waiting.contains(&e.descriptor) {
            return None;
        }
        e.disconnect();
        Some(e)
    }));
    entries.sort_by(|a, b| {
        (a.name.is_some(), &a.name, &a.descriptor).cmp(&(b.name.is_some(), &b.name, &b.descriptor))
    });
    let changed = visible(entries) != before;
    (requests, changed)
}

#[derive(Default)]
struct Histories(Vec<History>);
impl Global for Histories {}
#[derive(Default)]
struct Refresh(std::cell::Cell<u64>);
impl Global for Refresh {}
pub(crate) fn invalidate(cx: &App) {
    if let Some(refresh) = cx.try_global::<Refresh>() {
        refresh.0.set(refresh.0.get().wrapping_add(1));
    }
}

/// The connected history of the server at `descriptor`: a window's own
/// server, local or remote. None while it is retrying or not listed.
fn connected_on<'a>(entries: &'a [History], descriptor: &Path) -> Option<&'a History> {
    entries.iter().find(|entry| entry.connected && entry.descriptor == descriptor)
}

fn histories(cx: &App) -> &[History] {
    cx.try_global::<Histories>().map(|h| &h.0[..]).unwrap_or_default()
}

/// What an open palette's checkpoint rows depend on, so it refreshes when
/// This Computer's rows change or a server connects or drops.
pub(crate) fn palette_source(cx: &App) -> (Option<(&Path, u64)>, bool) {
    history_source(cx.try_global::<Histories>().map(|h| &h.0[..]).unwrap_or_default())
}

/// This Computer's history and published rows, and whether Restore asks for a machine.
fn history_source(entries: &[History]) -> (Option<(&Path, u64)>, bool) {
    let local = entries
        .iter()
        .find(|entry| entry.connected && entry.name.is_none());
    (
        local.map(|entry| (entry.descriptor.as_path(), entry.published)),
        by_machine(
            entries
                .iter()
                .filter(|entry| entry.connected)
                .map(|entry| entry.name.is_none()),
        ),
    )
}

/// The palette's bare RestoreCheckpoint opens the Sessions dialog's machine
/// list when several servers keep history, or only a connected one does
/// (phones). Its typed arguments list the window's own server (`saved_on`).
pub(crate) fn restore_by_machine(cx: &App) -> bool {
    palette_source(cx).1
}

/// `local` says, per listed machine, whether it is This Computer.
fn by_machine(local: impl Iterator<Item = bool>) -> bool {
    let mut local = local;
    match local.next() {
        None => false,
        Some(false) => true,
        Some(true) => local.next().is_some(),
    }
}

/// The published rows of the window's own server, so an open palette
/// refreshes when they change. Read from the watcher's cache: no request.
pub(crate) fn published_on(descriptor: &Path, cx: &App) -> Option<u64> {
    connected_on(histories(cx), descriptor).map(|entry| entry.published)
}

/// Godot's `Checkpoints.history`: the window's own server's checkpoints
/// (path, saved at, label) per tag, newest first, from the watcher's cache,
/// so the palette never waits on a server. None for a retrying server.
pub(crate) fn saved_on(
    descriptor: &Path,
    translate: &impl Fn(&str) -> String,
    cx: &App,
) -> [Vec<(String, i64, String)>; 2] {
    saved_rows(histories(cx), descriptor, translate)
}

fn saved_rows(
    entries: &[History],
    descriptor: &Path,
    translate: &impl Fn(&str) -> String,
) -> [Vec<(String, i64, String)>; 2] {
    let rows = connected_on(entries, descriptor).and_then(|entry| entry.rows.as_ref());
    [0, 1].map(|index| {
        rows.into_iter()
            .flat_map(|rows| &rows[index])
            .map(|(label, path, saved_at)| (path.clone(), *saved_at, label.localized(translate)))
            .collect()
    })
}

pub(super) fn submenu(
    tag: &'static str,
    title: &str,
    translate: &impl Fn(&str) -> String,
    cx: &App,
) -> MenuItem {
    let empty = |label| MenuItem::action(translate(label), EmptyHistory).disabled(true);
    let mut machines = Vec::new();
    for entry in cx
        .try_global::<Histories>()
        .into_iter()
        .flat_map(|h| &h.0)
        .filter(|entry| entry.connected)
    {
        let mut items: Vec<_> = entry
            .rows
            .iter()
            .flat_map(|rows| &rows[usize::from(tag == "auto")])
            .map(|(label, path, _)| {
                MenuItem::action(
                    label.localized(translate),
                    RestoreRecord {
                        tag,
                        path: path.clone(),
                        descriptor: entry.descriptor.clone(),
                    },
                )
            })
            .collect();
        if items.is_empty() {
            items.push(empty(entry.placeholder()));
        }
        machines.push(MenuItem::submenu(Menu {
            name: entry
                .name
                .clone()
                .unwrap_or_else(|| translate("This Computer"))
                .into(),
            items,
            disabled: false,
        }));
    }
    if machines.is_empty() {
        machines.push(empty("No checkpoints"));
    }
    MenuItem::submenu(Menu {
        name: translate(title).into(),
        items: machines,
        disabled: false,
    })
}

fn checked_rows(list: &Value) -> Result<Rows> {
    let entries = list.as_array().context("Invalid checkpoint list")?;
    let rows = history_rows(list);
    ensure!(rows.len() == entries.len(), "Invalid checkpoint row");
    Ok(rows)
}

/// Runs a CLI call with a deadline, so a stuck local server cannot hold its
/// history refresh forever. The child is killed on timeout.
fn output_within(mut command: Command, timeout: Duration) -> Result<std::process::Output> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = read_pipe(child.stdout.take());
    let stderr = read_pipe(child.stderr.take());
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(
                "Checkpoint history timed out after {} ms",
                timeout.as_millis()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let join = |pipe: std::thread::JoinHandle<Vec<u8>>| pipe.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout: join(stdout),
        stderr: join(stderr),
    })
}

fn read_pipe<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    })
}

fn list_local(descriptor: &Path, tag: &str) -> Result<Rows> {
    let mut command = Command::new(crate::cli_binary()?);
    command
        .env("GRAFFITTY_SERVER_DESCRIPTOR", descriptor)
        .args(["checkpoint", "list", "--tag", tag]);
    let output = output_within(command, LOCAL_TIMEOUT)?;
    cli_status(&output)?;
    checked_rows(&serde_json::from_slice(&output.stdout)?)
}

async fn fetch(machine: &Machine, cx: &mut gpui::AsyncApp) -> Result<[Rows; 2]> {
    if machine.handle.is_none() {
        let descriptor = machine.descriptor.clone();
        return cx
            .background_spawn(async move {
                Ok([
                    list_local(&descriptor, "manual")?,
                    list_local(&descriptor, "auto")?,
                ])
            })
            .await;
    }
    let info = machine
        .request(json!({"type":"checkpoint_info","history_only":true}), cx)
        .await?;
    Ok([checked_rows(&info["manual"])?, checked_rows(&info["auto"])?])
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn directory_stamp() -> Stamp {
    ["manual", "auto"].map(|tag| {
        let path = graffitty_platform::checkpoint_paths::directory(tag).ok()?;
        std::fs::metadata(path).ok()?.modified().ok()
    })
}

/// Refreshes any open command palette when connected machines or checkpoint
/// history change, so Restore Checkpoint updates without typing.
fn refresh_palettes(cx: &mut App) {
    let handles: Vec<_> = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Desktop>())
        .collect();
    for handle in handles {
        let _ = handle.update(cx, |ui, _, cx| ui.watch_palette(cx));
    }
}

pub(crate) fn watch(cx: &mut App) {
    cx.default_global::<Refresh>();
    cx.default_global::<Histories>();
    cx.spawn(async move |cx| {
        let mut ticket = 0u64;
        loop {
            let (machines, waiting) =
                cx.update(|cx| (Machine::all(None, cx), Machine::waiting(cx)));
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let stamp = [None; 2];
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let stamp = if machines.iter().any(|m| m.local) {
                cx.background_spawn(async { directory_stamp() }).await
            } else {
                [None; 2]
            };
            ticket += 1;
            let sources: Vec<_> = machines
                .iter()
                .map(|machine| Source {
                    descriptor: machine.descriptor.clone(),
                    name: (!machine.local).then(|| machine.label.clone()),
                    connection: machine.connection(),
                    stamp: if machine.local { stamp } else { [None; 2] },
                })
                .collect();
            cx.update(|cx| {
                let revision = cx.global::<Refresh>().0.get();
                let (requests, changed) = reconcile(
                    &mut cx.global_mut::<Histories>().0,
                    &sources,
                    &waiting,
                    Instant::now(),
                    revision,
                    ticket,
                );
                if changed {
                    install(&cx.global::<language::Preference>().0, cx);
                    refresh_palettes(cx);
                }
                // Publish each result immediately, even while other servers are still busy.
                for index in requests {
                    let machine = machines[index].clone();
                    cx.spawn(async move |cx| {
                        let rows = fetch(&machine, cx).await.ok();
                        cx.update(|cx| {
                            let updated = cx
                                .global_mut::<Histories>()
                                .0
                                .iter_mut()
                                .find(|e| e.descriptor == machine.descriptor)
                                .is_some_and(|entry| entry.finish(Instant::now(), ticket, rows));
                            if updated {
                                install(&cx.global::<language::Preference>().0, cx);
                                refresh_palettes(cx);
                            }
                        });
                    })
                    .detach();
                }
            });
            cx.background_executor().timer(Duration::from_secs(1)).await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{
        Duration, History, Instant, PathBuf, REFRESH, RETRY, Rows, Source, SystemTime, Value,
        by_machine, checked_rows, json, reconcile, history_source, saved_rows,
    };

    /// Godot's command line lists the focused window's server. A remote
    /// window's palette gets that server's rows, never This Computer's, and
    /// a retrying server lists nothing until it reconnects.
    #[test]
    fn the_palette_lists_the_windows_own_server() {
        use super::RowLabel;
        let record = |age: &str| RowLabel::Record { age: age.into(), counts: [1, 1, 1, 0] };
        let mut local = History::new(PathBuf::from("/local"), None);
        local.rows = Some([vec![(record("1m"), "/local/m1.json".into(), 30)], vec![]]);
        let mut remote = History::new(PathBuf::from("/remote"), Some("Studio".into()));
        remote.rows = Some([
            vec![(record("2m"), "/remote/m1.json".into(), 20)],
            vec![(record("3m"), "/remote/a1.json".into(), 10)],
        ]);
        let entries = [local, remote];
        let paths = |descriptor: &str| -> [Vec<String>; 2] {
            saved_rows(&entries, std::path::Path::new(descriptor), &|s| s.to_owned())
                .map(|rows| rows.into_iter().map(|(path, ..)| path).collect())
        };
        assert_eq!(paths("/remote"), [vec!["/remote/m1.json".to_owned()], vec!["/remote/a1.json".to_owned()]]);
        assert_eq!(paths("/local"), [vec!["/local/m1.json".to_owned()], vec![]]);
        assert_eq!(paths("/elsewhere"), [Vec::<String>::new(), vec![]], "an unlisted server has none");
        let [manual, _] = saved_rows(&entries, std::path::Path::new("/remote"), &|s| s.to_owned());
        assert_eq!(manual[0].1, 20, "saved_at travels with its row");
        let mut retrying = entries;
        retrying[1].disconnect();
        assert_eq!(saved_rows(&retrying, std::path::Path::new("/remote"), &|s| s.to_owned()), [vec![], vec![]]);
    }

    /// An open palette refreshes its RestoreCheckpoint row when a server comes or goes.
    #[test]
    fn the_palette_source_changes_when_a_server_connects_or_drops() {
        let local = || History::new(PathBuf::from("local"), None);
        let alone = [local()];
        let before = history_source(&alone);
        assert!(!before.1);
        let joined = [local(), entry()];
        let with_server = history_source(&joined);
        assert_eq!(with_server.0, before.0);
        assert_ne!(with_server, before);
        assert_eq!(history_source(&alone), before);
        // A phone has no This Computer: one server still asks for a machine.
        assert_eq!(history_source(&[entry()]), (None, true));
        assert_eq!(history_source(&[]), (None, false));
    }

    #[test]
    fn the_palette_asks_for_a_machine_unless_only_this_computer_is_listed() {
        assert!(!by_machine([].into_iter()));
        assert!(!by_machine([true].into_iter()));
        assert!(by_machine([false].into_iter()));
        assert!(by_machine([true, false].into_iter()));
        assert!(by_machine([false, false].into_iter()));
    }

    fn entry() -> History {
        History::new(PathBuf::from("server"), Some("Server".into()))
    }

    #[test]
    fn failed_refresh_keeps_previous_rows_and_retries_after_five_seconds() {
        let now = Instant::now();
        let mut history = entry();
        assert_eq!(history.placeholder(), "Loading checkpoint history…");
        assert!(history.start(now, 0, [None; 2], 1));
        assert!(history.finish(now, 1, None));
        assert_eq!(history.placeholder(), "History unavailable");
        assert!(!history.start(now + RETRY / 2, 0, [None; 2], 2));
        let now = now + RETRY;
        assert!(history.start(now, 0, [None; 2], 3));
        let rows = checked_rows(&json!([{"path":"saved","saved_at":123}])).unwrap();
        assert!(history.finish(now, 3, Some([rows, vec![]])));
        assert!(history.start(now, 1, [None; 2], 4));
        assert!(!history.finish(now, 4, None));
        assert_eq!(history.rows.as_ref().unwrap()[0][0].1, "saved");
        assert!(history.start(now + RETRY, 1, [None; 2], 5));
        assert!(history.finish(now + RETRY, 5, Some(Default::default())));
        assert_eq!(history.placeholder(), "No checkpoints");
        assert!(checked_rows(&Value::Null).is_err());
        assert!(checked_rows(&json!([{}])).is_err());
    }

    #[test]
    fn a_slow_server_does_not_block_directory_changes_or_refreshes_on_another() {
        let now = Instant::now();
        let mut slow = entry();
        let mut local = entry();
        assert!(slow.start(now, 0, [None; 2], 1));
        assert!(local.start(now, 0, [None; 2], 1));
        assert!(local.finish(now, 1, Some(Default::default())));
        assert_eq!(local.published, 1);
        assert!(!local.start(now, 0, [None; 2], 2));
        let stamp = [None, Some(SystemTime::UNIX_EPOCH)];
        assert!(local.start(now, 0, stamp, 3));
        assert!(!local.start(now, 1, stamp, 4));
        assert!(!local.finish(now, 3, Some(Default::default())));
        assert_eq!(local.published, 1);
        assert!(local.start(now, 1, stamp, 5));
        assert!(!slow.start(now + REFRESH, 1, [None; 2], 5));
        let mut reconnected = entry();
        assert!(reconnected.start(now, 1, [None; 2], 6));
        assert!(!reconnected.finish(now, 1, None));
        assert_eq!(reconnected.pending, Some(6));
    }

    fn source(name: Option<&str>, connection: Option<(u64, u64)>) -> Source {
        Source {
            descriptor: PathBuf::from(name.unwrap_or("local")),
            name: name.map(Into::into),
            connection,
            stamp: [None; 2],
        }
    }

    fn rows(path: &str) -> Option<[Rows; 2]> {
        let saved = checked_rows(&json!([{"path": path, "saved_at": 1}])).unwrap();
        Some([saved, vec![]])
    }

    fn names(entries: &[History]) -> Vec<Option<&str>> {
        entries.iter().map(|e| e.name.as_deref()).collect()
    }

    fn visible_names(entries: &[History]) -> Vec<Option<&str>> {
        entries
            .iter()
            .filter(|e| e.connected)
            .map(|e| e.name.as_deref())
            .collect()
    }

    fn finish(
        entries: &mut [History],
        name: Option<&str>,
        now: Instant,
        ticket: u64,
        rows: Option<[Rows; 2]>,
    ) -> bool {
        let entry = entries
            .iter_mut()
            .find(|e| e.name.as_deref() == name)
            .unwrap();
        entry.finish(now, ticket, rows)
    }

    #[test]
    fn one_slow_or_lost_server_neither_hides_nor_blocks_the_others() {
        let now = Instant::now();
        let mut entries = Vec::new();
        let alpha = |generation| source(Some("Alpha"), Some((1, generation)));
        let beta = source(Some("Beta"), Some((2, 1)));
        let all = [beta, source(None, None), alpha(1)];

        let (requests, changed) = reconcile(&mut entries, &all, &[], now, 0, 1);
        assert_eq!((requests, changed), (vec![0, 1, 2], true));
        assert_eq!(names(&entries), [None, Some("Alpha"), Some("Beta")]);
        for name in [None, Some("Alpha"), Some("Beta")] {
            assert!(finish(&mut entries, name, now, 1, rows("first")));
        }

        // Alpha stalls on the next refresh; the others still refresh and publish.
        let (requests, changed) = reconcile(&mut entries, &all, &[], now, 1, 2);
        assert_eq!((requests, changed), (vec![0, 1, 2], false));
        assert!(finish(&mut entries, Some("Beta"), now, 2, rows("second")));
        assert!(finish(&mut entries, None, now, 2, rows("second")));
        let (requests, _) = reconcile(&mut entries, &all, &[], now, 2, 3);
        assert_eq!(
            requests,
            [0, 1],
            "Alpha is still pending and must not block Beta or local"
        );

        // Alpha's connection drops into temporary retry: hidden from menus and
        // without requests, while keeping its cached rows for reconnect.
        let alpha_path = PathBuf::from("Alpha");
        let connected = [source(Some("Beta"), Some((2, 1))), source(None, None)];
        let (requests, changed) = reconcile(
            &mut entries,
            &connected,
            &[alpha_path.clone()],
            now + RETRY,
            3,
            4,
        );
        assert_eq!(requests, Vec::<usize>::new());
        assert!(changed);
        assert_eq!(visible_names(&entries), [None, Some("Beta")]);
        assert_eq!(names(&entries), [None, Some("Alpha"), Some("Beta")]);
        assert!(!entries[1].connected);
        assert_eq!(entries[1].rows.as_ref().unwrap()[0][0].1, "first");
        assert!(!finish(&mut entries, Some("Alpha"), now, 2, rows("stale")));
        assert_eq!(entries[1].rows.as_ref().unwrap()[0][0].1, "first");

        // Staying in retry does not rebuild menus again.
        let (requests, changed) = reconcile(
            &mut entries,
            &connected,
            &[alpha_path.clone()],
            now + RETRY,
            3,
            5,
        );
        assert_eq!((requests, changed), (vec![], false));

        // It reconnects: menu shows cached rows immediately and starts a fresh fetch.
        let back = [connected[0].clone(), connected[1].clone(), alpha(2)];
        let (requests, changed) = reconcile(&mut entries, &back, &[], now + RETRY, 3, 6);
        assert_eq!((requests, changed), (vec![2], true));
        assert_eq!(visible_names(&entries), [None, Some("Alpha"), Some("Beta")]);
        assert_eq!(entries[1].rows.as_ref().unwrap()[0][0].1, "first");
        assert!(!finish(&mut entries, Some("Alpha"), now, 2, rows("stale")));
        assert!(finish(&mut entries, Some("Alpha"), now, 6, rows("fresh")));
        assert_eq!(entries[1].rows.as_ref().unwrap()[0][0].1, "fresh");

        // Its window closes: the entry goes.
        let (_, changed) = reconcile(&mut entries, &connected, &[], now + REFRESH, 3, 7);
        assert!(changed);
        assert_eq!(visible_names(&entries), [None, Some("Beta")]);
        assert_eq!(names(&entries), [None, Some("Beta")]);
    }

    #[test]
    fn transient_retry_hides_server_from_palette_and_menu_while_preserving_cache() {
        let now = Instant::now();
        let mut entries = Vec::new();
        let local = source(None, None);
        let remote = |generation| source(Some("Remote"), Some((1, generation)));
        let remote_path = PathBuf::from("Remote");

        let (requests, changed) =
            reconcile(&mut entries, &[local.clone(), remote(1)], &[], now, 0, 1);
        assert_eq!((requests, changed), (vec![0, 1], true));
        assert!(finish(&mut entries, None, now, 1, rows("local-1")));
        assert!(finish(&mut entries, Some("Remote"), now, 1, rows("remote-1")));
        assert!(history_source(&entries).1);

        // Temporary retry hides Remote from menus and palette without dropping cached rows.
        let (requests, changed) = reconcile(
            &mut entries,
            &[local.clone()],
            &[remote_path.clone()],
            now + RETRY,
            0,
            2,
        );
        assert_eq!((requests, changed), (vec![], true));
        assert_eq!(visible_names(&entries), [None]);
        assert!(!history_source(&entries).1);
        let cached = entries
            .iter()
            .find(|e| e.descriptor == remote_path)
            .unwrap();
        assert!(!cached.connected);
        assert_eq!(cached.rows.as_ref().unwrap()[0][0].1, "remote-1");

        // Reconnect restores visibility with cached rows immediately and refreshes.
        let (requests, changed) = reconcile(
            &mut entries,
            &[local.clone(), remote(2)],
            &[],
            now + RETRY,
            0,
            3,
        );
        assert_eq!((requests, changed), (vec![1], true));
        assert_eq!(visible_names(&entries), [None, Some("Remote")]);
        assert!(history_source(&entries).1);
        // Even if the first post-reconnect refresh fails, preserved rows stay intact.
        assert!(!finish(&mut entries, Some("Remote"), now + RETRY, 3, None));
        assert_eq!(
            entries
                .iter()
                .find(|e| e.descriptor == remote_path)
                .unwrap()
                .rows
                .as_ref()
                .unwrap()[0][0]
                .1,
            "remote-1"
        );

        // Explicit disconnect drops Remote immediately and updates palette source.
        let (requests, changed) =
            reconcile(&mut entries, &[local.clone()], &[], now + RETRY, 0, 4);
        assert_eq!((requests, changed), (vec![], true));
        assert_eq!(names(&entries), [None]);
        assert!(!history_source(&entries).1);

        // Mobile (no This Computer): transient disconnect hides Remote and drops by_machine.
        let mut mobile = Vec::new();
        reconcile(&mut mobile, &[remote(1)], &[], now, 0, 1);
        assert!(finish(&mut mobile, Some("Remote"), now, 1, rows("remote-1")));
        assert_eq!(history_source(&mobile), (None, true));
        let (requests, changed) =
            reconcile(&mut mobile, &[], &[remote_path.clone()], now + RETRY, 0, 2);
        assert_eq!((requests, changed), (vec![], true));
        assert_eq!(history_source(&mobile), (None, false));
        assert_eq!(mobile[0].rows.as_ref().unwrap()[0][0].1, "remote-1");
        // Recovery stops (no longer in waiting): cache is removed without spurious menu change.
        let (requests, changed) = reconcile(&mut mobile, &[], &[], now + RETRY, 0, 3);
        assert_eq!((requests, changed), (vec![], false));
        assert!(mobile.is_empty());
    }

    #[test]
    fn this_computer_stays_first_while_servers_come_and_go() {
        let now = Instant::now();
        let mut entries = Vec::new();
        let zed = source(Some("Zed"), Some((1, 1)));
        reconcile(
            &mut entries,
            &[zed.clone(), source(None, None)],
            &[],
            now,
            0,
            1,
        );
        let (_, changed) = reconcile(
            &mut entries,
            &[source(Some("Alpha"), Some((2, 1))), source(None, None)],
            &[zed.descriptor.clone()],
            now,
            0,
            2,
        );
        assert!(changed);
        assert_eq!(visible_names(&entries), [None, Some("Alpha")]);
        assert_eq!(names(&entries), [None, Some("Alpha"), Some("Zed")]);
        // Without This Computer (mobile), remote servers keep their order.
        reconcile(
            &mut entries,
            &[source(Some("Alpha"), Some((2, 1)))],
            &[zed.descriptor.clone()],
            now,
            0,
            3,
        );
        assert_eq!(visible_names(&entries), [Some("Alpha")]);
        assert_eq!(names(&entries), [Some("Alpha"), Some("Zed")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_stuck_local_cli_times_out_and_is_killed() {
        let started = Instant::now();
        let mut command = super::Command::new("sleep");
        command.arg("30");
        let error = super::output_within(command, Duration::from_millis(200)).unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let mut command = super::Command::new("printf");
        command.arg("[]");
        let output = super::output_within(command, Duration::from_secs(5)).unwrap();
        assert_eq!(output.stdout, b"[]");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn cli_runner_preserves_utf8_json_stdout_drains_large_stderr_and_reports_exit_code() {
        let make = |exit_code: u8| {
            #[cfg(unix)]
            let command = {
                let mut cmd = super::Command::new("/bin/sh");
                cmd.args([
                    "-c",
                    &format!(
                        r#"head -c 200000 /dev/zero | tr '\0' x >&2; printf '{{"t":"한글 Ω ❯"}}'; exit {exit_code}"#
                    ),
                ]);
                cmd
            };
            #[cfg(windows)]
            let command = {
                let mut cmd = super::Command::new("powershell.exe");
                cmd.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-Command",
                    &format!(
                        r#"$q = [char]34; $o = [Console]::OpenStandardOutput(); $b = [Text.Encoding]::UTF8.GetBytes('{{' + $q + 't' + $q + ':' + $q + '한글 Ω ❯' + $q + '}}'); [Console]::Error.Write('x' * 200000); $o.Write($b, 0, $b.Length); exit {exit_code}"#
                    ),
                ]);
                cmd
            };
            command
        };

        let output = super::output_within(make(3), Duration::from_secs(5)).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(String::from_utf8(output.stdout.clone()).unwrap(), r#"{"t":"한글 Ω ❯"}"#);
        assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), json!({"t": "한글 Ω ❯"}));
        assert_eq!(output.stderr.len(), 200_000);
        assert!(output.stderr.iter().all(|&b| b == b'x'));
        let err = super::cli_status(&output).unwrap_err();
        assert_eq!(err.to_string().len(), 200_000);

        let ok_output = super::output_within(make(0), Duration::from_secs(5)).unwrap();
        super::cli_status(&ok_output).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&ok_output.stdout).unwrap(), json!({"t": "한글 Ω ❯"}));
        assert_eq!(ok_output.stderr.len(), 200_000);
    }
}
