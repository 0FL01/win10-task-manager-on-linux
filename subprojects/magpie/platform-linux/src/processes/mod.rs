/* src/processes/mod.rs
 *
 * Copyright 2025 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

use std::collections::HashMap;
use std::fmt::Write;
use std::io::Read;
use std::time::Instant;

use arrayvec::ArrayString;

use magpie_platform::processes::Process;
use magpie_platform::profile::{self, Phase, ProcError, Span};

use crate::processes::mem_hybrid::{hybrid_pss, MemoryMaps};
pub use linux_process::ProcessStats;
pub use manager::ProcessManager;

mod io;
mod linux_process;
mod manager;
mod mem_hybrid;
mod raw_stats;
mod stat;
mod statm;

const MAX_U32_LEN: usize = 10;

fn status_matches_user(status: &str, uid: u32) -> bool {
    let Some(line) = status.lines().find_map(|line| line.strip_prefix("Uid:")) else {
        return false;
    };
    let mut fields = line.split_ascii_whitespace().map(str::parse::<u32>);
    // procfs exposes real, effective, saved-set and filesystem UID. In
    // particular, directory ownership alone can report root for a foreign
    // non-dumpable process. Both real and effective UID must match here.
    fields.next() == Some(Ok(uid))
        && fields.next() == Some(Ok(uid))
        && fields.next().is_some_and(|field| field.is_ok())
        && fields.next().is_some_and(|field| field.is_ok())
        && fields.next().is_none()
}

fn argv_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split('\0').map(str::trim).filter(|s| !s.is_empty())
}

/// Revalidate only a structurally eligible private application attribution
/// against this process generation. A path in another mount namespace or a
/// process of a different user cannot establish the host desktop's ownership.
/// As with the snapshot itself a process can exit after the final check; this
/// is evidence for display, not a new process-manager authorization mechanism.
pub(crate) fn matches_private_app_snapshot(process: &Process) -> bool {
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    let Some(expected_start) = process.start_time_ticks else {
        return false;
    };
    if !(2..=i32::MAX as u32).contains(&process.pid) {
        return false;
    }
    let proc = PathBuf::from(format!("/proc/{}", process.pid));
    let current_start = || {
        let text = std::fs::read_to_string(proc.join("stat")).ok()?;
        stat::start_time_ticks(&stat::parse_stat_file(&text)?)
    };

    let matching_cmdline = || {
        // Compare the collector's exact argv tokens: a process can exec the
        // same binary in PWA/helper mode without changing PID/start time.
        // Bound the additional read rather than re-reading arbitrary argv.
        const MAX_CMDLINE_BYTES: usize = 1024 * 1024;
        let mut text = String::new();
        !process.cmd.is_empty()
            && std::fs::File::open(proc.join("cmdline"))
                .and_then(|f| {
                    f.take(MAX_CMDLINE_BYTES as u64 + 1)
                        .read_to_string(&mut text)
                })
                .is_ok()
            && text.len() <= MAX_CMDLINE_BYTES
            && argv_tokens(&text).eq(process.cmd.iter().map(String::as_str))
    };

    // Match app-rummage's real-UID desktop scope. procfs ownership is
    // conservative for non-dumpable processes (which we don't infer).
    let uid = unsafe { libc::getuid() };
    current_start() == Some(expected_start)
        && std::fs::metadata(&proc).is_ok_and(|meta| meta.uid() == uid)
        && std::fs::read_to_string(proc.join("status"))
            .is_ok_and(|text| status_matches_user(&text, uid))
        && std::fs::metadata("/proc/self/ns/mnt")
            .ok()
            .zip(std::fs::metadata(proc.join("ns/mnt")).ok())
            .is_some_and(|(own, other)| own.dev() == other.dev() && own.ino() == other.ino())
        && std::fs::read_link(proc.join("exe")).is_ok_and(|exe| exe == Path::new(&process.exe))
        && matching_cmdline()
        && current_start() == Some(expected_start)
}

fn open_cmdline(pid: u32) -> Option<std::fs::File> {
    const MAX_PATH_LEN: usize = "/proc/".len() + "/cmdline".len() + MAX_U32_LEN;

    let mut path: ArrayString<MAX_PATH_LEN> = ArrayString::new();
    let _ = write!(path, "/proc/{}/cmdline", pid);

    let cmdline_file = match std::fs::OpenOptions::new().read(true).open(path) {
        Ok(f) => f,
        Err(e) => {
            if !profile::proc_io_error(&e) {
                log::warn!(
                    "Failed to read `cmdline` file for process {}, skipping: {}",
                    pid,
                    e,
                );
            }
            return None;
        }
    };

    Some(cmdline_file)
}

fn exe_path(pid: u32) -> ArrayString<20> {
    const MAX_PATH_LEN: usize = "/proc/".len() + "/exe".len() + MAX_U32_LEN;

    let mut path: ArrayString<MAX_PATH_LEN> = ArrayString::new();
    let _ = write!(path, "/proc/{}/exe", pid);

    path
}

fn task_path(pid: u32) -> ArrayString<21> {
    const MAX_PATH_LEN: usize = "/proc/".len() + "/task".len() + MAX_U32_LEN;

    let mut path: ArrayString<MAX_PATH_LEN> = ArrayString::new();
    let _ = write!(path, "/proc/{}/task", pid);

    path
}

/// PID numbers can be recycled between scans, especially while app scanning is
/// reduced. Never carry rate baselines across generations or unknown identities.
fn matching_previous_process(
    process: Option<Process>,
    stats: Option<ProcessStats>,
    start_time_ticks: Option<u64>,
) -> Option<(Process, ProcessStats)> {
    let process = process?;
    if start_time_ticks.is_some() && process.start_time_ticks == start_time_ticks {
        Some((process, stats?))
    } else {
        None
    }
}

pub struct ProcessCache {
    processes: HashMap<u32, Process>,
    process_stats: HashMap<u32, ProcessStats>,

    memory_maps: MemoryMaps,
}

impl magpie_platform::processes::ProcessCache for ProcessCache {
    fn new() -> Self
    where
        Self: Sized,
    {
        Self {
            processes: HashMap::new(),
            process_stats: HashMap::new(),

            memory_maps: Default::default(),
        }
    }

    fn refresh(&mut self) {
        let mut old_processes = std::mem::take(&mut self.processes);
        let mut old_stats = std::mem::take(&mut self.process_stats);

        let result = &mut self.processes;
        result.reserve(old_processes.len());

        let result_stats = &mut self.process_stats;
        result_stats.reserve(old_stats.len());

        let mut stat_file_content = String::new();
        stat_file_content.reserve(512);

        let mut read_buffer = String::new();
        read_buffer.reserve(512);

        let now = Instant::now();

        let mut enumeration = Span::new(Phase::ProcessEnumeration);
        let proc = match std::fs::read_dir("/proc") {
            Ok(proc) => proc,
            Err(e) => {
                profile::proc_error(ProcError::Root);
                log::warn!("Failed to read /proc directory: {}", e);
                return;
            }
        };

        // Floor capacity at 500 to avoid reallocations on cold start when `old_processes` is empty;
        // a typical Linux desktop should have around 500 running processes.
        let mut pids = Vec::with_capacity(old_processes.len().max(500));
        let proc_entries = proc
            .filter_map(|e| {
                e.inspect_err(|e| {
                    profile::proc_io_error(e);
                })
                .ok()
            })
            .filter(|e| {
                e.file_type()
                    .inspect_err(|e| {
                        profile::proc_io_error(e);
                    })
                    .map(|t| t.is_dir())
                    .unwrap_or(false)
            });
        for entry in proc_entries {
            let pid = match entry.file_name().to_string_lossy().parse::<u32>().ok() {
                Some(pid) => pid,
                _ => continue,
            };
            pids.push(pid);
        }
        enumeration.items(pids.len());
        drop(enumeration);

        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();

        self.memory_maps.refresh(&pids);

        let mut scan = Span::new(Phase::ProcessScan);
        scan.items(pids.len());
        for pid in pids.iter().copied() {
            let Some(mut stat_file) = stat::open(pid) else {
                continue;
            };
            stat_file_content.clear();
            match stat_file.read_to_string(&mut stat_file_content) {
                Ok(sfc) => {
                    if sfc == 0 {
                        if !profile::proc_error(ProcError::Empty) {
                            log::warn!(
                                "Failed to read stat information for process {}, skipping",
                                pid
                            );
                        }
                        continue;
                    }
                }
                Err(e) => {
                    if !profile::proc_io_error(&e) {
                        log::warn!(
                            "Failed to read stat information for process {}, skipping: {}",
                            pid,
                            e,
                        );
                    }
                    continue;
                }
            };
            let Some(stat_parsed) = stat::parse_stat_file(&stat_file_content) else {
                if !profile::proc_error(ProcError::Invalid) {
                    log::warn!(
                        "Failed to parse stat information for process {}, skipping",
                        pid
                    );
                }
                continue;
            };

            let utime = stat::user_mode_jiffies(&stat_parsed);
            let stime = stat::kernel_mode_jiffies(&stat_parsed);

            let io_parsed = io::open(pid)
                .map(|mut io_file| {
                    read_buffer.clear();
                    match io_file.read_to_string(&mut read_buffer) {
                        Ok(rb) => {
                            if rb == 0 {
                                if !profile::proc_error(ProcError::Empty) {
                                    log::debug!(
                                        "Failed to read io information for process {}",
                                        pid
                                    );
                                }
                                [0; 7]
                            } else {
                                io::parse_io_file(&read_buffer)
                            }
                        }
                        Err(e) => {
                            if !profile::proc_io_error(&e) {
                                log::debug!(
                                    "Failed to read io information for process {}: {}",
                                    pid,
                                    e
                                );
                            }
                            [0; 7]
                        }
                    }
                })
                .unwrap_or([0; 7]);

            let start_time_ticks = stat::start_time_ticks(&stat_parsed);
            let (mut process, mut stats) = match matching_previous_process(
                old_processes.remove(&pid),
                old_stats.remove(&pid),
                start_time_ticks,
            ) {
                None => (Process::default(), ProcessStats::default()),
                Some((mut process, stats)) => {
                    let delta_time = now - stats.raw_stats.timestamp;

                    let prev_utime = stats.raw_stats.user_jiffies;
                    let prev_stime = stats.raw_stats.kernel_jiffies;

                    let delta_utime = ((utime.saturating_sub(prev_utime) as f32) * 1000.)
                        / crate::sys_hz() as f32;
                    let delta_stime = ((stime.saturating_sub(prev_stime) as f32) * 1000.)
                        / crate::sys_hz() as f32;

                    process.usage_stats.cpu_usage =
                        (((delta_utime + delta_stime) / delta_time.as_millis() as f32) * 100.)
                            .min((crate::cpu_count() as f32) * 100.);

                    let prev_read_bytes = stats.raw_stats.disk_read_bytes;
                    let prev_write_bytes = stats.raw_stats.disk_write_bytes;

                    let read_speed = io::read_bytes(&io_parsed).saturating_sub(prev_read_bytes)
                        as f32
                        / delta_time.as_secs_f32();
                    let write_speed = io::write_bytes(&io_parsed).saturating_sub(prev_write_bytes)
                        as f32
                        / delta_time.as_secs_f32();
                    process.usage_stats.disk_usage = read_speed + write_speed;

                    process.children.clear();

                    (process, stats)
                }
            };

            read_buffer.clear();
            let cmd = open_cmdline(pid)
                .and_then(
                    |mut f| match f.read_to_string(&mut read_buffer).map(|_| &read_buffer) {
                        Ok(cmd) => Some(argv_tokens(cmd).map(str::to_owned).collect::<Vec<_>>()),
                        Err(e) => {
                            if !profile::proc_io_error(&e) {
                                log::warn!("Failed to read `cmdline` for process {}", pid);
                            }
                            None
                        }
                    },
                )
                .unwrap_or(vec![]);

            let exe = std::path::Path::new(exe_path(pid).as_str())
                .read_link()
                .inspect_err(|e| {
                    profile::proc_io_error(e);
                })
                .map(|p| p.as_os_str().to_string_lossy().to_string())
                .unwrap_or("".to_owned());

            let (memory, swap) = if let Some((pss, swap_pss)) = hybrid_pss(pid, &self.memory_maps) {
                (pss, swap_pss)
            } else {
                (
                    statm::open(pid)
                        .map(|mut statm_file| {
                            read_buffer.clear();
                            match statm_file.read_to_string(&mut read_buffer) {
                                Ok(rb) => {
                                    if rb == 0 {
                                        if !profile::proc_error(ProcError::Empty) {
                                            log::warn!(
                                                "Failed to read 'statm' information for process {}",
                                                pid
                                            );
                                        }
                                        0
                                    } else {
                                        statm::parse_statm_file(&read_buffer)
                                    }
                                }
                                Err(e) => {
                                    if !profile::proc_io_error(&e) {
                                        log::warn!(
                                            "Failed to read 'statm' information for process {}: {}",
                                            pid,
                                            e
                                        );
                                    }
                                    0
                                }
                            }
                        })
                        .unwrap_or(0),
                    0,
                )
            };

            let task_count = stat::num_threads(&stat_parsed).unwrap_or_else(|| {
                match std::fs::read_dir(task_path(pid).as_str()) {
                    Ok(tasks) => {
                        let mut task_count = 0u64;
                        for task in tasks.filter_map(|t| t.ok()) {
                            if task.file_name().to_string_lossy().parse::<u32>().is_err() {
                                continue;
                            }
                            task_count += 1;
                        }
                        task_count
                    }
                    Err(e) => {
                        if !profile::proc_io_error(&e) {
                            log::debug!("Failed to read task directory for process {pid}: {e}");
                        }
                        1
                    }
                }
            });

            process.pid = pid;
            process.start_time_ticks = start_time_ticks;
            process.name = stat::name(&stat_parsed).to_string();
            process.cmd = cmd;
            process.exe = exe;
            process.state = stat::state(&stat_parsed) as _;
            process.parent = stat::parent_pid(&stat_parsed);
            process.usage_stats.gpu_usage = 0.;
            process.usage_stats.gpu_memory_usage = 0;
            process.usage_stats.memory_usage = memory;
            process.usage_stats.swap_usage = swap;
            process.task_count = task_count;
            stats.raw_stats.user_jiffies = utime;
            stats.raw_stats.kernel_jiffies = stime;
            stats.raw_stats.disk_read_bytes = io::read_bytes(&io_parsed);
            stats.raw_stats.disk_write_bytes = io::write_bytes(&io_parsed);
            stats.raw_stats.timestamp = now;

            match children.get_mut(&process.parent) {
                Some(children) => children.push(pid),
                None => {
                    children.insert(process.parent, vec![pid]);
                }
            }

            result.insert(pid, process);
            result_stats.insert(pid, stats);
        }
        drop(scan);

        let mut tree = Span::new(Phase::ProcessTree);
        tree.items(result.len());
        // Prune processes that don't have a parent (init and kernel processes)
        children.remove(&0);

        for (parent, children) in children.drain() {
            // SAFETY: parent is always a valid pid
            if let Some(parent) = result.get_mut(&parent) {
                parent.children = children;
            }
        }

        log::debug!("PERF: Refreshed process information in {:?}", now.elapsed());
    }

    fn cached_entries(&self) -> &HashMap<u32, Process> {
        &self.processes
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn private_app_uid_evidence_requires_real_and_effective_user() {
        for (text, expected) in [
            ("Name: test\nUid:\t1000\t1000\t1000\t1000\n", true),
            ("Uid:\t1000\t0\t1000\t1000", false),
            ("Uid:\t0\t1000\t1000\t1000", false),
            ("Uid:\t1000\t1000\tbad\t1000", false),
            ("Uid:\t1000\t1000", false),
            ("Gid:\t1000\t1000\t1000\t1000", false),
        ] {
            assert_eq!(status_matches_user(text, 1000), expected, "{text}");
        }
    }

    #[test]
    fn private_app_evidence_rechecks_live_process_identity() {
        let pid = std::process::id();
        let stat_file = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let expected = stat::start_time_ticks(&stat::parse_stat_file(&stat_file).unwrap()).unwrap();
        let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
            .unwrap()
            .into_os_string()
            .into_string()
            .unwrap();
        let cmdline = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap();
        let cmd = argv_tokens(&cmdline).map(str::to_owned).collect();
        let mut process = Process {
            pid,
            exe,
            cmd,
            start_time_ticks: Some(expected),
            ..Default::default()
        };
        assert!(matches_private_app_snapshot(&process));
        process.cmd.push("--app-id=wrong".to_owned());
        assert!(!matches_private_app_snapshot(&process));
        process.cmd.pop();
        process.start_time_ticks = Some(expected.saturating_add(1));
        assert!(!matches_private_app_snapshot(&process));
        process.start_time_ticks = None;
        assert!(!matches_private_app_snapshot(&process));
        process.start_time_ticks = Some(expected);
        process.exe = "/wrong/exe".to_owned();
        assert!(!matches_private_app_snapshot(&process));
        process.pid = 1;
        assert!(!matches_private_app_snapshot(&process));
    }

    use super::*;

    #[test]
    fn only_a_known_matching_generation_can_reuse_process_rates() {
        let previous = Process {
            pid: 42,
            start_time_ticks: Some(123),
            ..Default::default()
        };
        let mut stats = ProcessStats::default();
        stats.raw_stats.user_jiffies = 5000;
        stats.raw_stats.disk_read_bytes = 9000;
        let (process, stats) =
            matching_previous_process(Some(previous.clone()), Some(stats), Some(123)).unwrap();
        assert_eq!(process.pid, 42);
        assert_eq!(stats.raw_stats.user_jiffies, 5000);
        assert_eq!(stats.raw_stats.disk_read_bytes, 9000);

        for (old, new) in [
            (Some(123), Some(456)),
            (Some(123), None),
            (None, Some(123)),
            (None, None),
        ] {
            let previous = Process {
                start_time_ticks: old,
                ..previous.clone()
            };
            assert!(
                matching_previous_process(Some(previous), Some(ProcessStats::default()), new,)
                    .is_none()
            );
        }
        assert!(matching_previous_process(Some(previous), None, Some(123)).is_none());
        assert!(
            matching_previous_process(None, Some(ProcessStats::default()), Some(123)).is_none()
        );
    }
}
