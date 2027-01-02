use super::ProcessNewType;
use app_rummage::ApplicationEntry;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::Read;
use std::num::NonZeroU32;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::rc::Rc;

/// Some /opt packages install a desktop entry for a wrapper that execs a
/// sibling binary (e.g. Helium on Arch). Keep app-rummage's existing cgroup
/// and exact-path matches authoritative. The existing wrapper fallback fills in
/// missing apps; independently assigned private siblings can also establish
/// an otherwise missing application root.
pub(super) fn add_private_launcher_apps<'a>(
    installed: &'a HashMap<Rc<str>, ApplicationEntry>,
    processes: &[ProcessNewType],
    running: &mut Vec<(&'a ApplicationEntry, Vec<NonZeroU32>)>,
) {
    add_private_launcher_apps_under(
        installed,
        processes,
        running,
        Path::new("/opt"),
        |process| crate::processes::matches_private_app_snapshot(&process.0),
    );
}

fn add_private_launcher_apps_under<'a>(
    installed: &'a HashMap<Rc<str>, ApplicationEntry>,
    processes: &[ProcessNewType],
    running: &mut Vec<(&'a ApplicationEntry, Vec<NonZeroU32>)>,
    root: &Path,
    eligible: impl Fn(&ProcessNewType) -> bool,
) {
    let seed_count = running.len();
    let mut fallback: HashMap<&str, (&ApplicationEntry, Vec<NonZeroU32>)> = HashMap::new();
    let mut existing = None;
    let mut scripts = HashMap::new();
    for process in processes {
        let path = Path::new(&process.0.exe);
        let Some(app) = identify(installed, path, &process.0.cmd, root, &mut scripts) else {
            continue;
        };
        let Some(pid) = NonZeroU32::new(process.0.pid) else {
            continue;
        };
        let (assigned_pids, assigned_ids) = existing.get_or_insert_with(|| {
            (
                running
                    .iter()
                    .flat_map(|(_, pids)| pids.iter().copied())
                    .collect::<HashSet<_>>(),
                running
                    .iter()
                    .map(|(app, _)| app.id.as_ref())
                    .collect::<HashSet<_>>(),
            )
        });
        if !assigned_pids.contains(&pid) && !assigned_ids.contains(app.id.as_ref()) {
            fallback
                .entry(app.id.as_ref())
                .or_insert_with(|| (app, Vec::new()))
                .1
                .push(pid);
        }
    }
    for (app, mut pids) in fallback.into_values() {
        pids.sort_unstable();
        pids.dedup();
        running.push((app, pids));
    }
    complete_private_directory_apps_under(
        installed, processes, running, seed_count, root, eligible,
    );
}

/// A directory from an observed executable, not a string-prefix package guess.
/// Keep exact siblings (not nested directories), and reject non-canonical or
/// deleted-executable evidence rather than broadening the ownership boundary.
fn private_parent<'a>(exe: &'a Path, root: &Path) -> Option<&'a Path> {
    if !exe.is_absolute()
        || exe
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || exe.file_name()?.to_str()?.ends_with(" (deleted)")
    {
        return None;
    }
    let dir = exe.parent()?;
    (!dir.strip_prefix(root).ok()?.as_os_str().is_empty()).then_some(dir)
}

struct DirectoryEvidence<'a> {
    // A row, not just an application ID: ambiguous duplicate rows must never
    // gain a new root. All existing assignments (including the old fallback)
    // can veto, but only the original authoritative rows can supply evidence.
    owner: Option<usize>,
    anchors: Vec<&'a ProcessNewType>,
    live_anchor: Option<bool>,
}

