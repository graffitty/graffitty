# Resource monitor backends

Memory means different things on each OS. Preserve `memory_label`, status,
coverage gaps, and sample validity when presenting measurements.

## Backend status and limits

| Platform | Membership | Memory | CPU |
| --- | --- | --- | --- |
| macOS | Sticky PID/start-time descendants | Physical footprint | Self + reaped-child frontier |
| Linux | Process tree, or a private cgroup v2 | PSS, or `memory.current` | Self + reaped children, or the kernel's total |
| Windows | Job Object per ConPTY | Job committed bytes and lifetime peak | Includes exited descendants |

### macOS

Use `proc_pid_rusage(RUSAGE_INFO_V4)` and targeted `proc_listchildpids`, not a
system-wide metric sweep. Validate PID/start_abstime and convert Mach timebase.
Bounded frontier retries handle concurrent reap. Zombie CPU remains until reap;
zombie memory is zero. Lost counters, identity reuse, or permissions mark gaps.

Unseen children can escape discovery; reaped-child CPU usually survives, memory
peaks do not. Exiting orphans may lose final CPU increments. No exact wait4
close-out, full lifecycle trace, aggregate I/O, or undiscovered-memory bound is claimed.

### Linux

The monitor adds up the terminal's process tree from `/proc`. With a cgroup v2
group per terminal it reads the kernel's totals instead, which costs less and
misses no process.

| | Process tree (`linux-proc`) | Cgroup (`linux-cgroup-v2`) |
| --- | --- | --- |
| Members | Sticky PID/start-time descendants | Everything in the group |
| CPU | Self + reaped children, in 10 ms ticks | `cpu.stat` |
| Memory | PSS; private memory where PSS is not readable | `memory.current` |

- All terminals share one process list, at most 400 ms old.
- Reading PSS walks a process's memory. It takes at most 2% of the time; private
  memory changes are added in between.
- A `/bin/sh` bootstrap joins the group before shell exec, without changing PGIDs.
- Only empty groups are removed; survivors retain their group.

#### Permissions for cgroup v2

The server's user needs:

1. Write access to a delegated cgroup v2 parent (`Delegate=yes` in systemd). No
   root.
2. `cpu` and `memory` enabled in the parent's `cgroup.subtree_control`. The
   parent itself must hold no process.
3. `GRAFFITTY_RESOURCE_CGROUP_PARENT` set to the parent, unless the server runs
   in it.

<details markdown="1">
<summary>Start a server with these permissions</summary>

```sh
systemd-run --user --scope -p Delegate=yes sh -eu <<'SH'
parent="/sys/fs/cgroup$(sed -n "s/^0:://p" /proc/self/cgroup)"
mkdir "$parent/launcher"
printf "%s\n" "$$" > "$parent/launcher/cgroup.procs"
printf "+cpu +memory\n" > "$parent/cgroup.subtree_control"
export GRAFFITTY_RESOURCE_CGROUP_PARENT="$parent"
exec gft server --listen 127.0.0.1:0
SH
```

Terminals that are already open keep the process tree. If the controllers are
missing from the parent's `cgroup.controllers`, the administrator must enable
them above it.

</details>

### Windows

Assign the job atomically with `PROC_THREAD_ATTRIBUTE_JOB_LIST` before user code.
Descendants remain members after root exit. Failure to create/assign the job
fails PTY launch rather than running unaccounted work.

Read `JobObjectMemoryUsageInformation` class 28. Rejection reports unavailable;
limit-violation notifications are not current memory. No memory limits,
breakaway, or kill-on-close policies are installed.
Rows show private commit and creation identity where accessible; parent PID is
currently zero. Churn can make inventory/counters temporarily disagree.
Retain kernel commit readings after exit instead of forcing zero.

## Validation

### Native workload accounting

```sh
cd crates/platform/resource-monitor
cargo test
```

```powershell
cargo test --manifest-path crates/platform/resource-monitor/Cargo.toml
```

Recorded Windows build `10.0.26200.9278`: four integration and three shared unit
tests passed.
Coverage includes commit/release/peak, exited-child CPU, isolation, nested jobs,
surviving descendants, pause/resume/reset/removal, and invalid post-spawn PIDs.
It does not certify every Windows version or parent-job policy.

Native fixtures also cover nested/parallel CPU, reaped-child conservation,
setsid/reparenting, PID identity, and memory allocation. The Linux fixtures run on
every OS; one test measures a real process tree on Linux.

## Overhead

Collection runs off the render thread and stops while paused/disabled. While no
client shows measurements, the server samples every ten seconds.
Only latest inventory is retained. Reproduce the sampler-only macOS comparison:

```sh
cd crates/platform/resource-monitor
cargo run --release --example overhead -- 20 5 20
cargo run --release --example overhead -- 20 0 10 # disabled
/usr/bin/time -l target/release/examples/overhead 20 5 10
```

| M1 Max, 20 one-process workloads | Recorded value |
| --- | --- |
| Five-second sampling | 0.03–0.05% of one core |
| Disabled | Zero samples; about 0.0001% CPU |
| Peak footprint | 1.25 MiB versus 1.00 MiB with no workloads |

Separate-run footprint is not a precise allocation delta. These small workloads
do not certify huge trees or rapid sampling; keep the five-second terminal default.
