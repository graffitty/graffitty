//! The whole computer's usage: every program, not only the terminals that
//! `Service` accounts for. Everything here says `system` for that reason.
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// `None`: this computer does not tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemUsage {
    /// 100 is every core busy.
    pub system_cpu_percent: Option<f64>,
    /// The average over all GPUs and, where a reading is cheap, over the time
    /// since the last sample.
    pub system_gpu_percent: Option<f64>,
    pub system_memory_used: Option<u64>,
    pub system_memory_total: Option<u64>,
    pub system_battery_percent: Option<f64>,
    pub system_ac_power: Option<bool>,
}

#[derive(Default)]
struct State {
    active: bool,
    stopped: bool,
    revision: u64,
    usage: SystemUsage,
}

/// Samples on its own thread, only while someone looks.
pub struct SystemMonitor {
    shared: Arc<(Mutex<State>, Condvar)>,
}

/// CPU usage is a difference: the first sample follows this long after a start.
const FIRST: Duration = Duration::from_millis(500);
/// A GPU tells only its load right now, which jumps: read it this often between
/// samples, or less often to stay within `GPU_READINGS`.
const GPU_STEP: Duration = Duration::from_millis(500);
const GPU_READINGS: u32 = 20;

impl SystemMonitor {
    pub fn new(refresh: Duration) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let worker = shared.clone();
        // Not joined: a stuck GPU driver must not hold up the server's exit.
        std::thread::Builder::new().name("system-usage".into()).spawn(move || run(&worker, refresh))?;
        Ok(Self { shared })
    }

    pub fn set_active(&self, active: bool) {
        let mut state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.active != active {
            state.active = active;
            self.shared.1.notify_all();
        }
    }

    /// The latest sample and its number; `None` before the first.
    pub fn latest(&self) -> Option<(u64, SystemUsage)> {
        let state = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        (state.revision > 0).then(|| (state.revision, state.usage.clone()))
    }
}

impl Drop for SystemMonitor {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).stopped = true;
        self.shared.1.notify_all();
    }
}

fn run((state, changed): &(Mutex<State>, Condvar), refresh: Duration) {
    let mut gpu = Nvidia::default();
    loop {
        let waiting = state.lock().unwrap_or_else(|e| e.into_inner());
        let waiting = changed.wait_while(waiting, |s| !s.active && !s.stopped).unwrap_or_else(|e| e.into_inner());
        if waiting.stopped { return; }
        drop(waiting);
        let mut before = os::cpu();
        let mut wait = FIRST;
        'active: loop {
            let due = Instant::now() + wait;
            let step = GPU_STEP.max(wait / GPU_READINGS);
            let mut gpu_readings = Vec::new();
            while let Some(left) = due.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) {
                let waiting = state.lock().unwrap_or_else(|e| e.into_inner());
                let (waiting, _) = changed.wait_timeout_while(waiting, left.min(step), |s| s.active && !s.stopped)
                    .unwrap_or_else(|e| e.into_inner());
                if waiting.stopped { return; }
                if !waiting.active { break 'active; }
                drop(waiting);
                gpu_readings.extend(os::gpu());
            }
            let now = os::cpu();
            let memory = os::memory();
            let (system_battery_percent, system_ac_power) = os::power();
            let usage = SystemUsage {
                system_cpu_percent: before.zip(now).and_then(|(before, now)| busy_percent(before, now)),
                system_gpu_percent: mean(&gpu_readings).or_else(|| gpu.percent()),
                system_memory_used: memory.map(|m| m.0),
                system_memory_total: memory.map(|m| m.1),
                system_battery_percent,
                system_ac_power,
            };
            (before, wait) = (now, refresh);
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            state.usage = usage;
            state.revision += 1;
        }
    }
}

/// Counters are (busy, total) since the computer started.
fn busy_percent(before: (u64, u64), now: (u64, u64)) -> Option<f64> {
    let total = now.1.checked_sub(before.1).filter(|total| *total > 0)?;
    let busy = now.0.checked_sub(before.0)?;
    Some((busy as f64 / total as f64 * 100.).clamp(0., 100.))
}