/// Recover missing application roots only from independently assigned siblings.
/// In particular, don't add every executable in a package directory: direct
/// app PIDs are also action targets. Browser helpers are shown by the existing
/// descendant tree, not attached as independently inferred roots.
fn complete_private_directory_apps_under(
    installed: &HashMap<Rc<str>, ApplicationEntry>,
    processes: &[ProcessNewType],
    running: &mut [(&ApplicationEntry, Vec<NonZeroU32>)],
    seed_count: usize,
    root: &Path,
    eligible: impl Fn(&ProcessNewType) -> bool,
) {
    if seed_count == 0 {
        return;
    }

    struct Claim<'a> {
        owner: Option<usize>,
        observed: Option<&'a ProcessNewType>,
    }

    // Index already-claimed PIDs, not every process under /opt. In the common
    // case of no private seed the pass needs only these inexpensive PID lookups.
    let mut claimed: HashMap<u32, Claim<'_>> = HashMap::new();
    let mut app_ids = HashSet::new();
    let mut duplicate_ids = HashSet::new();
    for (row, (app, pids)) in running.iter().enumerate() {
        if !app_ids.insert(app.id.as_ref()) {
            duplicate_ids.insert(app.id.as_ref());
        }
        for &pid in pids {
            claimed
                .entry(pid.get())
                .and_modify(|claim| {
                    if claim.owner != Some(row) {
                        claim.owner = None;
                    }
                })
                .or_insert(Claim {
                    owner: Some(row),
                    observed: None,
                });
        }
    }

    // Reject malformed repeated snapshot PIDs on both implicated
    // directories. The normal daemon snapshot has one row per PID.
    let mut malformed_dirs = HashSet::new();
    for process in processes {
        let Some(claim) = claimed.get_mut(&process.0.pid) else {
            continue;
        };
        if let Some(first) = claim.observed.replace(process) {
            for duplicate in [first, process] {
                if let Some(dir) = private_parent(Path::new(&duplicate.0.exe), root) {
                    malformed_dirs.insert(dir);
                }
            }
        }
    }

    let mut dirs: HashMap<&Path, DirectoryEvidence<'_>> = HashMap::new();
    for claim in claimed.values() {
        let Some(process) = claim.observed else {
            continue;
        };
        if !(2..=i32::MAX as u32).contains(&process.0.pid) {
            continue;
        }
        let Some(dir) = private_parent(Path::new(&process.0.exe), root) else {
            continue;
        };
        let owner = claim.owner;
        let evidence = dirs.entry(dir).or_insert_with(|| DirectoryEvidence {
            owner,
            anchors: Vec::new(),
            live_anchor: None,
        });
        if evidence.owner != owner || malformed_dirs.contains(dir) {
            evidence.owner = None;
        }
        if owner.is_some_and(|row| row < seed_count) {
            evidence.anchors.push(process);
        }
    }
    // A row added by the original wrapper fallback can veto a conflicting
    // owner, but it must never bootstrap a new supplemental attribution.
    dirs.retain(|_, evidence| {
        evidence.owner.is_some_and(|row| {
            row < seed_count && !duplicate_ids.contains(running[row].0.id.as_ref())
        })
    });
    if dirs.is_empty() {
        return;
    }

    // Even a currently unmatched installed entry can make the package or
    // wrapper ambiguous (including separate PWA/shortcut desktop entries).
    // Index basenames once, so this pass is linear instead of per-process
    // searching the desktop inventory. Do not assign a guess on any tie.
    let mut launchers: HashMap<&OsStr, Option<&str>> = HashMap::new();
    for app in installed.values() {
        let Some(exec) = app
            .exec
            .as_deref()
            .map(Path::new)
            .filter(|p| p.is_absolute())
        else {
            continue;
        };
        if let Some(name) = exec.file_name() {
            launchers
                .entry(name)
                .and_modify(|owner| {
                    if *owner != Some(app.id.as_ref()) {
                        *owner = None;
                    }
                })
                .or_insert(Some(app.id.as_ref()));
        }
        if let Some(dir) = private_parent(exec, root) {
            if let Some(evidence) = dirs.get_mut(dir) {
                if evidence
                    .owner
                    .is_some_and(|row| running[row].0.id != app.id)
                {
                    evidence.owner = None;
                }
            }
        }
    }

    // A basename is only a cheap shortlist; the exact private-parent lookup
    // and root command still decide. This avoids parsing or allocating every
    // unrelated /opt process path in a large snapshot.
    let mut names = HashSet::new();
    dirs.retain(|_, evidence| {
        let Some(row) = evidence.owner else {
            return false;
        };
        let app = running[row].0;
        let Some(name) = app
            .exec
            .as_deref()
            .and_then(|exec| Path::new(exec).file_name())
        else {
            return false;
        };
        if !matches!(launchers.get(name), Some(Some(id)) if *id == app.id.as_ref()) {
            return false;
        }
        names.insert(name);
        true
    });
    if names.is_empty() {
        return;
    }

    let mut candidates = HashMap::new();
    for process in processes {
        let Some(name) = process.0.exe.rsplit('/').next().map(OsStr::new) else {
            continue;
        };
        if !names.contains(name)
            || claimed.contains_key(&process.0.pid)
            || !(2..=i32::MAX as u32).contains(&process.0.pid)
        {
            continue;
        }
        let exe = Path::new(&process.0.exe);
        let Some(dir) = private_parent(exe, root) else {
            continue;
        };
        let Some(row) = dirs.get(dir).and_then(|evidence| evidence.owner) else {
            continue;
        };
        let app = running[row].0;
        // Directory ownership alone is insufficient. Require the exact
        // launcher basename and root argv, not arbitrary package utilities.
        if !matches!(launchers.get(name), Some(Some(id)) if *id == app.id.as_ref())
            || !matches_root_command(app, exe, &process.0.cmd)
        {
            continue;
        }
        candidates
            .entry(process.0.pid)
            .or_insert((process, dir, row));
    }
    if candidates.is_empty() {
        return;
    }

    // A conflicting copy with an invalid exe or argv can evade the shortlist;
    // compare all PID occurrences before using any candidate as a root.
    let mut malformed_pids = HashSet::new();
    for process in processes {
        if let Some(&(first, _, _)) = candidates.get(&process.0.pid) {
            if !std::ptr::eq(first, process) {
                malformed_pids.insert(process.0.pid);
            }
        }
    }

    let mut additions: HashMap<usize, Vec<NonZeroU32>> = HashMap::new();
    for (pid, (process, dir, row)) in candidates {
        if malformed_pids.contains(&pid) {
            continue;
        }
        let evidence = dirs
            .get_mut(dir)
            .expect("candidate has private owner evidence");
        // Only now perform live checks, once per evidence set and per eligible
        // candidate. No procfs re-scans for unrelated processes or idle apps.
        if !*evidence
            .live_anchor
            .get_or_insert_with(|| evidence.anchors.iter().any(|p| eligible(p)))
        {
            continue;
        }
        if eligible(process) {
            additions
                .entry(row)
                .or_default()
                .push(NonZeroU32::new(pid).unwrap());
        }
    }
    for (row, pids) in additions {
        running[row].1.extend(pids);
        running[row].1.sort_unstable();
        running[row].1.dedup();
    }
}

