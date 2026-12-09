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
/// and exact-path matches authoritative; this can only fill in missing apps.
pub(super) fn add_private_launcher_apps<'a>(
    installed: &'a HashMap<Rc<str>, ApplicationEntry>,
    processes: &[ProcessNewType],
    running: &mut Vec<(&'a ApplicationEntry, Vec<NonZeroU32>)>,
) {
    add_private_launcher_apps_under(installed, processes, running, Path::new("/opt"));
}

fn add_private_launcher_apps_under<'a>(
    installed: &'a HashMap<Rc<str>, ApplicationEntry>,
    processes: &[ProcessNewType],
    running: &mut Vec<(&'a ApplicationEntry, Vec<NonZeroU32>)>,
    root: &Path,
) {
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
        .any(|arg| matches!(arg.split('=').next(), Some("--type" | "--app" | "--app-id")))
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

    #[test]
    fn resolves_real_binary_from_private_desktop_launcher() {
        let f = Fixture::new();
        let wanted = f.entry("browser", "pkg/wrapper");
        let installed = HashMap::from([(wanted.id.clone(), wanted)]);
        let regular = f.proc(22, "pkg/browser", &[]);
        let mut flattened = f.proc(21, "pkg/browser", &[]);
        flattened.0.cmd[0].push_str(" --flag about:blank");
        let mut running = Vec::new();
        add_private_launcher_apps_under(&installed, &[regular, flattened], &mut running, &f.0);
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
        add_private_launcher_apps_under(&installed, &processes, &mut running, &f.0);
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
        add_private_launcher_apps_under(&installed, &procs, &mut running, &f.0);
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].0.id.as_ref(), "known");

        fs::write(f.0.join("pkg/wrapper"), b"not a script").unwrap();
        add_private_launcher_apps_under(
            &installed,
            &[f.proc(6, "pkg/browser", &[])],
            &mut running,
            &f.0,
        );
        assert_eq!(running.len(), 1);
    }
}
