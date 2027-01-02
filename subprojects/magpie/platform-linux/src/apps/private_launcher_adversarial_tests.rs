use super::*;
use magpie_platform::processes::Process;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "issue22-adversarial-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(dir.join("opt/brave-bin")).unwrap();
        fs::create_dir_all(dir.join("usr/bin")).unwrap();
        fs::write(dir.join("usr/bin/brave"), b"#!/bin/sh\n").unwrap();
        Self(dir)
    }
    fn path(&self, p: &str) -> String {
        self.0.join(p).to_str().unwrap().into()
    }
    fn proc(&self, pid: u32, p: &str, args: &[&str], parent: u32) -> ProcessNewType {
        let exe = self.path(p);
        let cmd = std::iter::once(exe.clone())
            .chain(args.iter().map(|x| x.to_string()))
            .collect();
        ProcessNewType(Process {
            pid,
            exe,
            cmd,
            parent,
            start_time_ticks: Some(pid.into()),
            ..Default::default()
        })
    }
    fn app(&self, id: &str, p: &str) -> ApplicationEntry {
        ApplicationEntry {
            id: id.into(),
            name: id.into(),
            exec: Some(self.path(p).into()),
            exec_args: vec![self.path(p).into(), "%U".into()],
            icon: None,
        }
    }
    fn crashpad(&self, pid: u32) -> ProcessNewType {
        self.proc(pid, "opt/brave-bin/chrome_crashpad_handler", &[], 1)
    }
    fn main(&self, pid: u32) -> ProcessNewType {
        self.proc(pid, "opt/brave-bin/brave", &[], 1)
    }
    fn call<'a>(
        &self,
        installed: &'a HashMap<Rc<str>, ApplicationEntry>,
        procs: &[ProcessNewType],
        running: &mut Vec<(&'a ApplicationEntry, Vec<NonZeroU32>)>,
    ) {
        add_private_launcher_apps_under(installed, procs, running, &self.0.join("opt"), |_| true);
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn pids(pids: &[u32]) -> Vec<NonZeroU32> {
    pids.iter()
        .copied()
        .map(|p| NonZeroU32::new(p).unwrap())
        .collect()
}
fn owned(running: &[(&ApplicationEntry, Vec<NonZeroU32>)], id: &str) -> Vec<u32> {
    let mut out: Vec<u32> = running
        .iter()
        .filter(|(app, _)| app.id.as_ref() == id)
        .flat_map(|(_, pids)| pids.iter().map(|p| p.get()))
        .collect();
    out.sort_unstable();
    out
}
fn installed(apps: Vec<ApplicationEntry>) -> HashMap<Rc<str>, ApplicationEntry> {
    apps.into_iter().map(|app| (app.id.clone(), app)).collect()
}
#[test]
fn report_brave_wrapper_crashpad_only_recovers_exact_browser_root() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let mut procs = vec![
        f.crashpad(11),
        f.crashpad(12),
        f.main(31),
        f.proc(32, "opt/brave-bin/brave", &["--type=renderer"], 31),
        f.proc(33, "opt/brave-bin/brave", &["--type=gpu-process"], 31),
    ];
    procs[2].0.children = vec![32, 33];
    let mut running = vec![(&apps["brave-browser"], pids(&[11, 12]))];
    f.call(&apps, &procs, &mut running);
    let got = owned(&running, "brave-browser");
    assert!(
        got.contains(&31),
        "main browser root must be attributed: {got:?}"
    );
    assert!(
        got.contains(&11) && got.contains(&12),
        "existing cgroup PIDs must remain"
    );
    // Browser tree descendants, not necessarily app.pids seeds, supply metrics.
    assert_eq!(got.iter().filter(|p| **p == 31).count(), 1);
}
#[test]
fn unrelated_same_directory_orphan_never_becomes_app_action_seed() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let procs = [
        f.crashpad(11),
        f.main(31),
        f.proc(40, "opt/brave-bin/unrelated-debug-server", &[], 1),
        f.proc(41, "opt/brave-bin/brave", &["--app-id=installed-pwa"], 1),
        f.proc(42, "opt/brave-bin/brave", &["--type=renderer"], 1),
    ];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11, 31]);
}
#[test]
fn same_private_directory_two_direct_owners_is_ambiguous() {
    let f = Temp::new();
    let apps = installed(vec![
        f.app("brave-browser", "usr/bin/brave"),
        f.app("other", "usr/bin/other"),
    ]);
    let procs = [
        f.crashpad(11),
        f.main(31),
        f.proc(61, "opt/brave-bin/other", &[], 1),
    ];
    for order in [false, true] {
        let mut running = vec![
            (&apps["brave-browser"], pids(&[11])),
            (&apps["other"], pids(&[61])),
        ];
        if order {
            running.reverse();
        }
        f.call(&apps, &procs, &mut running);
        assert_eq!(owned(&running, "brave-browser"), vec![11]);
        assert_eq!(owned(&running, "other"), vec![61]);
    }
}
#[test]
fn known_other_app_pid_never_stolen_from_another_cgroup() {
    let f = Temp::new();
    let apps = installed(vec![
        f.app("brave-browser", "usr/bin/brave"),
        f.app("chromium", "usr/bin/chromium"),
    ]);
    let procs = [f.crashpad(11), f.main(31)];
    let mut running = vec![
        (&apps["brave-browser"], pids(&[11])),
        (&apps["chromium"], pids(&[31])),
    ];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11]);
    assert_eq!(owned(&running, "chromium"), vec![31]);
}
#[test]
fn exact_path_components_only_and_incomplete_executable_data() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let procs = [
        f.crashpad(11),
        f.main(31),
        f.proc(40, "opt/brave-bin-evil/brave", &[], 1), // prefix lookalike
        f.proc(41, "opt/brave-bin/nested/brave", &[], 1),
        f.proc(42, "opt/brave-bin/../elsewhere/brave", &[], 1),
        f.proc(43, "opt/brave", &[], 1),
        f.proc(44, "opt-other/brave-bin/brave", &[], 1),
        f.proc(45, "opt/brave-bin/brave (deleted)", &[], 1),
        ProcessNewType(Process {
            pid: 46,
            start_time_ticks: Some(46),
            ..Default::default()
        }),
    ];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11, 31]);
}
#[test]
fn invalid_pid_or_stale_seed_must_not_justify_app_completion() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let procs = [
        f.crashpad(11),
        f.main(31),
        f.main(0),
        f.main(1),
        f.main(u32::MAX),
    ];
    let mut valid = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut valid);
    assert_eq!(owned(&valid, "brave-browser"), vec![11, 31]);
    let mut stale = vec![(&apps["brave-browser"], pids(&[99]))];
    f.call(&apps, &procs, &mut stale);
    assert_eq!(
        owned(&stale, "brave-browser"),
        vec![99],
        "missing snapshot seed cannot supply evidence"
    );
}
#[test]
fn per_refresh_determinism_idempotence_and_no_global_stale_owner() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    // Repeat a deterministic shuffle to catch dependence on HashMap/process scan order.
    for seed in 1u64..=64 {
        let mut procs = vec![
            f.crashpad(11),
            f.crashpad(12),
            f.main(31),
            f.main(33),
            f.proc(44, "opt/brave-bin/unrelated", &[], 1),
            f.proc(45, "opt/brave-bin2/brave", &[], 1),
        ];
        let mut x = seed;
        for i in (1..procs.len()).rev() {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            procs.swap(i, (x as usize) % (i + 1));
        }
        let mut running = vec![(&apps["brave-browser"], pids(&[11, 12]))];
        f.call(&apps, &procs, &mut running);
        assert_eq!(
            owned(&running, "brave-browser"),
            vec![11, 12, 31, 33],
            "seed={seed}"
        );
        f.call(&apps, &procs, &mut running);
        assert_eq!(
            owned(&running, "brave-browser"),
            vec![11, 12, 31, 33],
            "idempotence seed={seed}"
        );
        let mut empty = vec![];
        f.call(&apps, &procs, &mut empty);
        assert!(
            empty.is_empty(),
            "no existing Brave owner seed: unrelated snapshots must not share prior decisions"
        );
    }
}

