use mc_core::table::{RowKind, Tree, ViewOptions};
use mc_magpie::magpie_types::processes::ProcessUsageStats;
use mc_magpie::{App, Process, Readings};
use std::collections::{HashMap, HashSet};

fn proc(pid: u32, parent: u32, children: &[u32], cpu: f32) -> Process {
    Process {
        pid,
        parent,
        children: children.to_vec(),
        name: format!("p{pid}"),
        usage_stats: ProcessUsageStats {
            cpu_usage: cpu,
            memory_usage: u64::from(pid) * 1000,
            ..Default::default()
        },
        ..Default::default()
    }
}
fn readings(procs: Vec<Process>, app: Option<Vec<u32>>) -> Readings {
    let mut r = Readings::new();
    r.running_processes = procs
        .into_iter()
        .map(|p| (p.pid, p))
        .collect::<HashMap<_, _>>();
    if let Some(pids) = app {
        r.running_apps.insert(
            "example.app".into(),
            App {
                id: "example.app".into(),
                name: "Example".into(),
                command: "example".into(),
                pids,
            },
        );
    }
    r
}
fn visible_pids(tree: &Tree, prefix: &str) -> Vec<u32> {
    tree.nodes
        .iter()
        .filter(|n| n.kind == RowKind::Process && n.key.starts_with(prefix))
        .map(|n| n.pid)
        .collect()
}
fn sum_section(tree: &Tree, prefix: &str, all: bool) -> f32 {
    let expanded = if all {
        tree.nodes
            .iter()
            .map(|n| n.key.clone())
            .collect::<HashSet<_>>()
    } else {
        HashSet::new()
    };
    tree.flatten(&expanded, &ViewOptions::default())
        .iter()
        .filter(|row| tree.nodes[row.node].key.starts_with(prefix))
        .map(|r| tree.nodes[r.node].shown_usage(r.expanded).stats.cpu_usage)
        .sum()
}
#[test]
fn disconnected_native_forest_preserves_kernel_and_orphan() {
    let r = readings(
        vec![
            proc(1, 0, &[10], 1.),
            proc(10, 1, &[], 2.),
            proc(2, 0, &[20], 3.),
            proc(20, 2, &[], 4.),
            proc(30, 99, &[], 5.),
        ],
        None,
    );
    let tree = Tree::apps(&r);
    let mut pids = visible_pids(&tree, "processes/");
    pids.sort_unstable();
    assert_eq!(pids, vec![1, 2, 10, 20, 30]);
    assert_eq!(sum_section(&tree, "processes/", false), 15.);
    assert_eq!(sum_section(&tree, "processes/", true), 15.);
}
#[test]
fn indirect_app_match_does_not_repeat_pid() {
    let r = readings(
        vec![
            proc(1, 0, &[10], 0.),
            proc(10, 1, &[11], 1.),
            proc(11, 10, &[12], 2.),
            proc(12, 11, &[], 4.),
        ],
        Some(vec![10, 12]),
    );
    let tree = Tree::apps(&r);
    assert_eq!(visible_pids(&tree, "apps/"), vec![10, 11, 12]);
    assert_eq!(sum_section(&tree, "apps/", false), 7.);
    assert_eq!(sum_section(&tree, "apps/", true), 7.);
}
#[test]
fn deep_forest_tail_not_silently_discarded() {
    let ps = (1..=520)
        .map(|p| {
            let c = if p == 520 { vec![] } else { vec![p + 1] };
            proc(p, p - 1, &c, 1.)
        })
        .collect();
    let r = readings(ps, Some(vec![500]));
    let tree = Tree::apps(&r);
    assert_eq!(visible_pids(&tree, "processes/").len(), 520);
    assert_eq!(sum_section(&tree, "processes/", false), 520.);
    assert_eq!(sum_section(&tree, "processes/", true), 520.);
}
#[test]
fn cgroup_incomplete_mapping_does_not_hide_processes() {
    let mut r = readings(
        vec![
            proc(1, 0, &[10, 20], 1.),
            proc(10, 1, &[], 2.),
            proc(20, 1, &[], 3.),
        ],
        None,
    );
    r.process_cgroups.insert(1, "/init.scope".into());
    r.process_cgroups.insert(10, "/user.slice".into());
    let tree = Tree::apps(&r);
    assert!(tree.find_by_key("cgroups/hlocal/u/p20").is_some());
    assert_eq!(sum_section(&tree, "cgroups/", false), 6.);
    assert_eq!(sum_section(&tree, "cgroups/", true), 6.);
}
#[test]
fn shared_gpu_client_deduplicated_within_root_not_across_siblings() {
    use mc_core::gpu::{GpuIndices, GpuSnapshot};
    use mc_magpie::magpie_types::gpus::ProcessIdentity;
    let mut r = mc_magpie::synthetic_readings(0, 8);
    let pids = [100, 101];
    r.process_cgroups.insert(pids[0], "/left".into());
    r.process_cgroups.insert(pids[1], "/right".into());
    // Use one physical test GPU; make both PIDs owners of exactly one shared 64MiB client.
    let gpu_id = r.gpus.keys().min().unwrap().clone();
    r.gpus.retain(|k, _| *k == gpu_id);
    for gpu in r.gpus.values_mut() {
        let t = gpu.telemetry.as_mut().unwrap();
        let mut c = t.clients[0].clone();
        c.owners = pids
            .map(|pid| ProcessIdentity {
                pid,
                start_time_ticks: r.running_processes[&pid].start_time_ticks.unwrap(),
            })
            .to_vec();
        c.dedicated_memory_bytes = Some(64 << 20);
        c.shared_memory_bytes = Some(0);
        c.allocated_memory_bytes = Some(64 << 20);
        t.clients = vec![c];
    }
    let snapshot = GpuSnapshot::from_readings(&r, &mut GpuIndices::default(), 1000);
    let mut tree = Tree::apps(&r);
    tree.apply_gpu(&r, &snapshot);
    let bytes = |key: &str| {
        tree.nodes[tree.find_by_key(key).unwrap()]
            .branch_usage()
            .gpu
            .memory
    };
    assert_eq!(bytes("cgroups/hlocal"), Some(64 << 20));
    assert_eq!(bytes("cgroups/hlocal/cleft"), Some(64 << 20));
    assert_eq!(bytes("cgroups/hlocal/cright"), Some(64 << 20));
    // Same client id on a second device is a distinct physical allocation.
    let other = r.gpus[&gpu_id].clone();
    r.gpus.insert("second-gpu".into(), other);
    let snapshot = GpuSnapshot::from_readings(&r, &mut GpuIndices::default(), 1000);
    tree.apply_gpu(&r, &snapshot);
    assert_eq!(
        tree.nodes[tree.find_by_key("cgroups/hlocal").unwrap()]
            .branch_usage()
            .gpu
            .memory,
        Some(128 << 20)
    );
}

