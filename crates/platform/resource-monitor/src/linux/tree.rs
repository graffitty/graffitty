//! Sums a process tree from `/proc`, which needs no special permission.
//!
//! - A process seen once stays a member after its parent exits.
//! - A parent's counters include the CPU time of the children it reaped.
use super::super::{ProcessSnapshot, Reading};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Linux reports CPU times to programs in hundredths of a second.
const TICK_NS: u64 = 10_000_000;
/// How long the terminals share one list of the computer's processes.
const LIST_AGE: Duration = Duration::from_millis(400);
/// Reading a process's exact memory may take this part of the time, at most.
const EXACT_SHARE: u32 = 50;

#[derive(Clone, Debug, PartialEq)]
struct Stat {
    name: String,
    parent: u32,
    start: u64,
    user: u64,
    system: u64,
}

fn parse_stat(stat: &str) -> Option<Stat> {
    // A name may hold spaces and parentheses.
    let (head, tail) = stat.rsplit_once(')')?;
    let fields: Vec<_> = tail.split_whitespace().collect();
    let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
    Some(Stat {
        name: head.split_once('(')?.1.to_owned(),
        parent: number(1)?.try_into().ok()?,
        user: (number(11)? + number(13)?) * TICK_NS,
        system: (number(12)? + number(14)?) * TICK_NS,
        start: number(19)?,
    })
}

/// The sum of these `Name:  123 kB` lines, in bytes.
fn kilobytes(text: &str, names: &[&str]) -> Option<u64> {
    let mut found = None;
    for line in text.lines() {
        if let Some((name, value)) = line.split_once(':')
            && names.contains(&name)
            && let Some(value) = value.split_whitespace().next().and_then(|v| v.parse::<u64>().ok())
        {
            found = Some(found.unwrap_or(0) + value * 1024);
        }
    }
    found
}

/// Every process by its parent.
type Children = HashMap<u32, Vec<(u32, u64)>>;

fn list(proc: &Path) -> Result<Children, String> {
    let mut children = Children::new();
    for entry in fs::read_dir(proc).map_err(|e| e.to_string())? {
        let Some(pid) = entry.ok().and_then(|entry| entry.file_name().to_str()?.parse::<u32>().ok()) else {
            continue;
        };
        if let Some(stat) = stat(proc, pid) {
            children.entry(stat.parent).or_default().push((pid, stat.start));
        }
    }
    Ok(children)
}

fn stat(proc: &Path, pid: u32) -> Option<Stat> {
    // Not UTF-8 is possible: a program chooses its own name.
    let bytes = fs::read(proc.join(pid.to_string()).join("stat")).ok()?;
    parse_stat(&String::from_utf8_lossy(&bytes))
}

/// One list serves every terminal sampled at about the same time.
fn shared_list() -> Result<Arc<Children>, String> {
    static LIST: Mutex<Option<(Instant, Arc<Children>)>> = Mutex::new(None);
    let mut shared = LIST.lock().map_err(|e| e.to_string())?;
    if let Some((at, children)) = &*shared
        && at.elapsed() < LIST_AGE
    {
        return Ok(children.clone());
    }
    let children = Arc::new(list(Path::new("/proc"))?);
    *shared = Some((Instant::now(), children.clone()));
    Ok(children)
}

/// A process's memory when it was last measured exactly.
struct Exact {
    bytes: u64,
    private: u64,
    again: Instant,
}

struct Member {
    start: u64,
    exact: Option<Exact>,
}
impl Member {
    fn new(start: u64) -> Self {
        Self { start, exact: None }
    }
    /// Shared memory counts in equal parts for the processes that share it.
    /// The kernel walks all of a process's memory for that, so between exact
    /// readings the change in private memory is added to the last one.
    fn memory(&mut self, process: &Path) -> u64 {
        let status = fs::read(process.join("status")).unwrap_or_default();
        let status = String::from_utf8_lossy(&status);
        let private = kilobytes(&status, &["RssAnon"]).or_else(|| kilobytes(&status, &["VmRSS"]));
        // A process that has exited but is not reaped yet uses none.
        let Some(private) = private else { return 0 };
        let now = Instant::now();
        if self.exact.as_ref().is_none_or(|exact| exact.again <= now) {
            // Another user's process, as under sudo, keeps this from us.
            let bytes = fs::read_to_string(process.join("smaps_rollup"))
                .ok()
                .and_then(|text| kilobytes(&text, &["Pss"]));
            self.exact = bytes.map(|bytes| Exact { bytes, private, again: Instant::now() + now.elapsed() * EXACT_SHARE });
        }
        match &self.exact {
            Some(exact) => exact.bytes.saturating_add(private).saturating_sub(exact.private),
            None => private,
        }
    }
}