#[test]
fn injected_uid_generation_or_namespace_mismatch_fails_closed() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let procs = [
        f.crashpad(11),
        f.main(31),
        f.main(32),
        f.main(33),
        f.main(34),
    ];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    // Simulates generation check rejecting 32, owner mismatch rejecting 33,
    // and executable identity/mount namespace mismatch rejecting 34.
    add_private_launcher_apps_under(&apps, &procs, &mut running, &f.0.join("opt"), |p| {
        matches!(p.0.pid, 11 | 31)
    });
    assert_eq!(owned(&running, "brave-browser"), vec![11, 31]);
    let mut stale_seed = vec![(&apps["brave-browser"], pids(&[11]))];
    add_private_launcher_apps_under(&apps, &procs, &mut stale_seed, &f.0.join("opt"), |p| {
        p.0.pid != 11
    });
    assert_eq!(
        owned(&stale_seed, "brave-browser"),
        vec![11],
        "stale cgroup seed cannot transfer ownership"
    );
}
#[test]
fn eligible_probe_is_bounded_even_with_fifty_thousand_irrelevant_processes() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let mut procs = Vec::with_capacity(50_002);
    procs.push(f.crashpad(11));
    procs.push(f.main(31));
    // Half of these share the private directory; none share the launcher basename.
    // Eligibility is the expensive live UID/start_time/exe/namespace gate, not a cheap map lookup.
    for pid in 100..50_100 {
        let path = if pid % 2 == 0 {
            "usr/bin/unrelated"
        } else {
            "opt/brave-bin/unrelated-debug-server"
        };
        procs.push(f.proc(pid, path, &[], 1));
    }
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    let calls = std::cell::Cell::new(0);
    let start = std::time::Instant::now();
    add_private_launcher_apps_under(&apps, &procs, &mut running, &f.0.join("opt"), |_| {
        calls.set(calls.get() + 1);
        true
    });
    eprintln!(
        "50k fixture: elapsed={:?}, expensive eligibility checks={}",
        start.elapsed(),
        calls.get()
    );
    assert_eq!(owned(&running, "brave-browser"), vec![11, 31]);
    assert!(
        (2..=12).contains(&calls.get()),
        "eligibility must be checked for seed and candidate, not all irrelevant processes: {}",
        calls.get()
    );
}