/// `nvidia-smi`, on Linux and Windows. Looked up once.
#[derive(Default)]
struct Nvidia {
    missing: bool,
}
impl Nvidia {
    fn percent(&mut self) -> Option<f64> {
        if self.missing || cfg!(target_os = "macos") { return None; }
        let mut command = std::process::Command::new("nvidia-smi");
        command.args(["--query-gpu=utilization.gpu", "--format=csv,noheader,nounits"])
            .stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
        match command.output() {
            Ok(output) if output.status.success() => average(&String::from_utf8_lossy(&output.stdout)),
            Ok(_) => None,
            Err(_) => { self.missing = true; None }
        }
    }
}

/// The mean of the lines that are numbers; a GPU may answer "[N/A]".
fn average(lines: &str) -> Option<f64> {
    let values: Vec<f64> = lines.lines().filter_map(|line| line.trim().parse().ok()).collect();
    mean(&values)
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

#[cfg(target_os = "macos")]
mod os {
    unsafe extern "C" {
        fn trm_system_cpu(busy: *mut u64, total: *mut u64) -> i32;
        fn trm_system_memory(used: *mut u64, total: *mut u64) -> i32;
        fn trm_system_gpu(percent: *mut f64) -> i32;
        fn trm_system_power(battery: *mut f64, ac: *mut i32) -> i32;
    }
    fn pair(read: unsafe extern "C" fn(*mut u64, *mut u64) -> i32) -> Option<(u64, u64)> {
        let (mut a, mut b) = (0, 0);
        (unsafe { read(&mut a, &mut b) } == 0).then_some((a, b))
    }
    pub fn cpu() -> Option<(u64, u64)> { pair(trm_system_cpu) }
    pub fn memory() -> Option<(u64, u64)> { pair(trm_system_memory) }
    pub fn gpu() -> Option<f64> {
        let mut percent = 0.;
        (unsafe { trm_system_gpu(&mut percent) } == 0).then_some(percent)
    }
    /// The battery is negative without one.
    pub fn power() -> (Option<f64>, Option<bool>) {
        let (mut battery, mut ac) = (-1., 0);
        if unsafe { trm_system_power(&mut battery, &mut ac) } != 0 { return (None, None); }
        ((battery >= 0.).then_some(battery), Some(ac != 0))
    }
}

/// Also compiled for tests on macOS: it only reads files.
#[cfg(any(target_os = "linux", all(test, unix)))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod files {
    use std::{fs, path::Path};

    /// `/proc/stat`: user nice system idle iowait irq softirq steal. Guest
    /// time is already inside user time.
    pub fn cpu(stat: &str) -> Option<(u64, u64)> {
        let times: Vec<u64> = stat.lines().next()?.strip_prefix("cpu ")?.split_whitespace()
            .take(8).filter_map(|time| time.parse().ok()).collect();
        let total = times.iter().sum::<u64>();
        Some((total - times.get(3)? - times.get(4).unwrap_or(&0), total))
    }
    /// `/proc/meminfo`, as `free` reports it.
    pub fn memory(meminfo: &str) -> Option<(u64, u64)> {
        let kib = |name: &str| meminfo.lines().find_map(|line| line.strip_prefix(name)?
            .trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
        let total = kib("MemTotal:")?;
        Some((total.saturating_sub(kib("MemAvailable:")?) * 1024, total * 1024))
    }
    fn text(path: impl AsRef<Path>) -> String {
        fs::read_to_string(path).unwrap_or_default().trim().to_owned()
    }
    /// AMD's driver reports the load itself.
    pub fn gpu(drm: &Path) -> Option<f64> {
        let mut lines = String::new();
        for card in fs::read_dir(drm).ok()?.flatten() {
            // `card0`, not its connectors `card0-DP-1`.
            if !card.file_name().to_string_lossy().contains('-') {
                lines += &(text(card.path().join("device/gpu_busy_percent")) + "\n");
            }
        }
        super::average(&lines)
    }
    /// A computer without a battery runs on AC power.
    pub fn power(supplies: &Path) -> (Option<f64>, Option<bool>) {
        let (mut levels, mut discharging) = (String::new(), false);
        for supply in fs::read_dir(supplies).into_iter().flatten().flatten().map(|entry| entry.path()) {
            // `Device` is the battery of a mouse or keyboard.
            if text(supply.join("type")) == "Battery" && text(supply.join("scope")) != "Device" {
                levels += &(text(supply.join("capacity")) + "\n");
                discharging |= text(supply.join("status")) == "Discharging";
            }
        }
        (super::average(&levels), Some(!discharging))
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::files;
    use std::path::Path;
    pub fn cpu() -> Option<(u64, u64)> { files::cpu(&std::fs::read_to_string("/proc/stat").ok()?) }
    pub fn memory() -> Option<(u64, u64)> { files::memory(&std::fs::read_to_string("/proc/meminfo").ok()?) }
    pub fn gpu() -> Option<f64> { files::gpu(Path::new("/sys/class/drm")) }
    pub fn power() -> (Option<f64>, Option<bool>) { files::power(Path::new("/sys/class/power_supply")) }
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    pub fn cpu() -> Option<(u64, u64)> {
        let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 3];
        let [idle, kernel, user] = &mut times;
        if unsafe { GetSystemTimes(idle, kernel, user) } == 0 { return None; }
        let [idle, kernel, user] = times.map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
        // Kernel time includes idle time.
        Some(((kernel + user).saturating_sub(idle), kernel + user))
    }
    pub fn memory() -> Option<(u64, u64)> {
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
            .then(|| (status.ullTotalPhys - status.ullAvailPhys, status.ullTotalPhys))
    }
    pub fn gpu() -> Option<f64> { None }
    pub fn power() -> (Option<f64>, Option<bool>) {
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 { return (None, None); }
        // 255 is unknown for both.
        ((status.BatteryLifePercent <= 100).then_some(f64::from(status.BatteryLifePercent)),
            (status.ACLineStatus <= 1).then_some(status.ACLineStatus == 1))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod os {
    pub fn cpu() -> Option<(u64, u64)> { None }
    pub fn memory() -> Option<(u64, u64)> { None }
    pub fn gpu() -> Option<f64> { None }
    pub fn power() -> (Option<f64>, Option<bool>) { (None, None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_this_computer_only_while_someone_looks() {
        // macOS updates its CPU counters only every 0.1 to 0.25 s.
        let monitor = SystemMonitor::new(Duration::from_millis(300)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(monitor.latest().is_none(), "Nobody looks yet");
        monitor.set_active(true);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while monitor.latest().is_none_or(|(revision, _)| revision < 2) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let (_, usage) = monitor.latest().unwrap();
        println!("{usage:?}");
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            assert!(usage.system_cpu_percent.is_some_and(|cpu| (0. ..=100.).contains(&cpu)));
            assert!(usage.system_memory_used.unwrap() > 0 && usage.system_memory_used < usage.system_memory_total);
        }
        monitor.set_active(false);
        std::thread::sleep(Duration::from_millis(400));
        let paused = monitor.latest();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(monitor.latest(), paused);
    }

    #[test]
    fn a_percentage_needs_two_growing_counters() {
        assert_eq!(busy_percent((10, 100), (35, 200)), Some(25.));
        assert_eq!(busy_percent((10, 100), (10, 100)), None);
        assert_eq!(busy_percent((10, 100), (5, 50)), None, "The counters wrapped");
        assert_eq!(average("30\n[N/A]\n50\n"), Some(40.));
        assert_eq!(average("[N/A]\n"), None);
        assert_eq!(mean(&[51., 25., 74.]), Some(50.), "Readings between two samples");
    }

    #[cfg(unix)]
    #[test]
    fn linux_files_give_the_same_numbers_as_top_free_and_the_battery() {
        assert_eq!(files::cpu("cpu  10 5 15 60 10 0 0 0 7 0\ncpu0 1 1 1 1\n"), Some((30, 100)));
        assert_eq!(files::memory("MemTotal:  1000 kB\nMemFree: 1 kB\nMemAvailable:  400 kB\n"), Some((600 * 1024, 1000 * 1024)));
        let root = std::env::temp_dir().join(format!("graffitty-power-{}", std::process::id()));
        let write = |file: &str, value: &str| {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, value).unwrap();
        };
        assert_eq!(files::power(&root), (None, Some(true)), "No battery means AC power");
        write("mouse/type", "Battery\n"); write("mouse/scope", "Device\n"); write("mouse/capacity", "5\n");
        write("BAT0/type", "Battery\n"); write("BAT0/capacity", "80\n"); write("BAT0/status", "Discharging\n");
        assert_eq!(files::power(&root), (Some(80.), Some(false)));
        write("BAT0/status", "Charging\n");
        assert_eq!(files::power(&root), (Some(80.), Some(true)));
        write("card0/device/gpu_busy_percent", "42\n"); write("card0-DP-1/device/gpu_busy_percent", "1\n");
        assert_eq!(files::gpu(&root), Some(42.));
        std::fs::remove_dir_all(root).unwrap();
    }
}