pub(in super::super) struct Tree {
    proc: PathBuf,
    // Only live processes are kept, so this does not grow.
    known: HashMap<u32, Member>,
}
impl Tree {
    pub fn new(pid: u32) -> Result<Self, String> {
        Self::at(PathBuf::from("/proc"), pid)
    }
    fn at(proc: PathBuf, pid: u32) -> Result<Self, String> {
        let root = stat(&proc, pid).ok_or_else(|| format!("Cannot find process {pid}"))?;
        Ok(Self { proc, known: HashMap::from([(pid, Member::new(root.start))]) })
    }
    pub fn sample(&mut self) -> Result<Reading, String> {
        self.sample_with(&*shared_list()?)
    }
    fn sample_with(&mut self, children: &Children) -> Result<Reading, String> {
        let mut gap = false;
        // Known processes first: a child may outlive the parent that led here.
        let mut todo: Vec<(u32, u64)> = self.known.iter().map(|(pid, member)| (*pid, member.start)).collect();
        let mut visited = HashSet::new();
        while let Some((pid, start)) = todo.pop() {
            if !visited.insert(pid) {
                continue;
            }
            for &(child, born) in children.get(&pid).into_iter().flatten() {
                // An older child belongs to an earlier process with this ID.
                if born >= start && !self.known.contains_key(&child) {
                    self.known.insert(child, Member::new(born));
                    todo.push((child, born));
                }
            }
        }
        // A parent takes over the counters of a child that it reaps. Read all
        // of them again if one went away in between.
        for _ in 0..3 {
            let mut readings = Vec::with_capacity(self.known.len());
            let mut left = Vec::new();
            for (pid, member) in &self.known {
                match stat(&self.proc, *pid) {
                    Some(stat) if stat.start == member.start => readings.push((*pid, stat)),
                    other => left.push((*pid, other.is_some())),
                }
            }
            let gone = |(pid, now): &(u32, Stat)| match stat(&self.proc, *pid) {
                Some(again) if again.start == now.start => None,
                other => Some((*pid, other.is_some())),
            };
            left.extend(readings.iter().filter_map(gone));
            if !left.is_empty() {
                for (pid, reused) in left {
                    self.known.remove(&pid);
                    gap |= reused;
                }
                continue;
            }
            let mut result = Reading { gap, ..Reading::default() };
            for (pid, stat) in readings {
                let memory = self.known.get_mut(&pid).map_or(0, |member| member.memory(&self.proc.join(pid.to_string())));
                result.user += stat.user;
                result.system += stat.system;
                result.memory += memory;
                result.processes.push(ProcessSnapshot { pid, parent: stat.parent, start: stat.start, name: stat.name, memory });
            }
            result.processes.sort_by_key(|p| p.pid);
            return Ok(result);
        }
        Err("Processes changed too quickly; retry next interval".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up `/proc`.
    struct Proc(PathBuf);
    impl Proc {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("gft-proc-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        /// `cpu`: user, system, and the same for reaped children, in ticks.
        fn put(&self, pid: u32, parent: u32, start: u64, cpu: [u64; 4]) {
            let [user, system, reaped_user, reaped_system] = cpu;
            let path = self.0.join(pid.to_string());
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("stat"), format!(
                "{pid} (a ) (b) S {parent} 1 1 0 -1 0 0 0 0 0 {user} {system} {reaped_user} {reaped_system} 20 0 1 0 {start} 0 0\n")).unwrap();
            fs::write(path.join("status"), "Name:\ta\nVmRSS:\t 90 kB\nRssAnon:\t 10 kB\n").unwrap();
        }
        fn end(&self, pid: u32) {
            fs::remove_dir_all(self.0.join(pid.to_string())).unwrap();
        }
        fn sample(&self, tree: &mut Tree) -> Reading {
            tree.sample_with(&list(&self.0).unwrap()).unwrap()
        }
        fn pids(&self, tree: &mut Tree) -> Vec<u32> {
            self.sample(tree).processes.iter().map(|p| p.pid).collect()
        }
    }
    impl Drop for Proc {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sums_every_descendant_and_no_other_process() {
        let proc = Proc::new("sum");
        proc.put(10, 1, 100, [1, 2, 3, 4]);
        proc.put(11, 10, 110, [10, 0, 0, 0]);
        proc.put(12, 11, 120, [0, 20, 0, 0]);
        proc.put(13, 1, 130, [500, 500, 0, 0]);
        let mut tree = Tree::at(proc.0.clone(), 10).unwrap();
        let reading = proc.sample(&mut tree);
        assert_eq!((reading.user, reading.system), (14 * TICK_NS, 26 * TICK_NS));
        assert_eq!(reading.memory, 30 * 1024);
        assert_eq!(reading.processes.iter().map(|p| p.pid).collect::<Vec<_>>(), [10, 11, 12]);
        assert_eq!(reading.processes[0].name, "a ) (b");
        assert!(!reading.gap);
    }

    #[test]
    fn a_reaped_child_keeps_its_cpu_time_in_the_total() {
        let proc = Proc::new("reaped");
        proc.put(10, 1, 100, [1, 0, 0, 0]);
        proc.put(11, 10, 110, [40, 0, 0, 0]);
        let mut tree = Tree::at(proc.0.clone(), 10).unwrap();
        let before = proc.sample(&mut tree);
        proc.end(11);
        proc.put(10, 1, 100, [1, 0, 41, 0]);
        let after = proc.sample(&mut tree);
        assert_eq!(after.user - before.user, TICK_NS);
        assert!(!after.gap);
    }

    #[test]
    fn a_child_stays_after_its_parent_ends_and_a_reused_id_does_not_join() {
        let proc = Proc::new("reuse");
        proc.put(10, 1, 100, [0; 4]);
        proc.put(11, 10, 110, [0; 4]);
        proc.put(12, 11, 120, [0; 4]);
        let mut tree = Tree::at(proc.0.clone(), 10).unwrap();
        assert_eq!(proc.pids(&mut tree), [10, 11, 12]);
        proc.end(11);
        proc.put(12, 1, 120, [0; 4]);
        assert_eq!(proc.pids(&mut tree), [10, 12], "it now belongs to init");
        proc.put(12, 1, 900, [0; 4]);
        let reading = proc.sample(&mut tree);
        assert!(reading.gap, "another process has the ID");
        assert_eq!(reading.processes.len(), 1);
        proc.end(10);
        assert!(proc.pids(&mut tree).is_empty(), "the terminal has exited");
    }

    #[test]
    fn exact_memory_follows_private_memory_between_readings() {
        let proc = Proc::new("memory");
        proc.put(10, 1, 100, [0; 4]);
        let process = proc.0.join("10");
        fs::write(process.join("smaps_rollup"), "00-ff ---p 00 00:00 0 [rollup]\nRss: 90 kB\nPss: 25 kB\nPss_Anon: 7 kB\n").unwrap();
        let mut member = Member::new(100);
        assert_eq!(member.memory(&process), 25 * 1024);
        member.exact.as_mut().unwrap().again = Instant::now() + Duration::from_secs(60);
        fs::write(process.join("status"), "VmRSS:\t 95 kB\nRssAnon:\t 14 kB\n").unwrap();
        assert_eq!(member.memory(&process), 29 * 1024);
        fs::write(process.join("status"), "Name:\ta\nState:\tZ (zombie)\n").unwrap();
        assert_eq!(member.memory(&process), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn measures_a_real_tree_without_a_cgroup() {
        // Two busy children, one of them short-lived and reaped by the shell.
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sh -c 'i=0; while [ $i -lt 200000 ]; do i=$((i+1)); done'; sleep 5 & wait"])
            .spawn()
            .unwrap();
        let mut tree = Tree::new(child.id()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let reading = tree.sample().unwrap();
            if reading.processes.iter().any(|p| p.name == "sleep") {
                assert!(reading.user > 0, "the finished child's CPU time stays");
                assert!(reading.memory > 0);
                assert!(!reading.gap);
                break;
            }
            assert!(Instant::now() < deadline, "the tree was not found");
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}