#[test]
fn bounded_fuzz_malformed_snapshots_never_steal_or_add_invalid_pids() {
    let f = Temp::new();
    let apps = installed(vec![
        f.app("brave-browser", "usr/bin/brave"),
        f.app("other-app", "usr/bin/other"),
    ]);
    let paths = [
        "opt/brave-bin/brave",
        "opt/brave-bin/other-helper",
        "opt/brave-bin/../elsewhere/brave",
        "opt/brave-bin2/brave",
        "usr/bin/brave",
        "opt/brave-bin/nested/brave",
        "opt/brave-bin/brave (deleted)",
        "opt/brave-bin/chrome_crashpad_handler",
        "opt/brave",
        "opt-other/brave-bin/brave",
        "",
    ];
    let mut x = 0x22u64;
    for round in 0..256 {
        let mut procs = vec![
            f.crashpad(11),
            f.main(31),
            f.proc(61, "opt/other-bin/other", &[], 1),
        ];
        let advance = |x: &mut u64| {
            *x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            *x
        };
        for index in 0..48u32 {
            let v = advance(&mut x);
            let path = paths[((v >> 32) as usize) % paths.len()];
            let pid = match v % 13 {
                0 => 0,
                1 => 1,
                2 => u32::MAX,
                _ => 100 + index,
            };
            let mut proc = match (v >> 16) % 6 {
                0 => f.proc(pid, path, &["--app-id=any"], 61),
                1 => f.proc(pid, path, &["--type=renderer"], pid),
                2 => f.proc(pid, path, &["--app"], 0),
                _ => f.proc(pid, path, &[], pid),
            };
            if path.is_empty() {
                proc.0.exe.clear();
            }
            if (v >> 28) % 5 == 0 {
                proc.0.cmd.clear();
            }
            if (v >> 30) % 7 == 0 {
                proc.0.start_time_ticks = None;
            }
            procs.push(proc);
        }
        // Preassigned foreign seed 61 must never move or duplicate.
        // Eligibility models the live identity gate and rejects missing generation.
        let mut running = vec![
            (&apps["brave-browser"], pids(&[11])),
            (&apps["other-app"], pids(&[61])),
        ];
        add_private_launcher_apps_under(&apps, &procs, &mut running, &f.0.join("opt"), |p| {
            p.0.start_time_ticks.is_some()
        });
        let got = owned(&running, "brave-browser");
        assert!(got.contains(&11), "round={round}");
        assert!(
            got.iter()
                .all(|p| *p > 1 && *p <= i32::MAX as u32 && *p != 61),
            "round={round} got={got:?}"
        );
        let dedup: HashSet<_> = got.iter().collect();
        assert_eq!(dedup.len(), got.len(), "round={round}");
        assert_eq!(owned(&running, "other-app"), vec![61], "round={round}");
        for pid in got.into_iter().filter(|p| *p != 11) {
            assert!(
                procs
                    .iter()
                    .any(|p| p.0.pid == pid && p.0.exe == f.path("opt/brave-bin/brave")),
                "round={round} unexpected executable PID={pid}"
            );
        }
    }
}

