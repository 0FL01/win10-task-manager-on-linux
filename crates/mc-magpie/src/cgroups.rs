/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Control group of each process for the Processes tab: the cgroup v2 path from
//! `/proc/<pid>/cgroup`. Runs on the gatherer thread only. Read every cycle (no cache): desktops
//! move a freshly started app into its own scope right after launch.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use magpie_types::processes::Process;

/// The unified (v2) hierarchy path, e.g. `/user.slice/…/app.slice/app-x-1.scope`.
pub fn parse_cgroup(text: &str) -> Option<&str> {
    // The kernel's record separator is LF. A CR at the end of a cgroup name is data.
    text.split_terminator('\n')
        .find_map(|line| line.strip_prefix("0::"))
        .filter(|path| path.starts_with('/'))
}

/// Field 22, following the parenthesized comm (which can contain spaces and parens).
fn starttime_from_stat(text: &str) -> Option<u64> {
    let end = text.rfind(')')?;
    text[end + 1..].split_whitespace().nth(19)?.parse().ok()
}

pub struct CgroupReader {
    root: PathBuf,
}

impl Default for CgroupReader {
    fn default() -> Self {
        Self::with_root("/")
    }
}

impl CgroupReader {
    /// `root` replaces `/` (tests).
    pub fn with_root(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_owned(),
        }
    }

    /// `pid → cgroup path` for `processes`; unreadable, stale, or v1-only entries are left out.
    pub fn read(&self, processes: &HashMap<u32, Process>) -> HashMap<u32, String> {
        let mut out = HashMap::with_capacity(processes.len());
        let mut group = String::new();
        let mut stat = String::new();
        for (&pid, process) in processes {
            // The IPC process snapshot can predate a PID being recycled. Read the
            // membership first, then verify the generation; no PID-only joins.
            let Some(expected) = process.start_time_ticks else {
                continue;
            };
            let dir = self.root.join(format!("proc/{pid}"));
            group.clear();
            stat.clear();
            if std::fs::File::open(dir.join("cgroup"))
                .and_then(|mut file| file.read_to_string(&mut group))
                .is_err()
            {
                continue;
            }
            let Some(path) = parse_cgroup(&group) else {
                continue;
            };
            if std::fs::File::open(dir.join("stat"))
                .and_then(|mut file| file.read_to_string(&mut stat))
                .is_ok()
                && starttime_from_stat(&stat) == Some(expected)
            {
                out.insert(pid, path.to_owned());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_path_is_parsed() {
        assert_eq!(
            parse_cgroup("0::/user.slice/user-1000.slice/user@1000.service/app.slice/a.scope\n"),
            Some("/user.slice/user-1000.slice/user@1000.service/app.slice/a.scope")
        );
        // Hybrid systems list v1 controllers before the unified line
        assert_eq!(
            parse_cgroup("12:cpu,cpuacct:/user.slice\n0::/init.scope\n"),
            Some("/init.scope")
        );
        assert_eq!(parse_cgroup("1:name=systemd:/user.slice\n"), None);
        assert_eq!(parse_cgroup("0::/a\r\n"), Some("/a\r"));
    }

    fn fake_stat(pid: u32, start: u64) -> String {
        format!(
            "{pid} (name with ) parens) S {} {start} 0",
            ["0"; 18].join(" ")
        )
    }

    #[test]
    fn reads_from_a_fake_root() {
        let root = std::env::temp_dir().join(format!("mc-cgroups-{}", std::process::id()));
        std::fs::create_dir_all(root.join("proc/42")).unwrap();
        std::fs::write(root.join("proc/42/cgroup"), "0::/app.slice/a.scope\n").unwrap();
        std::fs::write(root.join("proc/42/stat"), fake_stat(42, 100)).unwrap();
        let mut processes = HashMap::new();
        processes.insert(
            42,
            Process {
                start_time_ticks: Some(100),
                ..Process::default()
            },
        );
        processes.insert(
            43,
            Process {
                start_time_ticks: Some(200),
                ..Process::default()
            },
        );
        let reader = CgroupReader::with_root(&root);
        let cgroups = reader.read(&processes);
        assert_eq!(
            cgroups.get(&42).map(String::as_str),
            Some("/app.slice/a.scope")
        );
        assert!(!cgroups.contains_key(&43), "unreadable cgroup is left out");

        // A live process can migrate without changing its generation.
        std::fs::write(root.join("proc/42/cgroup"), "0::/migrated.scope\n").unwrap();
        assert_eq!(
            reader.read(&processes).get(&42).map(String::as_str),
            Some("/migrated.scope")
        );

        // The same pid now identifies a different process than the IPC snapshot.
        std::fs::write(root.join("proc/42/stat"), fake_stat(42, 101)).unwrap();
        std::fs::write(root.join("proc/42/cgroup"), "0::/replacement.scope\n").unwrap();
        assert!(!reader.read(&processes).contains_key(&42));

        // No generation token or malformed stat must not authorize a PID-only match.
        processes.get_mut(&42).unwrap().start_time_ticks = None;
        assert!(!reader.read(&processes).contains_key(&42));
        processes.get_mut(&42).unwrap().start_time_ticks = Some(101);
        std::fs::write(root.join("proc/42/stat"), "broken").unwrap();
        assert!(!reader.read(&processes).contains_key(&42));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