#[test]
fn process_gpu_branch_matches_its_displayed_descendants_at_depth_boundary() {
    use mc_core::gpu::{GpuIndices, GpuSnapshot};
    use mc_magpie::magpie_types::gpus::ProcessIdentity;
    let mut r = mc_magpie::synthetic_readings(0, 520);
    let pids: Vec<_> = std::iter::once(1)
        .chain(100..618)
        .chain(std::iter::once(618))
        .collect();
    for (i, pid) in pids.iter().copied().enumerate() {
        let p = r.running_processes.get_mut(&pid).unwrap();
        p.parent = if i == 0 { 0 } else { pids[i - 1] };
        p.children = pids.get(i + 1).into_iter().copied().collect();
        p.usage_stats.cpu_usage = 1.;
    }
    // Only the final PID owns a client. App starts deeper and includes it;
    // process tree's earlier root hits the depth cap first.
    r.running_apps.clear();
    let app_pid = pids[500];
    r.running_apps.insert(
        "example.app".into(),
        App {
            id: "example.app".into(),
            name: "Example".into(),
            command: "example".into(),
            pids: vec![app_pid],
        },
    );
    let last = *pids.last().unwrap();
    let gpu_id = r.gpus.keys().min().unwrap().clone();
    r.gpus.retain(|k, _| *k == gpu_id);
    for gpu in r.gpus.values_mut() {
        let t = gpu.telemetry.as_mut().unwrap();
        let mut c = t.clients[0].clone();
        c.owners = vec![ProcessIdentity {
            pid: last,
            start_time_ticks: r.running_processes[&last].start_time_ticks.unwrap(),
        }];
        c.dedicated_memory_bytes = Some(64 << 20);
        c.shared_memory_bytes = Some(0);
        c.allocated_memory_bytes = Some(64 << 20);
        t.clients = vec![c];
    }
    let snapshot = GpuSnapshot::from_readings(&r, &mut GpuIndices::default(), 1000);
    let mut tree = Tree::apps(&r);
    tree.apply_gpu(&r, &snapshot);
    let app = &tree.nodes[tree
        .find_by_key(&format!("apps/hlocal/aexample.app/p{app_pid}"))
        .unwrap()];
    assert_eq!(app.branch_usage().stats.cpu_usage, 20.);
    assert_eq!(app.branch_usage().gpu.memory, Some(64 << 20));
    let process = tree
        .nodes
        .iter()
        .find(|n| n.kind == RowKind::Process && n.pid == app_pid && n.key.starts_with("processes/"))
        .unwrap();
    assert_eq!(process.branch_usage().stats.cpu_usage, 13.);
    assert_ne!(process.branch_usage().gpu.memory, Some(64 << 20));
}