#[test]
fn ambiguous_installed_entry_and_flattened_chromium_flags_are_not_guesses() {
    let f = Temp::new();
    let wanted = f.app("brave-browser", "usr/bin/brave");
    let competitor = f.app("browser-alias", "/usr/local/bin/brave");
    let apps = installed(vec![wanted, competitor]);
    let procs = [f.crashpad(11), f.main(31)];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(
        owned(&running, "brave-browser"),
        vec![11],
        "unobserved desktop alias still makes ownership ambiguous"
    );
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let mut flat_pwa = f.main(40);
    flat_pwa.0.cmd[0].push_str(" --app-id=any");
    let mut flat_helper = f.main(41);
    flat_helper.0.cmd[0].push_str(" --type=renderer");
    let mut misleading = f.main(42);
    misleading.0.cmd[0].push_str("-not-brave");
    let mut flat_good = f.main(43);
    flat_good.0.cmd[0].push_str(" --flag about:blank");
    let procs = [
        f.crashpad(11),
        f.main(31),
        flat_pwa,
        flat_helper,
        misleading,
        flat_good,
        f.proc(44, "opt/brave-bin/../brave-bin/brave", &[], 1),
        f.proc(
            45,
            "opt/brave-bin/brave",
            &["--app", "http://example.invalid"],
            1,
        ),
        f.proc(46, "opt/brave-bin/brave", &["--type", "renderer"], 1),
    ];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11, 31, 43]);
}
#[test]
fn ambiguous_pid_membership_and_duplicate_snapshot_rows_fail_closed() {
    let f = Temp::new();
    let apps = installed(vec![
        f.app("brave-browser", "usr/bin/brave"),
        f.app("other", "usr/bin/other"),
    ]);

    // The same cgroup member appears under two different app rows.
    let procs = [f.crashpad(11), f.main(31)];
    let mut running = vec![
        (&apps["brave-browser"], pids(&[11])),
        (&apps["other"], pids(&[11])),
    ];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11]);
    assert_eq!(owned(&running, "other"), vec![11]);

    // A duplicated anchor with a conflicting path cannot prove the
    // directory, regardless of iteration order.
    for reverse in [false, true] {
        let mut procs = vec![
            f.crashpad(11),
            f.proc(11, "usr/bin/unrelated", &[], 1),
            f.crashpad(12),
            f.main(31),
        ];
        if reverse {
            procs.reverse();
        }
        let mut running = vec![(&apps["brave-browser"], pids(&[11, 12]))];
        f.call(&apps, &procs, &mut running);
        assert_eq!(owned(&running, "brave-browser"), vec![11, 12]);
    }

    // A malformed duplicate candidate can evade argv/path shortlist;
    // it must still be rejected without affecting an independent root.
    let procs = [
        f.crashpad(11),
        f.main(31),
        f.proc(31, "usr/bin/unrelated", &[], 1),
        f.main(32),
    ];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11, 32]);
}