fn identify<'a>(
    installed: &'a HashMap<Rc<str>, ApplicationEntry>,
    exe: &Path,
    argv: &[String],
    root: &Path,
    scripts: &mut HashMap<&'a str, bool>,
) -> Option<&'a ApplicationEntry> {
    let dir = exe.parent()?;
    if dir.strip_prefix(root).ok()?.as_os_str().is_empty() {
        return None;
    }
    // Require the executable's exact name as desktop ID, not a fuzzy match.
    let app = installed.get(exe.file_name()?.to_str()?)?;
    let launcher = app.exec.as_deref()?;
    if Path::new(launcher).parent()? != dir || Path::new(launcher) == exe {
        return None;
    }

    if !matches_root_command(app, exe, argv) {
        return None;
    }

    (*scripts.entry(launcher).or_insert_with(|| {
        let mut prefix = [0; 2];
        std::fs::symlink_metadata(launcher).is_ok_and(|meta| meta.is_file())
            && std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(OsStr::new(launcher))
                .ok()
                .filter(|file| file.metadata().is_ok_and(|m| m.is_file()))
                .is_some_and(|mut file| file.read_exact(&mut prefix).is_ok() && prefix == *b"#!")
    }))
    .then_some(app)
}

/// Check a direct application root, not an arbitrary Chromium/PWA helper.
/// Keep the original private-launcher argv disambiguation for both paths.
fn matches_root_command(app: &ApplicationEntry, exe: &Path, argv: &[String]) -> bool {
    fn check(app: &ApplicationEntry, exe: &Path, argv: &[String]) -> Option<()> {
        let path = exe.to_str()?;
        let argv0 = argv.first()?;
        let title_tail = argv0.strip_prefix(path)?;
        if !title_tail.is_empty()
            && !title_tail
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_whitespace)
        {
            return None;
        }
        // Chromium can flatten argv into one process title. That is sufficient to
        // verify its executable path, but not to prove desktop arguments with quoting.
        if argv
            .iter()
            .skip(1)
            .map(String::as_str)
            .chain(title_tail.split_ascii_whitespace())
            // Chromium accepts both single- and double-dash POSIX switches.
            // A headless invocation is not evidence of a desktop app root.
            .any(|arg| {
                matches!(
                    arg.split('=').next(),
                    Some(
                        "-type"
                            | "--type"
                            | "-app"
                            | "--app"
                            | "-app-id"
                            | "--app-id"
                            | "-headless"
                            | "--headless"
                    )
                )
            })
        {
            return None;
        }
        for token in app.exec_args.iter().skip(1).map(Rc::as_ref) {
            if matches!(token.as_bytes(), [b'%', code] if code.is_ascii_alphabetic()) {
                continue;
            }
            if !argv.iter().skip(1).any(|arg| arg == token) {
                return None;
            }
        }
        Some(())
    }
    check(app, exe, argv).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use magpie_platform::processes::Process;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "magpie-private-launcher-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::create_dir(dir.join("pkg")).unwrap();
            fs::write(dir.join("pkg/wrapper"), b"#!/bin/sh\n").unwrap();
            Self(dir)
        }

        fn entry(&self, id: &str, launcher: &str) -> ApplicationEntry {
            ApplicationEntry {
                id: id.into(),
                name: id.into(),
                exec: Some(self.0.join(launcher).to_str().unwrap().into()),
                exec_args: vec!["wrapper".into(), "%U".into()],
                icon: None,
            }
        }

        fn proc(&self, pid: u32, exe: &str, args: &[&str]) -> ProcessNewType {
            let path = self.0.join(exe).to_str().unwrap().to_owned();
            let cmd = std::iter::once(path.clone())
                .chain(args.iter().map(|arg| (*arg).to_owned()))
                .collect();
            ProcessNewType(Process {
                pid,
                exe: path,
                cmd,
                ..Default::default()
            })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    // Run in a disposable container with a synthetic app.slice mounted read-only
    // at /sys/fs/cgroup. This exercises the real upstream cgroup and process matcher.
    #[test]
    #[ignore = "requires isolated synthetic app.slice fixture"]
    fn brave_cgroup_pipeline_recovers_missing_roots() {
        let app = ApplicationEntry {
            id: "brave-browser".into(),
            name: "Brave".into(),
            exec: Some("/usr/bin/brave".into()),
            exec_args: vec!["/usr/bin/brave".into(), "%U".into()],
            icon: None,
        };
        let installed = HashMap::from([(app.id.clone(), app)]);
        let processes: Vec<_> = [
            (42001, "chrome_crashpad_handler", &[][..]),
            (42002, "chrome_crashpad_handler", &[][..]),
            (42003, "brave", &[][..]),
            (42004, "brave", &["--type=renderer"][..]),
        ]
        .into_iter()
        .map(|(pid, binary, args)| {
            let exe = format!("/opt/brave-bin/{binary}");
            let cmd = std::iter::once(exe.clone())
                .chain(args.iter().map(|arg| (*arg).to_owned()))
                .collect();
            ProcessNewType(Process {
                pid,
                exe,
                cmd,
                parent: if pid == 42004 { 42003 } else { 1 },
                children: if pid == 42003 { vec![42004] } else { vec![] },
                ..Default::default()
            })
        })
        .collect();
        let mut running = app_rummage::running_apps(&installed, &processes);
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].0.id.as_ref(), "brave-browser");
        assert_eq!(
            running[0].1,
            [42001, 42002].map(|p| NonZeroU32::new(p).unwrap())
        );
        add_private_launcher_apps_under(
            &installed,
            &processes,
            &mut running,
            Path::new("/opt"),
            |_| true,
        );
        assert_eq!(
            running[0].1,
            [42001, 42002, 42003].map(|p| NonZeroU32::new(p).unwrap())
        );
    }

    #[test]
    fn resolves_real_binary_from_private_desktop_launcher() {
        let f = Fixture::new();
        let wanted = f.entry("browser", "pkg/wrapper");
        let installed = HashMap::from([(wanted.id.clone(), wanted)]);
        let regular = f.proc(22, "pkg/browser", &[]);
        let mut flattened = f.proc(21, "pkg/browser", &[]);
        flattened.0.cmd[0].push_str(" --flag about:blank");
        let mut running = Vec::new();
        add_private_launcher_apps_under(
            &installed,
            &[regular, flattened],
            &mut running,
            &f.0,
            |_| true,
        );
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].0.id.as_ref(), "browser");
        assert_eq!(running[0].1, [21, 22].map(|p| NonZeroU32::new(p).unwrap()));
    }

    #[test]
    fn rejects_helpers_pwas_argv_mismatch_and_unrelated_paths() {
        let f = Fixture::new();
        let app = f.entry("browser", "pkg/wrapper");
        let installed = HashMap::from([(app.id.clone(), app)]);
        let mut flattened = f.proc(12, "pkg/browser", &[]);
        flattened.0.cmd[0].push_str(" --type=renderer");
        let mut misleading = f.proc(13, "pkg/browser", &[]);
        misleading.0.cmd[0].push_str("-other");
        let processes = [
            f.proc(10, "pkg/browser", &["--type=zygote"]),
            f.proc(11, "pkg/browser", &["--app-id=any"]),
            flattened,
            misleading,
            f.proc(14, "unrelated/browser", &[]),
            f.proc(15, "pkg/unknown", &[]),
            f.proc(16, "browser", &[]),
        ];
        let mut running = Vec::new();
        add_private_launcher_apps_under(&installed, &processes, &mut running, &f.0, |_| true);
        assert!(running.is_empty());
    }

    #[test]
    fn respects_existing_attribution_and_rejects_non_script() {
        let f = Fixture::new();
        let app = f.entry("browser", "pkg/wrapper");
        let other = f.entry("known", "pkg/wrapper");
        let installed = HashMap::from([(app.id.clone(), app), (other.id.clone(), other)]);
        let mut running = vec![(&installed["known"], vec![NonZeroU32::new(5).unwrap()])];
        let procs = [f.proc(5, "pkg/browser", &[])];
        add_private_launcher_apps_under(&installed, &procs, &mut running, &f.0, |_| true);
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].0.id.as_ref(), "known");

        fs::write(f.0.join("pkg/wrapper"), b"not a script").unwrap();
        add_private_launcher_apps_under(
            &installed,
            &[f.proc(6, "pkg/browser", &[])],
            &mut running,
            &f.0,
            |_| true,
        );
        assert_eq!(running.len(), 1);
    }
}

// Append this independent module to private_launcher.rs, immediately after the existing tests.
// All PIDs are inert synthetic data. No /opt, /proc, shell or real process actions.
#[cfg(test)]
#[path = "private_launcher_adversarial_tests.rs"]
mod issue22_adversarial;