#[test]
fn gpu_less_branch_exactly_preserves_unsupported_fields() {
    use mc_core::gpu::GpuSnapshot;
    let mut r = readings(
        vec![proc(1, 0, &[10], 1.), proc(10, 1, &[], 2.)],
        Some(vec![1]),
    );
    r.process_cgroups.insert(1, "/".into());
    let gpu = GpuSnapshot::default();
    let expected = gpu.aggregate([1, 10]);
    let fields = |g: &mc_core::gpu::GpuStats| {
        (
            g.usage.percent,
            g.usage.engine.clone(),
            g.usage.state,
            g.dedicated,
            g.shared,
            g.memory,
            g.dedicated_state,
            g.shared_state,
            g.memory_state,
            g.memory_is_resident,
        )
    };
    let mut t = Tree::apps(&r);
    t.apply_gpu(&r, &gpu);
    for n in t.nodes.iter().filter(|n| n.branch.is_some()) {
        assert_eq!(fields(&n.branch_usage().gpu), fields(&expected));
    }
}

#[test]
fn malformed_cycle_and_duplicate_edge_are_bounded_and_unique() {
    // A non-atomic snapshot may contain a stale edge or PID reuse. Never recursively count
    // such an edge forever, or count its process more than once.
    let r = readings(
        vec![proc(1, 0, &[10, 10], 1.), proc(10, 1, &[1], 2.)],
        Some(vec![1, 10]),
    );
    let tree = Tree::apps(&r);
    assert_eq!(visible_pids(&tree, "processes/"), vec![1, 10]);
    assert_eq!(visible_pids(&tree, "apps/"), vec![1, 10]);
    assert_eq!(sum_section(&tree, "apps/", false), 3.);
    assert_eq!(sum_section(&tree, "processes/", false), 3.);
}

#[test]
fn seeded_forest_conserves_snapshot_totals_with_partial_memberships() {
    // Deterministic adversarial graphs: duplicate, absent, cyclic, inconsistent parent/child
    // links and cgroup names containing reserved persistence characters.
    let mut random = 0x3498_ffe0_7ac5_1299_u64;
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random as u32
    };
    for trial in 0..128 {
        let n = 30 + next() % 71;
        let processes = (1..=n)
            .map(|pid| {
                let parent = next() % (n + 2);
                let children = (0..next() % 4)
                    .map(|_| next() % (n + 2))
                    .collect::<Vec<_>>();
                proc(pid, parent, &children, 1.)
            })
            .collect();
        let members = vec![1, 1 + next() % n, 1 + next() % n, n];
        let mut r = readings(processes, Some(members.clone()));
        r.process_cgroups.insert(1, "/team;blue".into());
        for pid in 2..=n {
            if !next().is_multiple_of(3) {
                let names = ["/", "/team;blue", "/team%3Bblue", "/a/Unknown", "/a/p1"];
                r.process_cgroups
                    .insert(pid, names[(next() as usize) % names.len()].into());
            }
        }
        let mut closure = HashSet::new();
        let mut roots = members;
        while let Some(pid) = roots.pop() {
            if let Some(p) = r.running_processes.get(&pid)
                && closure.insert(pid)
            {
                roots.extend_from_slice(&p.children);
            }
        }
        let tree = Tree::apps(&r);
        let keys = tree
            .nodes
            .iter()
            .map(|node| &node.key)
            .collect::<HashSet<_>>();
        assert_eq!(keys.len(), tree.nodes.len(), "trial {trial}");
        for (prefix, expected) in [
            ("processes/", (1..=n).collect::<HashSet<_>>()),
            ("cgroups/", (1..=n).collect::<HashSet<_>>()),
            ("apps/", closure),
        ] {
            let pids = visible_pids(&tree, prefix);
            assert_eq!(pids.len(), expected.len(), "trial {trial}, {prefix}");
            assert_eq!(pids.into_iter().collect::<HashSet<_>>(), expected);
            for expanded in [false, true] {
                assert_eq!(
                    sum_section(&tree, prefix, expanded),
                    expected.len() as f32,
                    "trial {trial}, {prefix}, expanded={expanded}"
                );
            }
        }
    }
}