#[test]
fn installed_private_directory_competitor_vetoes_even_without_a_running_row() {
    let f = Temp::new();
    let apps = installed(vec![
        f.app("brave-browser", "usr/bin/brave"),
        f.app("other", "opt/brave-bin/other"),
    ]);
    let procs = [f.crashpad(11), f.main(31)];
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11]);
}

#[test]
fn chromium_posix_single_and_double_dash_switches_never_infer_app_roots() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let mut procs = vec![f.crashpad(11), f.main(31)];
    let mut pid = 40;
    for prefix in ["-", "--"] {
        for (switch, value) in [
            ("type", "renderer"),
            ("app", "https://example.invalid"),
            ("app-id", "fixture-pwa"),
            ("headless", "new"),
        ] {
            let switch = format!("{prefix}{switch}");
            let assigned = format!("{switch}={value}");
            procs.push(f.proc(pid, "opt/brave-bin/brave", &[&assigned], 1));
            pid += 1;
            procs.push(f.proc(pid, "opt/brave-bin/brave", &[&switch, value], 1));
            pid += 1;
            let mut flat = f.main(pid);
            flat.0.cmd[0].push_str(&format!(" {assigned}"));
            procs.push(flat);
            pid += 1;
            let mut flat = f.main(pid);
            flat.0.cmd[0].push_str(&format!(" {switch} {value}"));
            procs.push(flat);
            pid += 1;
            procs.push(f.proc(pid, "opt/brave-bin/brave", &[&switch], 1));
            pid += 1;
            let mut flat = f.main(pid);
            flat.0.cmd[0].push_str(&format!(" {switch}"));
            procs.push(flat);
            pid += 1;
        }
    }
    procs.push(f.proc(
        32,
        "opt/brave-bin/brave",
        &[
            "-incognito",
            "--profile-directory=Default",
            "https://example.invalid",
        ],
        1,
    ));
    let mut running = vec![(&apps["brave-browser"], pids(&[11]))];
    f.call(&apps, &procs, &mut running);
    assert_eq!(owned(&running, "brave-browser"), vec![11, 31, 32]);
}

#[test]
fn duplicate_application_rows_in_distinct_directories_never_infer_roots() {
    let f = Temp::new();
    let apps = installed(vec![f.app("brave-browser", "usr/bin/brave")]);
    let procs = [
        f.crashpad(11),
        f.proc(12, "opt/second/chrome_crashpad_handler", &[], 1),
        f.main(31),
        f.proc(32, "opt/second/brave", &[], 1),
    ];
    for reverse in [false, true] {
        let mut running = vec![
            (&apps["brave-browser"], pids(&[11])),
            (&apps["brave-browser"], pids(&[12])),
        ];
        if reverse {
            running.reverse();
        }
        f.call(&apps, &procs, &mut running);
        assert_eq!(owned(&running, "brave-browser"), vec![11, 12]);
    }
}
