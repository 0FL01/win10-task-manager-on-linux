/* crates/mc-core/src/table.rs
 *
 * Copyright 2026 Mission Center Developers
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

//! Tree model behind the Apps and Services tables, ported from the GTK `table_view/models.rs`.
//!
//! A [`Tree`] is rebuilt from scratch for each snapshot (cheap: a few thousand nodes at most)
//! and turned into a flat list of visible rows with [`Tree::flatten`]. Sorting, filtering and
//! flattening only happen when the data, the sort order, the search text or the expanded set
//! change; the UI then renders just the rows in the viewport.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use mc_magpie::magpie_types::processes::ProcessUsageStats;
use mc_magpie::{App, Process, Readings, Service};
use textdistance::nstr::levenshtein;

use crate::config::SortOrder;
use crate::gpu::{GpuSnapshot, GpuStats};
use crate::i18n::i18n;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowKind {
    SectionHeader,
    App,
    /// A control group (cgroup v2) with its nested groups and processes
    Cgroup,
    Process,
    /// Independently measured system totals and memory counters (not a partition).
    OutsideMemory,
    Service,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowIcon {
    /// Generic executable icon
    Default,
    /// Generic icon of a process that belongs to a service
    ServiceProcess,
    /// Control group that is not a service
    Cgroup,
    /// The whole machine: roots of the sections
    Computer,
    /// The kernel and its memory
    Kernel,
    /// Icon of the app with this id (resolved through the app icon cache)
    App(String),
    /// One of the bundled service state icons
    Service(ServiceIcon),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServiceIcon {
    Running,
    Failed,
    Stopped,
    Disabled,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServiceInfo {
    pub id: u64,
    pub running: bool,
    pub enabled: bool,
    pub failed: bool,
    pub user: String,
    pub group: String,
    pub file_path: String,
    pub description: String,
}

impl ServiceInfo {
    pub fn stopped(&self) -> bool {
        !self.running && !self.failed && self.enabled
    }

    pub fn disabled(&self) -> bool {
        !self.enabled && !self.running && !self.failed
    }

    pub fn icon(&self) -> ServiceIcon {
        if self.running {
            ServiceIcon::Running
        } else if self.failed {
            ServiceIcon::Failed
        } else if self.enabled {
            ServiceIcon::Stopped
        } else {
            ServiceIcon::Disabled
        }
    }
}

/// Resource usage of one process or of a set of processes.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub stats: ProcessUsageStats,
    pub gpu: GpuStats,
}

#[derive(Debug, Clone)]
pub struct Node {
    /// Stable identity used to remember expansion and selection across snapshots.
    pub key: String,
    pub kind: RowKind,
    pub section: u8,
    pub name: String,
    pub pid: u32,
    pub process_start_time_ticks: Option<u64>,
    pub command_line: String,
    pub icon: RowIcon,
    /// Process rows: the process alone. Service rows: all their processes. Apps and control
    /// groups: nothing, their processes have rows of their own.
    pub own: Usage,
    /// Process rows with children: the process and all its descendants. Apps: all their
    /// processes. Control groups: every process inside, nested groups included.
    pub branch: Option<Box<Usage>>,
    pub service: Option<ServiceInfo>,
    /// Control group rows of a service and the processes in them: key of its row in
    /// [`Tree::services`]
    pub linked_service: Option<String>,
    /// For app rows: every pid belonging to the app.
    pub app_pids: Vec<u32>,
    /// Semantic primary app members eligible for an app action. Presentation-only recovery
    /// roots (e.g. a depth-cap tail) must not expand the signal authority of an app row.
    pub app_action_pids: Vec<u32>,
    pub children: Vec<usize>,
    /// Only the memory is known: the other columns show a dash
    pub memory_only: bool,
}

impl Node {
    fn new(key: String, kind: RowKind, section: u8, name: String) -> Self {
        Self {
            key,
            kind,
            section,
            name,
            pid: 0,
            process_start_time_ticks: None,
            command_line: String::new(),
            icon: RowIcon::None,
            own: Usage::default(),
            branch: None,
            service: None,
            linked_service: None,
            app_pids: vec![],
            app_action_pids: vec![],
            children: vec![],
            memory_only: false,
        }
    }

    fn process(key: String, section: u8, process: &Process) -> Self {
        let mut node = Self::new(key, RowKind::Process, section, pretty_process_name(process));
        node.pid = process.pid;
        node.process_start_time_ticks = process.start_time_ticks;
        node.command_line = process.cmd.join(" ");
        node.own.stats = process.usage_stats;
        node
    }

    /// Usage of the row with everything below it, independent of expansion (sorting).
    pub fn branch_usage(&self) -> &Usage {
        self.branch.as_deref().unwrap_or(&self.own)
    }

    /// Usage shown in the row: an expanded process leaves its descendants to their own rows.
    pub fn shown_usage(&self, expanded: bool) -> &Usage {
        // The system totals are measured independently, not computed from their
        // children. Keep them visible when expanded even though the counters overlap.
        if expanded && self.kind != RowKind::OutsideMemory {
            &self.own
        } else {
            self.branch_usage()
        }
    }

    /// An expanded app or control group has no usage of its own to show: everything is in the
    /// rows below it. Its zeros are not measurements.
    pub fn usage_is_in_children(&self, expanded: bool) -> bool {
        expanded && !self.children.is_empty() && matches!(self.kind, RowKind::App | RowKind::Cgroup)
    }

    fn outside_memory(key: String, name: String, bytes: u64) -> Self {
        let mut node = Self::new(key, RowKind::OutsideMemory, SYSTEM_SECTION, name);
        node.icon = RowIcon::Kernel;
        let mut usage = Usage::default();
        usage.stats.memory_usage = bytes;
        node.branch = Some(Box::new(usage));
        node.memory_only = true;
        node
    }

    fn set_usage(&mut self, stats: ProcessUsageStats, gpu: GpuStats) {
        self.branch = Some(Box::new(Usage { stats, gpu }));
        self.memory_only = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Column {
    Name,
    Pid,
    Cpu,
    Memory,
    Swap,
    Drive,
    Network,
    Gpu,
    GpuEngine,
    GpuMemory,
    GpuDedicatedMemory,
    GpuSharedMemory,
}

impl Column {
    pub const ALL: [Column; 12] = [
        Column::Name,
        Column::Pid,
        Column::Cpu,
        Column::Memory,
        Column::Swap,
        Column::Drive,
        Column::Network,
        Column::Gpu,
        Column::GpuDedicatedMemory,
        Column::GpuMemory,
        Column::GpuSharedMemory,
        Column::GpuEngine,
    ];

    /// Identifier persisted in the settings (same as the GTK column ids).
    pub fn id(&self) -> &'static str {
        match self {
            Column::Name => "name",
            Column::Pid => "pid",
            Column::Cpu => "cpu",
            Column::Memory => "memory",
            Column::Swap => "swap",
            Column::Drive => "drive",
            Column::Network => "network",
            Column::Gpu => "gpu",
            Column::GpuEngine => "gpu_engine",
            Column::GpuMemory => "gpu_memory",
            Column::GpuDedicatedMemory => "dedicated_gpu_memory",
            Column::GpuSharedMemory => "shared_gpu_memory",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    /// Value siblings are sorted by: the whole branch, so expanding a row does not move it.
    fn sort_value(&self, node: &Node) -> Option<f64> {
        if node.memory_only && *self != Self::Memory {
            return None;
        }
        self.value(node.branch_usage())
    }

    /// The number a numeric column shows, `None` for text and what is not known.
    fn value(&self, usage: &Usage) -> Option<f64> {
        let Usage { stats: s, gpu } = usage;
        Some(match self {
            Column::Cpu => s.cpu_usage as f64,
            Column::Memory => s.memory_usage as f64,
            Column::Swap => s.swap_usage as f64,
            Column::Drive => s.disk_usage as f64,
            Column::Network => s.network_usage as f64,
            Column::Gpu => gpu.usage.percent? as f64,
            Column::GpuMemory => gpu.memory? as f64,
            Column::GpuDedicatedMemory => gpu.dedicated? as f64,
            Column::GpuSharedMemory => gpu.shared? as f64,
            Column::Name | Column::Pid | Column::GpuEngine => return None,
        })
    }

    fn compare(&self, lhs: &Node, rhs: &Node) -> Ordering {
        let (lhs_usage, rhs_usage) = (lhs.branch_usage(), rhs.branch_usage());
        let (l, r) = (&lhs_usage.stats, &rhs_usage.stats);
        let (lhs_gpu, rhs_gpu) = (&lhs_usage.gpu, &rhs_usage.gpu);
        match self {
            Column::Name => lhs.name.to_lowercase().cmp(&rhs.name.to_lowercase()),
            Column::Pid => lhs.pid.cmp(&rhs.pid),
            Column::Cpu => l
                .cpu_usage
                .partial_cmp(&r.cpu_usage)
                .unwrap_or(Ordering::Equal),
            Column::Memory => l.memory_usage.cmp(&r.memory_usage),
            Column::Swap => l.swap_usage.cmp(&r.swap_usage),
            Column::Drive => l
                .disk_usage
                .partial_cmp(&r.disk_usage)
                .unwrap_or(Ordering::Equal),
            Column::Network => l
                .network_usage
                .partial_cmp(&r.network_usage)
                .unwrap_or(Ordering::Equal),
            Column::Gpu => lhs_gpu
                .usage
                .percent
                .partial_cmp(&rhs_gpu.usage.percent)
                .unwrap_or(Ordering::Equal),
            Column::GpuEngine => lhs_gpu.usage.engine.cmp(&rhs_gpu.usage.engine),
            Column::GpuMemory => lhs_gpu.memory.cmp(&rhs_gpu.memory),
            Column::GpuDedicatedMemory => lhs_gpu.dedicated.cmp(&rhs_gpu.dedicated),
            Column::GpuSharedMemory => lhs_gpu.shared.cmp(&rhs_gpu.shared),
        }
    }

    fn value_known(&self, node: &Node) -> Option<bool> {
        match self {
            Self::GpuEngine => {
                Some(!node.memory_only && node.branch_usage().gpu.usage.engine.is_some())
            }
            Self::Cpu
            | Self::Swap
            | Self::Drive
            | Self::Network
            | Self::Gpu
            | Self::GpuMemory
            | Self::GpuDedicatedMemory
            | Self::GpuSharedMemory => Some(self.sort_value(node).is_some()),
            _ => None,
        }
    }
}

/// Parses a `;` separated column order; unknown ids are skipped, missing columns appended.
pub fn parse_column_order(raw: &str) -> Vec<Column> {
    let mut order = raw
        .split(';')
        .filter_map(Column::from_id)
        .fold(Vec::new(), |mut acc, c| {
            if !acc.contains(&c) {
                acc.push(c);
            }
            acc
        });
    for c in Column::ALL {
        if !order.contains(&c) {
            order.push(c);
        }
    }
    order
}

pub fn serialize_column_order(order: &[Column]) -> String {
    order.iter().map(|c| c.id()).collect::<Vec<_>>().join(";")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServiceFilter {
    pub running: bool,
    pub failed: bool,
    pub stopped: bool,
    pub disabled: bool,
}

impl ServiceFilter {
    fn active(&self) -> bool {
        self.running || self.failed || self.stopped || self.disabled
    }

    fn matches(&self, info: &ServiceInfo) -> bool {
        (self.running && info.running)
            || (self.failed && info.failed)
            || (self.stopped && info.stopped())
            || (self.disabled && info.disabled())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewOptions {
    pub sort_column: Option<Column>,
    pub sort_order: SortOrder,
    pub search: String,
    pub service_filter: ServiceFilter,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            sort_column: None,
            sort_order: SortOrder::None,
            search: String::new(),
            service_filter: ServiceFilter::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleRow {
    pub node: usize,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
}

/// Order of the sections in the Processes tab ([`Node::section`]).
const APPS_SECTION: u8 = 0;
const SYSTEM_SECTION: u8 = 1;
const CGROUPS_SECTION: u8 = 2;
const PROCESSES_SECTION: u8 = 3;

/// Key of the section with independently measured machine and memory counters.
pub const SYSTEM_SECTION_KEY: &str = "outside";

const OUTSIDE_MEMORY_KEY: &str = "outside/";

/// Name of a row about memory outside processes that is not a process.
pub fn outside_memory_name(key: &str, host: &str) -> String {
    match key.rsplit_once('/').map_or("", |(_, id)| id) {
        "all" => i18n("Processes (sum of process memory)"),
        "gpu" => i18n("Active GPU objects (RAM)"),
        "gpu-pool" => i18n("RAM kept by the GPU driver for reuse"),
        "slab" => i18n("Unreclaimable slab"),
        "page-tables" => i18n("Page tables"),
        "stacks" => i18n("Kernel stacks"),
        "percpu" => i18n("Per-CPU data"),
        "zram" => i18n("Zram allocator memory"),
        _ if host.is_empty() => "/".into(),
        _ => host.to_owned(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub roots: Vec<usize>,
}

/// Mirrors the "pretty name" computation of the GTK process rows.
pub fn pretty_process_name(process: &Process) -> String {
    let name = if process.exe.is_empty() {
        if let Some(cmd) = process.cmd.first() {
            let mut cmd = cmd
                .split_ascii_whitespace()
                .next()
                .and_then(|s| s.split('/').next_back())
                .unwrap_or(&process.name);
            if let Some(s) = cmd.strip_suffix(':') {
                cmd = s;
            }
            cmd.trim()
        } else {
            process.name.trim()
        }
    } else {
        let exe_name = process.exe.split('/').next_back().unwrap_or(&process.name);
        if exe_name.starts_with("wine") {
            if process.cmd.is_empty() {
                process.name.trim()
            } else {
                process.cmd[0]
                    .split('\\')
                    .next_back()
                    .unwrap_or(&process.name)
                    .split('/')
                    .next_back()
                    .unwrap_or(&process.name)
                    .trim()
            }
        } else {
            exe_name.trim()
        }
    };

    name.to_owned()
}

/// Existing PIDs reachable from the supplied roots via snapshot child links.
fn descendants(
    process_map: &HashMap<u32, Process>,
    roots: impl IntoIterator<Item = u32>,
) -> HashSet<u32> {
    let mut pending: Vec<_> = roots.into_iter().collect();
    let mut pids = HashSet::new();
    while let Some(pid) = pending.pop() {
        if let Some(process) = process_map.get(&pid)
            && pids.insert(pid)
        {
            pending.extend(process.children.iter().copied());
        }
    }
    pids
}

/// Roots of the induced process forest, including kernel and missing-parent islands.
fn forest_roots(pids: &HashSet<u32>, process_map: &HashMap<u32, Process>) -> Vec<u32> {
    let mut roots: Vec<_> = pids
        .iter()
        .copied()
        .filter(|pid| !pids.contains(&process_map[pid].parent))
        .collect();
    roots.sort_unstable();
    roots
}

pub fn primary_processes(app: &App, process_map: &HashMap<u32, Process>) -> Vec<u32> {
    let pids = descendants(process_map, app.pids.iter().copied());
    let mut roots = forest_roots(&pids, process_map);
    // A racing or malformed snapshot may contain a cycle. Pick a stable entry point;
    // add_forest visits the remaining components exactly once.
    if roots.is_empty() {
        roots.extend(pids.iter().min().copied());
    }
    roots
}

impl Tree {
    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    #[allow(clippy::too_many_arguments)]
    fn add_process(
        &mut self,
        process_map: &HashMap<u32, Process>,
        pid: u32,
        parent_key: &str,
        section: u8,
        inherited_icon: &RowIcon,
        app_icons: &HashMap<u32, String>,
        depth_guard: u16,
        visited: &mut HashSet<u32>,
    ) -> Option<usize> {
        let process = process_map.get(&pid)?;
        if depth_guard > 512 || !visited.insert(pid) {
            return None;
        }

        let key = format!("{parent_key}/p{pid}");
        let mut node = Node::process(key.clone(), section, process);
        node.icon = match app_icons.get(&pid) {
            Some(app_id) => RowIcon::App(app_id.clone()),
            None => inherited_icon.clone(),
        };

        let icon = node.icon.clone();
        let index = self.push(node);

        let mut children = process.children.clone();
        children.sort_unstable();
        for child in children {
            if let Some(c) = self.add_process(
                process_map,
                child,
                &key,
                section,
                &icon,
                app_icons,
                depth_guard + 1,
                visited,
            ) {
                self.nodes[index].children.push(c);
            }
        }

        if !self.nodes[index].children.is_empty() {
            let mut stats = process.usage_stats;
            for &child in &self.nodes[index].children {
                stats.merge(&self.nodes[child].branch_usage().stats);
            }
            self.nodes[index].branch = Some(Box::new(Usage {
                stats,
                gpu: GpuStats::default(),
            }));
        }

        Some(index)
    }

    /// Build a complete forest, without duplicating PIDs or recursing indefinitely.
    /// The depth cap bounds path/stack growth. A tail beyond it remains reachable as a
    /// separate root rather than disappearing from the view and its accounting.
    #[allow(clippy::too_many_arguments)]
    fn add_forest(
        &mut self,
        process_map: &HashMap<u32, Process>,
        pids: &HashSet<u32>,
        roots: Vec<u32>,
        parent_key: &str,
        section: u8,
        inherited_icon: &RowIcon,
        app_icons: &HashMap<u32, String>,
    ) -> Vec<usize> {
        let mut visited = HashSet::with_capacity(pids.len());
        let mut rows = Vec::new();
        // Normally the first pass visits everything. The second pass is a bounded recovery
        // for missing links, depth-cap tails, and cycles in a non-atomic process snapshot.
        let mut remaining: Vec<_> = pids.iter().copied().collect();
        remaining.sort_unstable();
        for pid in roots.into_iter().chain(remaining) {
            if let Some(row) = self.add_process(
                process_map,
                pid,
                parent_key,
                section,
                inherited_icon,
                app_icons,
                0,
                &mut visited,
            ) {
                rows.push(row);
            }
        }
        rows
    }

    /// The control group tree from the root group down; in each group its processes, flat.
    /// Returns the root group's row.
    fn add_cgroups(&mut self, readings: &Readings, icons: &HashMap<u32, RowIcon>) -> Option<usize> {
        // The entire section is unavailable on v1/Flatpak; a partial v2 snapshot
        // must not present only the readable subset as the whole machine.
        if !readings.process_cgroups.iter().any(|(pid, path)| {
            readings.running_processes.contains_key(pid) && path.starts_with('/')
        }) {
            return None;
        }
        let mut pids: Vec<u32> = readings.running_processes.keys().copied().collect();
        pids.sort_unstable();

        // The root group is the whole machine
        let host = &readings.host;
        let name = if host.name.is_empty() {
            "/"
        } else {
            &host.name
        };
        let key = format!("cgroups/h{}", host.id);
        let mut root = Node::new(key, RowKind::Cgroup, CGROUPS_SECTION, name.to_owned());
        root.icon = RowIcon::Computer;
        let root = self.push(root);
        let mut groups: HashMap<String, usize> = HashMap::new();
        let mut unknown = None;
        for pid in pids {
            let mut parent = root;
            if let Some(path) = readings
                .process_cgroups
                .get(&pid)
                .filter(|p| p.starts_with('/'))
            {
                let mut group_path = String::new();
                for name in path.split('/').filter(|name| !name.is_empty()) {
                    let user_manager = below_user_manager(&group_path);
                    group_path = format!("{group_path}/{name}");
                    // The marker keeps group names apart from the `/p<pid>` of process keys.
                    // Escape the settings delimiter and escape marker, not the display name.
                    let key_name = name.replace('%', "%25").replace(';', "%3B");
                    let key = format!("{}/c{key_name}", self.nodes[parent].key);
                    parent = match groups.get(&key) {
                        Some(&index) => index,
                        None => {
                            let mut node = Node::new(
                                key.clone(),
                                RowKind::Cgroup,
                                CGROUPS_SECTION,
                                name.to_owned(),
                            );
                            if name.ends_with(".service") {
                                node.icon = RowIcon::Service(ServiceIcon::Running);
                                node.linked_service =
                                    linked_service(readings, &group_path, name, user_manager);
                            } else {
                                node.icon = RowIcon::Cgroup;
                                // Groups inside a service belong to it; a slice inside the
                                // user's manager holds services of its own
                                if !name.ends_with(".slice") {
                                    node.linked_service = self.nodes[parent].linked_service.clone();
                                }
                            }
                            let index = self.push(node);
                            self.nodes[parent].children.push(index);
                            groups.insert(key, index);
                            index
                        }
                    };
                }
            } else {
                // A failed/expired process observation is not the root cgroup.
                // Keep it visible but explicitly refuse to attribute its membership.
                parent = *unknown.get_or_insert_with(|| {
                    let mut node = Node::new(
                        format!("{}/u", self.nodes[root].key),
                        RowKind::Cgroup,
                        CGROUPS_SECTION,
                        i18n("Unknown"),
                    );
                    node.icon = RowIcon::Cgroup;
                    let index = self.push(node);
                    self.nodes[root].children.push(index);
                    index
                });
            }
            let key = format!("{}/p{pid}", self.nodes[parent].key);
            let process = &readings.running_processes[&pid];
            let mut node = Node::process(key, CGROUPS_SECTION, process);
            node.icon = icons.get(&pid).cloned().unwrap_or(RowIcon::Default);
            node.linked_service = self.nodes[parent].linked_service.clone();
            let index = self.push(node);
            self.nodes[parent].children.push(index);
        }

        // Rows are created after their parents, so going backwards finishes children first
        for index in (root..self.nodes.len()).rev() {
            if self.nodes[index].kind != RowKind::Cgroup {
                continue;
            }
            let mut stats = ProcessUsageStats::default();
            for &child in &self.nodes[index].children {
                stats.merge(&self.nodes[child].branch_usage().stats);
            }
            self.nodes[index].branch = Some(Box::new(Usage {
                stats,
                gpu: GpuStats::default(),
            }));
        }
        Some(root)
    }

    /// Machine totals match Performance; the children are independently sampled
    /// observations, not a physical partition. Process memory is hybrid RSS-derived
    /// memory (an estimated share of file-backed residency, full anonymous and shmem
    /// RSS) or plain RSS on fallback. Even exact PSS includes reclaimable pages, so
    /// its sum is not a component of MemTotal-MemAvailable. GPU fdinfo allocation or
    /// residency can overlap CPU mappings and be shared across processes.
    /// GPUActive and GPUReclaim are displayed as kernel counters, not as bytes
    /// inferred to be outside all process mappings. Never infer an "Other" or
    /// per-PID physical RAM remainder from these incompatible accounting domains.
    pub fn add_system(&mut self, readings: &Readings, gpu: &GpuSnapshot) {
        let Some(outside) = &readings.outside_memory else {
            return;
        };
        let mem = &readings.mem_info;
        let process_map = &readings.running_processes;
        let machine = machine_usage(readings);

        let host = &readings.host;
        let mut header = Node::new(
            SYSTEM_SECTION_KEY.into(),
            RowKind::SectionHeader,
            SYSTEM_SECTION,
            i18n("System (non-additive)"),
        );
        let key = format!("{OUTSIDE_MEMORY_KEY}h{}", host.id);
        let row = |key: String, bytes: u64| {
            let name = outside_memory_name(&key, &host.name);
            Node::outside_memory(key, name, bytes)
        };
        let mut root = row(key.clone(), 0);
        root.icon = RowIcon::Computer;
        root.set_usage(machine, gpu.total());
        let root = self.push(root);
        header.children.push(root);
        let header = self.push(header);
        self.roots.insert(1, header); // After "Apps"

        // A malformed snapshot must not turn a sum into a wrapped (or saturated)
        // measurement. Omit the aggregate if a counter cannot be represented.
        let processes =
            process_map
                .values()
                .try_fold(ProcessUsageStats::default(), |mut sum, process| {
                    let stats = &process.usage_stats;
                    sum.memory_usage.checked_add(stats.memory_usage)?;
                    sum.swap_usage.checked_add(stats.swap_usage)?;
                    sum.gpu_memory_usage.checked_add(stats.gpu_memory_usage)?;
                    sum.merge(stats);
                    Some(sum)
                });
        if let Some(processes) = processes {
            let mut all = row(format!("{key}/all"), 0);
            all.icon = RowIcon::Default;
            all.set_usage(processes, gpu.aggregate(process_map.keys().copied()));
            let all = self.push(all);
            self.nodes[root].children.push(all);
        }

        // A zero in the legacy mandatory memory fields may mean unavailable;
        // the optional host counters distinguish a measured zero from absence.
        let nonzero = |bytes| Some(bytes).filter(|&bytes| bytes > 0);
        let kernel = [
            ("slab", nonzero(mem.s_unreclaim)),
            (
                "page-tables",
                mem.page_tables
                    .checked_add(mem.sec_page_tables)
                    .and_then(nonzero),
            ),
            ("stacks", nonzero(mem.kernel_stack)),
            ("percpu", nonzero(mem.percpu)),
            ("zram", outside.zram),
            ("gpu-pool", outside.gpu_pool),
            ("gpu", outside.gpu),
        ];
        let parts = kernel
            .into_iter()
            .filter_map(|(id, bytes)| bytes.map(|bytes| row(format!("{key}/{id}"), bytes)))
            .collect();
        self.push_children(root, parts);
    }

    /// Carries the service found through the control group to every row of a process.
    fn link_processes_to_services(&mut self) {
        let is_process = |node: &Node| node.pid != 0 && node.kind != RowKind::App;
        let services: HashMap<u32, String> = self
            .nodes
            .iter()
            .filter(|node| is_process(node))
            .filter_map(|node| Some((node.pid, node.linked_service.clone()?)))
            .collect();
        for node in self.nodes.iter_mut().filter(|node| is_process(node)) {
            let Some(service) = services.get(&node.pid) else {
                continue;
            };
            node.linked_service = Some(service.clone());
            if node.icon == RowIcon::Default {
                node.icon = RowIcon::ServiceProcess;
            }
        }
    }

    fn push_children(&mut self, parent: usize, children: Vec<Node>) {
        for child in children {
            let child = self.push(child);
            self.nodes[parent].children.push(child);
        }
    }

    /// Builds the Processes tab tree: the sections "Apps", "Control groups" and "Processes",
    /// the last two each with its single root.
    pub fn apps(readings: &Readings) -> Self {
        let mut tree = Tree::default();
        let process_map = &readings.running_processes;

        let apps_header = tree.push(Node::new(
            "apps".into(),
            RowKind::SectionHeader,
            APPS_SECTION,
            i18n("Apps"),
        ));
        let procs_header = tree.push(Node::new(
            "processes".into(),
            RowKind::SectionHeader,
            PROCESSES_SECTION,
            i18n("Processes"),
        ));
        tree.roots = vec![apps_header, procs_header];

        let mut apps = readings.running_apps.values().collect::<Vec<_>>();
        apps.sort_by(|a, b| a.id.cmp(&b.id));

        // pid -> app id, for the icons of processes belonging to an app
        let mut app_icons = HashMap::new();
        let mut app_forests = Vec::with_capacity(apps.len());
        for app in &apps {
            let pids = descendants(process_map, app.pids.iter().copied());
            let mut primary = forest_roots(&pids, process_map);
            if primary.is_empty() {
                primary.extend(pids.iter().min().copied());
            }
            for pid in &primary {
                app_icons.insert(*pid, app.id.clone());
            }
            app_forests.push((pids, primary));
        }

        let pids: HashSet<_> = process_map.keys().copied().collect();
        tree.nodes[procs_header].children = tree.add_forest(
            process_map,
            &pids,
            forest_roots(&pids, process_map),
            &format!("processes/h{}", readings.host.id),
            PROCESSES_SECTION,
            &RowIcon::Default,
            &app_icons,
        );

        // The same icons as in the process tree, inherited ones included
        let icons = tree
            .nodes
            .iter()
            .filter(|n| n.kind == RowKind::Process)
            .map(|n| (n.pid, n.icon.clone()))
            .collect();
        // PID 1 stands for the machine where it is the root of everything
        for index in tree.nodes[procs_header].children.clone() {
            if tree.nodes[index].pid == 1 {
                tree.nodes[index].icon = RowIcon::Computer;
            }
        }
        if let Some(root) = tree.add_cgroups(readings, &icons) {
            let mut header = Node::new(
                "cgroups".into(),
                RowKind::SectionHeader,
                CGROUPS_SECTION,
                i18n("Control groups"),
            );
            header.children.push(root);
            let header = tree.push(header);
            tree.roots.insert(1, header);
        }

        for (app, (pids, primary)) in apps.into_iter().zip(app_forests) {
            if primary.is_empty() {
                log::debug!(target: "TaskManager::AppsPage", "Failed to find primary PID for app {}", app.name);
                continue;
            }

            let key = format!("apps/h{}/a{}", readings.host.id, app.id);
            let mut node = Node::new(key.clone(), RowKind::App, APPS_SECTION, app.name.clone());
            node.icon = RowIcon::App(app.id.clone());
            node.command_line = app.command.clone();
            node.app_pids = app.pids.clone();
            node.app_action_pids = primary
                .iter()
                .copied()
                .filter(|pid| app.pids.contains(pid))
                .collect();
            node.pid = primary[0];

            let index = tree.push(node);
            let children = tree.add_forest(
                process_map,
                &pids,
                primary,
                &key,
                APPS_SECTION,
                &RowIcon::App(app.id.clone()),
                &app_icons,
            );
            let mut usage_stats = ProcessUsageStats::default();
            for &child in &children {
                usage_stats.merge(&tree.nodes[child].branch_usage().stats);
            }
            tree.nodes[index].children = children;
            tree.nodes[index].branch = Some(Box::new(Usage {
                stats: usage_stats,
                gpu: GpuStats::default(),
            }));
            tree.nodes[apps_header].children.push(index);
        }

        tree.link_processes_to_services();
        tree
    }

    /// Builds the Services page tree: "User Services" and "System Services" sections.
    pub fn services(readings: &Readings) -> Self {
        let mut tree = Tree::default();
        let process_map = &readings.running_processes;

        let user_header = tree.push(Node::new(
            "user".into(),
            RowKind::SectionHeader,
            0,
            i18n("User Services"),
        ));
        let system_header = tree.push(Node::new(
            "system".into(),
            RowKind::SectionHeader,
            1,
            i18n("System Services"),
        ));
        tree.roots = vec![user_header, system_header];

        for (header, section, prefix, services) in [
            (user_header, 0u8, "user", &readings.user_services),
            (system_header, 1u8, "system", &readings.system_services),
        ] {
            let mut services = services.values().collect::<Vec<&Service>>();
            services.sort_by(|a, b| a.name.cmp(&b.name));

            for service in services {
                let key = service_key(prefix, service.id);
                let mut node =
                    Node::new(key.clone(), RowKind::Service, section, service.name.clone());
                let info = ServiceInfo {
                    id: service.id,
                    running: service.running,
                    enabled: service.enabled,
                    failed: service.failed,
                    user: service.user.clone().unwrap_or_default(),
                    group: service.group.clone().unwrap_or_default(),
                    file_path: service.file_path.clone().unwrap_or_default(),
                    description: service.description.clone().unwrap_or_default(),
                };
                node.icon = RowIcon::Service(info.icon());
                node.pid = service.pid.unwrap_or_default();
                node.service = Some(info.clone());

                if let Some(process) = service.pid.and_then(|pid| process_map.get(&pid)) {
                    node.own.stats = process.merged_usage_stats(process_map);
                }

                let index = tree.push(node);
                if let Some(pid) = service.pid
                    && let Some(c) = tree.add_process(
                        process_map,
                        pid,
                        &key,
                        section,
                        &RowIcon::Default,
                        &HashMap::new(),
                        0,
                        &mut HashSet::new(),
                    )
                {
                    tree.nodes[c].service = Some(info);
                    tree.nodes[index].children.push(c);
                }
                tree.nodes[header].children.push(index);
            }
        }

        tree
    }

    pub fn find_by_key(&self, key: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.key == key)
    }

    /// GPU groups use unique process/client identities, independently of the legacy scalar stats.
    pub fn apply_gpu(&mut self, readings: &Readings, gpu: &GpuSnapshot) {
        self.apply_branch_gpu(gpu);
        for node in &mut self.nodes {
            if matches!(node.kind, RowKind::SectionHeader | RowKind::OutsideMemory) {
                continue;
            }
            if node.kind == RowKind::Cgroup {
                node.own.gpu = node.branch_usage().gpu.nothing_used();
                continue;
            }
            if node.kind == RowKind::Process {
                node.own.gpu = gpu
                    .processes
                    .get(&node.pid)
                    .cloned()
                    .unwrap_or_else(|| gpu.aggregate([node.pid]));
                continue;
            }
            // Apps and services include descendants
            // App matching and process collection are separate observations. Do not feed stale
            // app member PIDs to GPU aggregation when the scalar forest could not observe them.
            let pids = if node.kind == RowKind::App {
                descendants(&readings.running_processes, node.app_pids.iter().copied())
            } else {
                let mut pids = descendants(&readings.running_processes, [node.pid]);
                // Preserve service rows' existing no-observation semantics.
                pids.insert(node.pid);
                pids
            };
            let total = gpu.aggregate(pids);
            match &mut node.branch {
                Some(branch) => {
                    node.own.gpu = total.nothing_used();
                    branch.gpu = total;
                }
                None => node.own.gpu = total,
            }
        }
    }

    /// Branch totals aggregate the PIDs anew: summing the rows would count shared clients twice.
    fn apply_branch_gpu(&mut self, gpu: &GpuSnapshot) {
        // A depth-limited or repaired subtree can have different membership under an
        // app than under the process forest, so a PID alone is not a cache key.
        for index in 0..self.nodes.len() {
            if self.nodes[index].branch.is_none()
                || matches!(
                    self.nodes[index].kind,
                    RowKind::App | RowKind::OutsideMemory
                )
            {
                continue;
            }
            let total = if gpu.devices.is_empty() {
                // No GPU devices means no clients or observations. The unsupported
                // result is independent of the number of member PIDs.
                gpu.aggregate([])
            } else {
                let mut pids = HashSet::new();
                let mut pending = vec![index];
                while let Some(i) = pending.pop() {
                    if self.nodes[i].kind == RowKind::Process {
                        pids.insert(self.nodes[i].pid);
                    }
                    pending.extend_from_slice(&self.nodes[i].children);
                }
                gpu.aggregate(pids)
            };
            if let Some(branch) = &mut self.nodes[index].branch {
                branch.gpu = total;
            }
        }
    }

    fn matches_search(node: &Node, query: &str) -> bool {
        if query.is_empty() || node.kind == RowKind::SectionHeader {
            return true;
        }

        let entry_name = node.name.to_lowercase();
        if entry_name.contains(query) || (!entry_name.is_empty() && query.contains(&entry_name)) {
            return true;
        }
        if node.pid > 0 {
            let pid = node.pid.to_string();
            if pid.contains(query) || query.contains(&pid) {
                return true;
            }
        }

        levenshtein(&entry_name, query) <= 0.6
    }

    /// The largest user of a resource in a branch: the row with the highest usage of its own, not
    /// counting the rows below it. Returns the way to it, from `index` to the row; `None` when
    /// the column has no numbers or nothing is used.
    pub fn way_to_largest_user(&self, index: usize, column: Column) -> Option<Vec<usize>> {
        let mut largest: Option<(f64, usize)> = None;
        let mut parent = vec![None; self.nodes.len()];
        parent.get_mut(index)?.replace(index);
        let mut pending = vec![index];
        while let Some(current) = pending.pop() {
            let node = &self.nodes[current];
            // Navigate to a process, not an overlapping system-wide counter or aggregate.
            if node.kind == RowKind::Process
                && let Some(value) = column.value(node.shown_usage(!node.children.is_empty()))
                && value.is_finite()
                && value > 0.
                && largest.is_none_or(|(most, _)| value > most)
            {
                largest = Some((value, current));
            }
            for &child in node.children.iter().rev() {
                if let Some(slot) = parent.get_mut(child)
                    && slot.is_none()
                {
                    *slot = Some(current);
                    pending.push(child);
                }
            }
        }
        let (_, mut current) = largest?;
        let mut way = vec![current];
        while current != index {
            current = parent[current]?;
            way.push(current);
        }
        way.reverse();
        Some(way)
    }

    /// Sort sibling indices from this tree for a view that traverses collapsed nodes, too.
    pub fn sort_children(&self, children: &mut [usize], options: &ViewOptions) {
        let Some(column) = options.sort_column else {
            return;
        };
        let descending = match options.sort_order {
            SortOrder::Ascending => false,
            SortOrder::Descending => true,
            SortOrder::None => return,
        };

        children.sort_by(|&a, &b| {
            let (lhs, rhs) = (&self.nodes[a], &self.nodes[b]);
            if lhs.section == rhs.section
                && let (Some(l), Some(r)) = (column.value_known(lhs), column.value_known(rhs))
                && l != r
            {
                return r.cmp(&l); // Unknown stays last in either direction.
            }
            let ordering = lhs
                .section
                .cmp(&rhs.section)
                .then_with(|| column.compare(lhs, rhs))
                .then(lhs.pid.cmp(&rhs.pid));
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
    }

    /// Produces the rows to display, depth first.
    ///
    /// Without a search, children of collapsed rows are skipped. With a search, every node of the
    /// tree is tested and matches are shown (with their depth) regardless of expansion.
    pub fn flatten(&self, expanded: &HashSet<String>, options: &ViewOptions) -> Vec<VisibleRow> {
        let query = options.search.trim().to_lowercase();
        let mut out = Vec::with_capacity(self.nodes.len().min(4096));

        let mut roots = self.roots.clone();
        roots.sort_by_key(|&r| self.nodes[r].section);

        for root in roots {
            self.flatten_into(root, 0, expanded, options, &query, &mut out);
        }

        out
    }

    fn flatten_into(
        &self,
        index: usize,
        depth: u16,
        expanded: &HashSet<String>,
        options: &ViewOptions,
        query: &str,
        out: &mut Vec<VisibleRow>,
    ) {
        let node = &self.nodes[index];
        let searching = !query.is_empty();

        let passes_filter = node.kind == RowKind::SectionHeader
            || !options.service_filter.active()
            || node
                .service
                .as_ref()
                .is_some_and(|s| options.service_filter.matches(s));

        let is_expanded = node.kind == RowKind::SectionHeader
            && !expanded.contains(&format!("!{}", node.key))
            || expanded.contains(&node.key);

        if passes_filter && Self::matches_search(node, query) {
            out.push(VisibleRow {
                node: index,
                depth,
                has_children: !node.children.is_empty(),
                expanded: is_expanded || searching,
            });
        } else if !searching {
            return;
        }

        if !passes_filter {
            return;
        }

        if is_expanded || searching {
            let mut children = node.children.clone();
            self.sort_children(&mut children, options);
            for child in children {
                self.flatten_into(child, depth + 1, expanded, options, query, out);
            }
        }
    }
}

/// Expansion state keyed by [`Node::key`]. Section headers are expanded by default; collapsing
/// one stores a `!key` marker.
pub fn toggle_expanded(expanded: &mut HashSet<String>, node: &Node) {
    if node.kind == RowKind::SectionHeader {
        let marker = format!("!{}", node.key);
        if !expanded.remove(&marker) {
            expanded.insert(marker);
        }
    } else if !expanded.remove(&node.key) {
        expanded.insert(node.key.clone());
    }
}

/// Recognise the real systemd user-manager hierarchy, not arbitrary names containing user@.
fn below_user_manager(group_path: &str) -> bool {
    let mut names = group_path.trim_start_matches('/').split('/');
    if names.next() != Some("user.slice") {
        return false;
    }
    let Some(uid) = names.next().and_then(|part| {
        part.strip_prefix("user-")
            .and_then(|part| part.strip_suffix(".slice"))
            .filter(|uid| !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()))
    }) else {
        return false;
    };
    names.next().is_some_and(|part| {
        part.strip_prefix("user@")
            .and_then(|part| part.strip_suffix(".service"))
            == Some(uid)
    })
}

/// Key of the service row of a control group. `user_manager`: the group is below `user@UID.service`.
fn linked_service(
    readings: &Readings,
    group_path: &str,
    name: &str,
    user_manager: bool,
) -> Option<String> {
    let (prefix, services) = if user_manager {
        ("user", &readings.user_services)
    } else {
        ("system", &readings.system_services)
    };
    // A name alone is not an identity: delegated cgroups and other user managers can
    // use the same name. Require a live main process with observed group membership.
    let mut matches = services.values().filter(|service| {
        service.name == name
            && service.pid.is_some_and(|pid| {
                readings.running_processes.contains_key(&pid)
                    && readings.process_cgroups.get(&pid).is_some_and(|path| {
                        path.strip_prefix(group_path)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    })
            })
    });
    let service = matches.next()?;
    matches
        .next()
        .is_none()
        .then(|| service_key(prefix, service.id))
}

fn service_key(prefix: &str, id: u64) -> String {
    format!("{prefix}/s{id}")
}

/// Connected or traffic-carrying physical interfaces: the others repeat their traffic.
fn physical_connections(
    readings: &Readings,
) -> impl Iterator<Item = &mc_magpie::magpie_types::network::Connection> {
    use mc_magpie::magpie_types::network::{ConnectionKind as K, ConnectionState};
    readings.network_connections.values().filter(|c| {
        matches!(
            K::try_from(c.kind),
            Ok(K::Wired | K::Wireless | K::Wwan | K::Bluetooth | K::InfiniBand)
        ) && (c.state == ConnectionState::Connected as i32
            || c.tx_rate_bytes_ps != 0.
            || c.rx_rate_bytes_ps != 0.)
    })
}

fn machine_network_bytes_ps(readings: &Readings) -> f32 {
    physical_connections(readings)
        .map(|c| c.tx_rate_bytes_ps + c.rx_rate_bytes_ps)
        .sum()
}

/// The machine as the Performance tab measures it, not as a sum of processes.
fn machine_usage(readings: &Readings) -> ProcessUsageStats {
    let mem = &readings.mem_info;
    ProcessUsageStats {
        cpu_usage: readings.cpu.total_usage_percent,
        memory_usage: crate::memory::MemoryUsage::from_memory(mem).in_use,
        swap_usage: mem.swap_total.saturating_sub(mem.swap_free),
        disk_usage: readings
            .disks_info
            .iter()
            .map(|disk| disk.rx_speed_bytes_ps as f32 + disk.tx_speed_bytes_ps as f32)
            .sum(),
        network_usage: machine_network_bytes_ps(readings),
        ..Default::default()
    }
}

/// Totals shown under the column titles, as in the GTK `update_column_titles`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnTotals {
    pub cpu_percent: f32,
    pub memory_percent: f32,
    pub drive_percent: f32,
    pub swap_percent: f32,
    pub network_bytes_ps: f32,
    /// Send + receive rate of connected or traffic-carrying physical interfaces (bridges,
    /// Docker, VPN and virtual interfaces repeat traffic); available without per-process data
    pub system_network_bytes_ps: f32,
    /// At least one included link and finite, nonnegative rates from all of them.
    /// Link capacity is not needed to report measured byte rates.
    pub system_network_observed: bool,
    /// Summed link speed, only when every participating interface has a usable speed and rate
    pub system_network_capacity_bytes_ps: Option<f32>,
    pub gpu_percent: Option<f32>,
    pub gpu_memory_percent: Option<f32>,
    /// Used share of the memory on the GPUs, without the RAM they use
    pub gpu_dedicated_percent: Option<f32>,
}

impl ColumnTotals {
    pub fn from_readings(readings: &Readings, gpu: &GpuSnapshot) -> Self {
        let mem = &readings.mem_info;
        let mem_total = mem.mem_total.max(1);
        let memory_used = crate::memory::MemoryUsage::from_memory(mem).in_use;

        let drive_percent = readings
            .disks_info
            .iter()
            .filter(|disk| disk.capacity_bytes > 0)
            .map(|disk| disk.busy_percent)
            .fold(0., f32::max);

        let swap_percent = if mem.swap_total != 0 {
            (100. - (mem.swap_free as f64 * 100.) / (mem.swap_total as f64)) as f32
        } else {
            0.
        };

        let network_bytes_ps = readings
            .running_processes
            .values()
            .map(|p| p.usage_stats.network_usage.round())
            .sum();

        let mut physical = physical_connections(readings);
        let system_network_bytes_ps = machine_network_bytes_ps(readings);
        let mut observed = false;
        let system_network_observed = physical_connections(readings).all(|c| {
            observed = true;
            c.tx_rate_bytes_ps.is_finite()
                && c.rx_rate_bytes_ps.is_finite()
                && c.tx_rate_bytes_ps >= 0.
                && c.rx_rate_bytes_ps >= 0.
        }) && observed
            && system_network_bytes_ps.is_finite();
        let system_network_capacity_bytes_ps = physical
            .try_fold(0., |sum, c| {
                if !c.tx_rate_bytes_ps.is_finite()
                    || !c.rx_rate_bytes_ps.is_finite()
                    || c.tx_rate_bytes_ps < 0.
                    || c.rx_rate_bytes_ps < 0.
                {
                    return None;
                }
                c.max_speed_bytes_ps
                    .filter(|speed| *speed > 0)
                    .map(|speed| sum + speed as f32)
            })
            .filter(|sum| *sum > 0. && sum.is_finite() && system_network_bytes_ps.is_finite());

        let gpu_percent = gpu.usage.percent;
        let gpu_memory_percent = gpu
            .devices
            .values()
            .try_fold((0u64, 0u64), |(used, total), device| {
                let memory = &device.memory;
                Some((
                    used.checked_add(
                        memory
                            .dedicated_used_bytes?
                            .checked_add(memory.shared_used_bytes?)?,
                    )?,
                    total.checked_add(
                        memory
                            .dedicated_total_bytes?
                            .checked_add(memory.shared_total_bytes?)?,
                    )?,
                ))
            })
            .filter(|(_, total)| *total > 0)
            .map(|(used, total)| used as f64 * 100. / total as f64)
            .map(|value| value as f32);
        let gpu_dedicated_percent = gpu
            .total()
            .dedicated
            .zip(gpu.dedicated_capacity())
            .filter(|(_, total)| *total > 0)
            .map(|(used, total)| (used as f64 * 100. / total as f64) as f32);

        Self {
            cpu_percent: readings.cpu.total_usage_percent,
            memory_percent: memory_used as f32 * 100. / mem_total as f32,
            drive_percent,
            swap_percent,
            network_bytes_ps,
            system_network_bytes_ps,
            system_network_observed,
            system_network_capacity_bytes_ps,
            gpu_percent,
            gpu_memory_percent,
            gpu_dedicated_percent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_numeric_sort_keeps_unknown_last_in_both_directions() {
        let mut readings = mc_magpie::synthetic_readings(3, 6);
        for gpu in readings.gpus.values_mut() {
            let telemetry = gpu.telemetry.as_mut().unwrap();
            telemetry.observations.retain(|p| p.pid != 100);
            telemetry
                .clients
                .retain(|c| c.owners.iter().all(|p| p.pid != 100));
        }
        let gpu =
            GpuSnapshot::from_readings(&readings, &mut crate::gpu::GpuIndices::default(), 1000);
        let mut tree = Tree::apps(&readings);
        tree.apply_gpu(&readings, &gpu);
        let header = tree.find_by_key("processes/hlocal/p1").unwrap();
        for column in [Column::Gpu, Column::GpuDedicatedMemory] {
            for sort_order in [SortOrder::Ascending, SortOrder::Descending] {
                let mut rows = tree.nodes[header].children.clone();
                tree.sort_children(
                    &mut rows,
                    &ViewOptions {
                        sort_column: Some(column),
                        sort_order,
                        ..Default::default()
                    },
                );
                assert_eq!(tree.nodes[*rows.last().unwrap()].pid, 100);
                let values: Vec<_> = rows
                    .iter()
                    .filter_map(|&r| column.sort_value(&tree.nodes[r]))
                    .collect();
                assert!(
                    values
                        .windows(2)
                        .all(|pair| if sort_order == SortOrder::Ascending {
                            pair[0] <= pair[1]
                        } else {
                            pair[0] >= pair[1]
                        })
                );
            }
        }
    }

    #[test]
    fn system_disk_rate_does_not_overflow_integer_intermediate() {
        let mut r = Readings::new();
        r.disks_info.push(Default::default());
        r.disks_info[0].rx_speed_bytes_ps = u64::MAX;
        r.disks_info[0].tx_speed_bytes_ps = u64::MAX;
        let rate = machine_usage(&r).disk_usage;
        assert!(rate.is_finite());
        assert_eq!(rate, (u64::MAX as f32) * 2.0);
    }

    #[test]
    fn system_does_not_inflate_process_ram_or_deduce_an_additive_partition() {
        const G: u64 = 1 << 30;
        let mut r = readings();
        for p in r.running_processes.values_mut() {
            p.usage_stats.memory_usage = 0;
        }
        // Two processes may map the same pages and two PIDs can share one DRM client.
        // Neither the process estimate nor the DRM allocation is a partition of
        // MemTotal-MemAvailable.
        for pid in [10, 11] {
            r.running_processes
                .get_mut(&pid)
                .unwrap()
                .usage_stats
                .memory_usage = 3 * G;
        }
        r.mem_info.mem_total = 32 * G;
        r.mem_info.mem_available = 28 * G;
        r.outside_memory = Some(mc_magpie::OutsideMemory {
            gpu: Some(2 * G),
            gpu_pool: Some(G),
            ..Default::default()
        });
        let mut gpu = GpuSnapshot::default();
        for pid in [10, 11] {
            gpu.processes.insert(
                pid,
                GpuStats {
                    shared: Some(2 * G),
                    memory_is_resident: false,
                    ..Default::default()
                },
            );
        }
        let mut t = Tree::apps(&r);
        t.add_system(&r, &gpu);
        let value = |key| {
            t.nodes[t.find_by_key(key).unwrap()]
                .branch_usage()
                .stats
                .memory_usage
        };
        assert_eq!(value("outside/hlocal"), 4 * G);
        assert_eq!(value("outside/hlocal/all"), 6 * G);
        assert_eq!(value("outside/hlocal/gpu"), 2 * G);
        assert_eq!(value("outside/hlocal/gpu-pool"), G);
        assert!(t.find_by_key("outside/hlocal/other").is_none());
        for node in &t.nodes {
            if node.kind == RowKind::Process && [10, 11].contains(&node.pid) {
                assert_eq!(node.own.stats.memory_usage, 3 * G);
            }
        }
    }

    #[test]
    fn no_unknown_gpu_attribution_is_invented_when_kernel_counter_is_absent() {
        const G: u64 = 1 << 30;
        let mut r = readings();
        r.mem_info.mem_total = 32 * G;
        r.mem_info.mem_available = 8 * G;
        r.outside_memory = Some(Default::default());
        let mut gpu = GpuSnapshot::default();
        gpu.devices.insert("test".into(), Default::default());
        let mut t = Tree::apps(&r);
        t.add_system(&r, &gpu);
        assert!(t.find_by_key("outside/hlocal/gpu").is_none());
        assert!(t.find_by_key("outside/hlocal/other").is_none());
    }

    #[test]
    fn system_keeps_independent_memory_counters_and_measured_machine_totals() {
        const G: u64 = 1 << 30;
        let mut r = readings();
        for process in r.running_processes.values_mut() {
            process.usage_stats.memory_usage = 0;
            process.usage_stats.swap_usage = 0;
        }
        let pid = *r.running_processes.keys().min().unwrap();
        let process = &mut r.running_processes.get_mut(&pid).unwrap().usage_stats;
        process.memory_usage = G;
        process.swap_usage = 2 * G;
        r.mem_info = Default::default();
        r.mem_info.mem_total = 32 * G;
        r.mem_info.mem_available = 11 * G;
        r.mem_info.swap_total = 9 * G;
        r.mem_info.swap_free = 4 * G;
        r.mem_info.page_tables = G;
        r.mem_info.sec_page_tables = G;
        r.mem_info.s_unreclaim = G;
        // Reclaimable slab is not mistakenly included.
        r.mem_info.s_reclaimable = 5 * G;
        r.cpu.total_usage_percent = 15.;
        let gpu = GpuSnapshot::default();
        let mut missing = Tree::apps(&r);
        missing.add_system(&r, &gpu);
        assert!(missing.find_by_key("outside/hlocal").is_none());

        r.outside_memory = Some(mc_magpie::OutsideMemory {
            gpu: Some(10 * G),
            gpu_pool: Some(3 * G),
            zram: Some(2 * G),
        });
        let mut tree = Tree::apps(&r);
        tree.add_system(&r, &gpu);
        tree.apply_gpu(&r, &gpu);
        let node = |suffix| {
            &tree.nodes[tree
                .find_by_key(&format!("outside/hlocal{suffix}"))
                .unwrap()]
        };
        let root = node("");
        let machine = root.shown_usage(false).stats;
        assert_eq!(
            machine.memory_usage,
            crate::memory::MemoryUsage::from_memory(&r.mem_info).in_use
        );
        assert_eq!(machine.memory_usage, 21 * G);
        assert_eq!(machine.swap_usage, 5 * G);
        assert_eq!(machine.cpu_usage, r.cpu.total_usage_percent);
        // The actual machine total remains visible while expanded.
        assert_eq!(root.shown_usage(true).stats, machine);
        for (suffix, bytes) in [
            ("/all", G),
            ("/slab", G),
            ("/page-tables", 2 * G),
            ("/zram", 2 * G),
            ("/gpu-pool", 3 * G),
            ("/gpu", 10 * G),
        ] {
            assert_eq!(
                node(suffix).branch_usage().stats.memory_usage,
                bytes,
                "{suffix}"
            );
        }
        assert_eq!(node("/all").branch_usage().stats.swap_usage, 2 * G);
        let kernel = node("/page-tables");
        assert!(kernel.memory_only);
        assert!(tree.find_by_key("outside/hlocal/other").is_none());
    }

    #[test]
    fn optional_system_memory_distinguishes_measured_zero_from_absence() {
        let mut r = Readings::new();
        // Non-optional legacy fields cannot distinguish absent from measured zero.
        r.outside_memory = Some(mc_magpie::OutsideMemory {
            gpu: Some(0),
            gpu_pool: None,
            zram: Some(0),
        });
        let mut tree = Tree::apps(&r);
        tree.add_system(&r, &GpuSnapshot::default());
        for key in ["outside/hlocal/gpu", "outside/hlocal/zram"] {
            let node = &tree.nodes[tree.find_by_key(key).expect(key)];
            assert_eq!(node.branch_usage().stats.memory_usage, 0);
            assert!(node.memory_only);
        }
        for key in [
            "outside/hlocal/gpu-pool",
            "outside/hlocal/slab",
            "outside/hlocal/page-tables",
        ] {
            assert!(tree.find_by_key(key).is_none());
        }
    }

    #[test]
    fn memory_only_rows_sort_unknown_after_measured_non_memory_values() {
        let mut r = readings();
        r.outside_memory = Some(mc_magpie::OutsideMemory {
            gpu: Some(0),
            gpu_pool: Some(10),
            zram: None,
        });
        let mut tree = Tree::apps(&r);
        tree.add_system(&r, &GpuSnapshot::default());
        let root = tree.find_by_key("outside/hlocal").unwrap();
        let all = tree.find_by_key("outside/hlocal/all").unwrap();
        let gpu = tree.find_by_key("outside/hlocal/gpu").unwrap();
        assert_eq!(Column::Memory.sort_value(&tree.nodes[gpu]), Some(0.));
        for column in [Column::Cpu, Column::Swap, Column::Drive, Column::Network] {
            assert_eq!(column.sort_value(&tree.nodes[gpu]), None);
            for sort_order in [SortOrder::Ascending, SortOrder::Descending] {
                let mut children = tree.nodes[root].children.clone();
                tree.sort_children(
                    &mut children,
                    &ViewOptions {
                        sort_column: Some(column),
                        sort_order,
                        ..Default::default()
                    },
                );
                assert_eq!(children[0], all, "{column:?} {sort_order:?}");
            }
        }
    }

    #[test]
    fn system_omits_overflowing_aggregate_instead_of_fabricating_bytes() {
        let mut r = Readings::new();
        r.outside_memory = Some(Default::default());
        for pid in [10, 11] {
            let mut p = process(pid, 0, "test", &[], 0.);
            p.usage_stats.memory_usage = u64::MAX;
            r.running_processes.insert(pid, p);
        }
        r.mem_info.page_tables = u64::MAX;
        r.mem_info.sec_page_tables = 1;
        let mut t = Tree::apps(&r);
        t.add_system(&r, &GpuSnapshot::default());
        assert!(t.find_by_key("outside/hlocal").is_some());
        assert!(t.find_by_key("outside/hlocal/all").is_none());
        assert!(t.find_by_key("outside/hlocal/page-tables").is_none());
    }

    fn process(pid: u32, parent: u32, name: &str, children: &[u32], cpu: f32) -> Process {
        Process {
            name: name.into(),
            cmd: vec![format!("/usr/bin/{name}"), "--flag".into()],
            exe: format!("/usr/bin/{name}"),
            pid,
            parent,
            children: children.to_vec(),
            usage_stats: ProcessUsageStats {
                cpu_usage: cpu,
                memory_usage: pid as u64 * 1000,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn readings() -> Readings {
        let mut r = Readings::new();
        for p in [
            process(1, 0, "systemd", &[10, 20, 30], 0.),
            process(10, 1, "firefox", &[11, 12], 5.),
            process(11, 10, "firefox-child", &[], 2.),
            process(12, 10, "firefox-gpu", &[], 3.),
            process(20, 1, "bash", &[21], 1.),
            process(21, 20, "top", &[], 7.),
            process(30, 1, "sshd", &[], 0.),
        ] {
            r.running_processes.insert(p.pid, p);
        }
        r.running_apps.insert(
            "org.mozilla.firefox".into(),
            App {
                id: "org.mozilla.firefox".into(),
                name: "Firefox".into(),
                command: "firefox".into(),
                pids: vec![10, 11, 12],
            },
        );
        r
    }

    #[test]
    fn primary_processes_skip_children_inside_the_app() {
        let r = readings();
        let app = &r.running_apps["org.mozilla.firefox"];
        assert_eq!(primary_processes(app, &r.running_processes), vec![10]);
    }

    #[test]
    fn gpu_process_rows_reuse_snapshot_but_groups_still_deduplicate_clients() {
        use crate::gpu::GpuIndices;
        use mc_magpie::magpie_types::gpus::{ProcessIdentity, TelemetryState};

        let fields = |stats: &GpuStats| {
            (
                stats.usage.percent.map(f32::to_bits),
                stats.usage.engine.clone(),
                stats.usage.state,
                stats.dedicated,
                stats.shared,
                stats.memory,
                stats.dedicated_state,
                stats.shared_state,
                stats.memory_state,
                stats.memory_is_resident,
            )
        };
        let mut r = mc_magpie::synthetic_readings(0, 8);
        let mut pids: Vec<_> = r.running_processes.keys().copied().collect();
        pids.sort_unstable();
        let (parent, child) = (pids[0], pids[1]);
        for process in r.running_processes.values_mut() {
            process.children.clear();
        }
        // Repeated descendants and overlapping app memberships are intentional.
        r.running_processes.get_mut(&parent).unwrap().children = vec![child, child];
        for gpu in r.gpus.values_mut() {
            let telemetry = gpu.telemetry.as_mut().unwrap();
            let mut shared = telemetry.clients[0].clone();
            shared.owners = [parent, child]
                .map(|pid| ProcessIdentity {
                    pid,
                    start_time_ticks: r.running_processes[&pid].start_time_ticks.unwrap(),
                })
                .to_vec();
            shared.dedicated_memory_bytes = Some(1024);
            shared.shared_memory_bytes = Some(2048);
            shared.allocated_memory_bytes = Some(3072);
            telemetry.clients = vec![shared];
        }
        let mut gpu = GpuSnapshot::from_readings(&r, &mut GpuIndices::default(), 1000);
        let own = gpu.aggregate([parent]);
        let group = gpu.aggregate([parent, child]);
        assert!(group.memory.is_some());
        assert_eq!(group.memory, own.memory); // Shared clients, not SUM(per-PID).
        // A distinguishable cached record proves reuse, not recomputation.
        let cached = gpu.processes.get_mut(&parent).unwrap();
        cached.usage.percent = Some(12.);
        cached.usage.engine = None;
        cached.usage.state = TelemetryState::Partial;
        cached.dedicated = Some(4242);
        cached.shared = Some(777);
        cached.memory = Some(888);
        cached.dedicated_state = TelemetryState::Partial;
        cached.shared_state = TelemetryState::Unknown;
        cached.memory_state = TelemetryState::Warmup;
        cached.memory_is_resident = false;

        let mut tree = Tree::default();
        let mut header = Node::new("header".into(), RowKind::SectionHeader, 0, String::new());
        header.own.gpu = cached.clone();
        tree.push(header);
        let mut process = Node::new("process".into(), RowKind::Process, 0, String::new());
        process.pid = parent;
        tree.push(process);
        let mut app = Node::new("app".into(), RowKind::App, 0, String::new());
        app.app_pids = vec![parent, child, parent];
        app.branch = Some(Box::default());
        tree.push(app);
        let mut service = Node::new("service".into(), RowKind::Service, 0, String::new());
        service.pid = parent;
        tree.push(service);
        tree.apply_gpu(&r, &gpu);
        assert_eq!(
            fields(&tree.nodes[0].own.gpu),
            fields(&gpu.processes[&parent])
        );
        assert_eq!(
            fields(&tree.nodes[1].own.gpu),
            fields(&gpu.processes[&parent])
        );
        assert_eq!(fields(&tree.nodes[2].branch_usage().gpu), fields(&group));
        assert_eq!(fields(&tree.nodes[3].own.gpu), fields(&group));

        let process_tree = {
            let mut tree = Tree::default();
            tree.add_process(
                &r.running_processes,
                parent,
                "processes",
                1,
                &RowIcon::Default,
                &HashMap::new(),
                0,
                &mut HashSet::new(),
            );
            tree.apply_gpu(&r, &gpu);
            tree
        };
        let row = &process_tree.nodes[0];
        assert_eq!(fields(&row.shown_usage(false).gpu), fields(&group));
        assert_eq!(
            fields(&row.shown_usage(true).gpu),
            fields(&gpu.processes[&parent])
        );

        gpu.processes.remove(&parent);
        tree.apply_gpu(&r, &gpu);
        assert_eq!(fields(&tree.nodes[1].own.gpu), fields(&own));
        assert_eq!(fields(&tree.nodes[2].branch_usage().gpu), fields(&group));
        assert_eq!(fields(&tree.nodes[3].own.gpu), fields(&group));
        tree.apply_gpu(&Readings::new(), &GpuSnapshot::default());
        assert_eq!(
            tree.nodes[1].own.gpu.usage.state,
            TelemetryState::Unsupported
        );
        assert_eq!(tree.nodes[1].own.gpu.memory, None);
    }

    #[test]
    fn apps_tree_lists_apps_and_the_process_root() {
        let tree = Tree::apps(&readings());
        // Without control group data there is no such section
        assert_eq!(tree.roots.len(), 2);
        let procs = &tree.nodes[tree.roots[1]];
        assert_eq!(procs.key, "processes");
        assert_eq!(procs.children.len(), 1);
        let init = &tree.nodes[procs.children[0]];
        assert_eq!((init.pid, init.children.len()), (1, 3));

        let apps = &tree.nodes[tree.roots[0]];
        assert_eq!(apps.key, "apps");
        assert_eq!(apps.children.len(), 1);
        let firefox = &tree.nodes[apps.children[0]];
        assert_eq!(firefox.kind, RowKind::App);
        // merged usage of the primary process 10 (5 + 2 + 3)
        assert_eq!(firefox.shown_usage(false).stats.cpu_usage, 10.);
        assert_eq!(firefox.shown_usage(true).stats.cpu_usage, 0.);
        assert_eq!(firefox.children.len(), 1);
    }

    #[test]
    fn brave_split_scope_app_membership_restores_resource_totals_and_actions() {
        use crate::gpu::GpuIndices;
        use mc_magpie::magpie_types::gpus::{
            ClientTelemetry, EngineKind, EngineTelemetry, Gpu, GpuTelemetry, ProcessIdentity,
            ProcessObservation, TelemetryState,
        };

        let mut r = Readings::new();
        // The Chromium-named scope has the real browser and its children; the known
        // brave-browser service has only the two independent crash handlers.
        for mut p in [
            process(1, 0, "systemd", &[10, 11, 20, 30], 0.),
            process(10, 1, "chrome_crashpad_handler", &[], 0.25),
            process(11, 1, "chrome_crashpad_handler", &[], 0.75),
            process(20, 1, "brave", &[21, 22], 4.),
            process(21, 20, "brave-renderer", &[], 6.),
            process(22, 20, "brave-gpu", &[], 9.),
            process(30, 1, "terminal", &[], 2.),
        ] {
            p.start_time_ticks = Some(100 + u64::from(p.pid));
            p.usage_stats.disk_usage = p.usage_stats.cpu_usage * 10.;
            p.usage_stats.network_usage = p.usage_stats.cpu_usage * 100.;
            let path = match p.pid {
                10 | 11 => {
                    "/user.slice/user-1000.slice/user@1000.service/app.slice/app-brave\\x2dbrowser@fixture.service"
                }
                20..=22 => {
                    "/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.chromium.Chromium.slice/app-org.chromium.Chromium-20.scope"
                }
                _ => "/init.scope",
            };
            r.process_cgroups.insert(p.pid, path.into());
            r.running_processes.insert(p.pid, p);
        }
        let app_id = "brave-browser";
        r.running_apps.insert(
            app_id.into(),
            App {
                id: app_id.into(),
                name: "Brave".into(),
                command: "/usr/bin/brave".into(),
                pids: vec![10, 11],
            },
        );
        let engine = EngineTelemetry {
            id: "render".into(),
            name: "3D".into(),
            kind: EngineKind::Render as i32,
            usage_percent: Some(25.),
            state: TelemetryState::Available as i32,
            client_derived: Some(true),
        };
        r.gpus.insert(
            "fixture-gpu".into(),
            Gpu {
                id: "fixture-gpu".into(),
                telemetry: Some(GpuTelemetry {
                    epoch: 1,
                    sequence: 1,
                    state: TelemetryState::Available as i32,
                    engines: vec![engine.clone()],
                    clients: vec![ClientTelemetry {
                        id: "browser-shared-client".into(),
                        owners: [21, 22]
                            .into_iter()
                            .map(|pid| ProcessIdentity {
                                pid,
                                start_time_ticks: 100 + u64::from(pid),
                            })
                            .collect(),
                        engines: vec![engine],
                        overall_usage_percent: Some(25.),
                        dedicated_memory_bytes: Some(1024),
                        shared_memory_bytes: Some(2048),
                        allocated_memory_bytes: Some(3072),
                        memory_is_resident: Some(true),
                        usage_state: TelemetryState::Available as i32,
                        memory_state: TelemetryState::Available as i32,
                    }],
                    observations: r
                        .running_processes
                        .values()
                        .map(|p| ProcessObservation {
                            pid: p.pid,
                            start_time_ticks: p.start_time_ticks,
                            state: TelemetryState::Available as i32,
                        })
                        .collect(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );

        let gpu = GpuSnapshot::from_readings(&r, &mut GpuIndices::default(), 1000);
        let app_key = "apps/hlocal/abrave-browser";
        let members = |tree: &Tree| {
            let prefix = format!("{app_key}/");
            let mut pids: Vec<_> = tree
                .nodes
                .iter()
                .filter(|n| n.kind == RowKind::Process && n.key.starts_with(&prefix))
                .map(|n| n.pid)
                .collect();
            pids.sort_unstable();
            pids
        };

        let mut before = Tree::apps(&r);
        before.apply_gpu(&r, &gpu);
        let row = &before.nodes[before.find_by_key(app_key).unwrap()];
        assert_eq!(members(&before), [10, 11]);
        assert_eq!(row.shown_usage(false).stats.cpu_usage, 1.);
        assert_eq!(row.shown_usage(false).stats.memory_usage, 21_000);
        assert_eq!(row.shown_usage(false).gpu.usage.percent, Some(0.));
        assert_eq!(row.app_action_pids, [10, 11]);

        // This is the intended daemon result: only the browser root is newly
        // attributed; workers are discovered through the existing child links.
        r.running_apps.get_mut(app_id).unwrap().pids.push(20);
        let mut after = Tree::apps(&r);
        after.apply_gpu(&r, &gpu);
        let row = &after.nodes[after.find_by_key(app_key).unwrap()];
        assert_eq!(members(&after), [10, 11, 20, 21, 22]);
        assert_eq!(row.shown_usage(false).stats.cpu_usage, 20.);
        assert_eq!(row.shown_usage(false).stats.memory_usage, 84_000);
        assert_eq!(row.shown_usage(false).stats.disk_usage, 200.);
        assert_eq!(row.shown_usage(false).stats.network_usage, 2000.);
        assert_eq!(row.shown_usage(false).gpu.usage.percent, Some(25.));
        // Renderer and GPU worker share one DRM client; account it only once.
        assert_eq!(row.shown_usage(false).gpu.memory, Some(3072));
        assert_eq!(row.shown_usage(true).stats.cpu_usage, 0.);
        assert_eq!(row.app_action_pids, [10, 11, 20]);
        assert_eq!(
            row.children
                .iter()
                .map(|&i| after.nodes[i].pid)
                .collect::<Vec<_>>(),
            [10, 11, 20]
        );
        // Apps attribution must never rewrite the two complete machine-wide trees.
        for section in ["processes/hlocal/", "cgroups/hlocal/"] {
            let pids = |tree: &Tree| {
                let mut pids: Vec<_> = tree
                    .nodes
                    .iter()
                    .filter(|n| n.kind == RowKind::Process && n.key.starts_with(section))
                    .map(|n| n.pid)
                    .collect();
                pids.sort_unstable();
                pids
            };
            assert_eq!(pids(&before), [1, 10, 11, 20, 21, 22, 30]);
            assert_eq!(pids(&after), pids(&before));
        }

        // Apps have intentional parent/child overlap (a terminal may launch a
        // separately attributed browser), but members must not be duplicated
        // within one row and a terminal action must not acquire browser workers.
        r.running_processes.get_mut(&1).unwrap().children = vec![10, 11, 30];
        r.running_processes.get_mut(&20).unwrap().parent = 30;
        r.running_processes.get_mut(&30).unwrap().children = vec![20];
        r.running_apps.insert(
            "terminal".into(),
            App {
                id: "terminal".into(),
                name: "Terminal".into(),
                command: "/usr/bin/terminal".into(),
                pids: vec![30],
            },
        );
        let overlap = Tree::apps(&r);
        let terminal = &overlap.nodes[overlap.find_by_key("apps/hlocal/aterminal").unwrap()];
        assert_eq!(terminal.shown_usage(false).stats.cpu_usage, 21.);
        assert_eq!(terminal.app_action_pids, [30]);
        assert_eq!(members(&overlap), [10, 11, 20, 21, 22]);
        let brave = &overlap.nodes[overlap.find_by_key(app_key).unwrap()];
        assert_eq!(brave.shown_usage(false).stats.cpu_usage, 20.);
        assert_eq!(brave.app_action_pids, [10, 11, 20]);
    }

    #[test]
    fn cgroup_tree_shows_nested_totals_and_nothing_when_expanded() {
        let mut r = readings();
        for (pid, path) in [
            (1, "/init.scope"),
            (10, "/user.slice/app-firefox.scope"),
            (11, "/user.slice/app-firefox.scope/sub"),
            (12, "/user.slice/app-firefox.scope"),
            (20, "/user.slice/podman.scope"),
            (21, "/user.slice/podman.scope"),
            (30, "/"),
            (99, "/gone.scope"), // exited between the two reads
        ] {
            r.process_cgroups.insert(pid, path.into());
        }
        r.host.name = "workstation".into();
        let mut tree = Tree::apps(&r);
        let sections: Vec<_> = tree.roots.iter().map(|&r| &tree.nodes[r].key).collect();
        assert_eq!(sections, ["apps", "cgroups", "processes"]);
        let root = tree.find_by_key("cgroups/hlocal").unwrap();
        assert_eq!(tree.nodes[root].name, "workstation");
        let cpu = |key: &str, expanded: bool| {
            let node = &tree.nodes[tree.find_by_key(key).unwrap()];
            node.shown_usage(expanded).stats.cpu_usage
        };
        assert_eq!(cpu("cgroups/hlocal", false), 18.);
        assert_eq!(cpu("cgroups/hlocal", true), 0.);
        assert_eq!(
            cpu("cgroups/hlocal/cuser.slice/capp-firefox.scope", false),
            10.
        );
        assert_eq!(
            cpu("cgroups/hlocal/cuser.slice/capp-firefox.scope/csub", false),
            2.
        );
        // Processes are flat in their group: 10 is the parent of 12
        assert_eq!(
            cpu("cgroups/hlocal/cuser.slice/capp-firefox.scope/p10", false),
            5.
        );
        assert!(tree.find_by_key("cgroups/hlocal/p30").is_some());
        assert!(tree.find_by_key("cgroups/hlocal/cgone.scope").is_none());

        // Fully expanded, the section adds up to the plain process list
        let all: HashSet<String> = tree.nodes.iter().map(|n| n.key.clone()).collect();
        let shown: f32 = tree
            .flatten(&all, &ViewOptions::default())
            .iter()
            .filter(|row| tree.nodes[row.node].key.starts_with("cgroups/"))
            .map(|row| {
                let usage = tree.nodes[row.node].shown_usage(row.expanded);
                usage.stats.cpu_usage
            })
            .sum();
        assert_eq!(shown, 18.);

        // Without GPU data an expanded group is unknown, not zero
        tree.apply_gpu(&r, &GpuSnapshot::default());
        let root = &tree.nodes[tree.find_by_key("cgroups/hlocal").unwrap()];
        assert_eq!(root.shown_usage(true).gpu.usage.percent, None);
    }

    #[test]
    fn gpu_memory_of_the_system_is_observed_independently_and_roots_are_computers() {
        let mut readings = mc_magpie::synthetic_readings(0, 100);
        readings.outside_memory = Some(mc_magpie::OutsideMemory {
            gpu_pool: Some(1),
            ..Default::default()
        });
        let mut gpu =
            GpuSnapshot::from_readings(&readings, &mut crate::gpu::GpuIndices::default(), 1000);
        // The synthetic processes own more than the synthetic devices report
        for device in gpu.devices.values_mut() {
            *device.memory.dedicated_used_bytes.as_mut().unwrap() += 4 << 30;
        }
        let mut tree = Tree::apps(&readings);
        tree.add_system(&readings, &gpu);
        let dedicated = |id: &str| {
            let index = tree.find_by_key(&format!("outside/hlocal{id}")).unwrap();
            tree.nodes[index].shown_usage(false).gpu.dedicated
        };
        assert!(tree.find_by_key("outside/hlocal/other").is_none());
        let total = dedicated("").expect("synthetic GPUs report their memory");
        assert_eq!(Some(total), gpu.total().dedicated);
        let computers: Vec<&str> = tree
            .nodes
            .iter()
            .filter(|node| node.icon == RowIcon::Computer)
            .map(|node| node.key.as_str())
            .collect();
        for root in ["outside/hlocal", "cgroups/hlocal", "processes/hlocal/p1"] {
            assert!(computers.contains(&root), "{root}");
        }
        assert_eq!(computers.len(), 3);
        let pool = tree.find_by_key("outside/hlocal/gpu-pool").unwrap();
        assert_eq!(tree.nodes[pool].icon, RowIcon::Kernel);
        assert_eq!(
            dedicated("/all"),
            gpu.aggregate(readings.running_processes.keys().copied())
                .dedicated
        );
    }

    #[test]
    fn the_largest_user_is_found_by_its_own_usage() {
        let mut readings = readings();
        for process in readings.running_processes.values_mut() {
            process.usage_stats = Default::default();
            process.usage_stats.memory_usage = 10;
        }
        let mut pids: Vec<u32> = readings.running_processes.keys().copied().collect();
        pids.sort_unstable();
        let (heavy, busy) = (pids[pids.len() - 1], pids[1]);
        let processes = &mut readings.running_processes;
        processes.get_mut(&heavy).unwrap().usage_stats.memory_usage = 25;
        processes.get_mut(&busy).unwrap().usage_stats.cpu_usage = 3.;
        let tree = Tree::apps(&readings);
        for root in ["processes", "cgroups"] {
            let Some(section) = tree.find_by_key(root) else {
                continue;
            };
            let find = |column| {
                let way = tree.way_to_largest_user(section, column)?;
                assert_eq!(way[0], section);
                for pair in way.windows(2) {
                    assert!(tree.nodes[pair[0]].children.contains(&pair[1]));
                }
                Some(tree.nodes[*way.last().unwrap()].pid)
            };
            assert_eq!(find(Column::Memory), Some(heavy));
            assert_eq!(find(Column::Cpu), Some(busy));
            assert_eq!(find(Column::Swap), None, "nobody uses it");
            assert_eq!(find(Column::Name), None);
        }
    }

    #[test]
    fn groups_and_processes_are_linked_to_their_service() {
        let mut readings = readings();
        let mut pids: Vec<u32> = readings.running_processes.keys().copied().collect();
        pids.sort_unstable();
        let manager = "/user.slice/user-1000.slice/user@1000.service";
        let paths = [
            "/system.slice/sshd.service".to_owned(),
            format!("{manager}/session.slice/shell.service/inner"),
            format!("{manager}/app.slice/app.scope"),
            manager.to_owned(),
        ];
        for (pid, path) in pids.iter().zip(&paths) {
            readings.process_cgroups.insert(*pid, path.clone());
        }
        let service = |id: u64, name: &str, pid: Option<u32>| Service {
            id,
            name: name.into(),
            pid,
            ..Default::default()
        };
        readings.system_services = [
            (1, service(1, "sshd.service", Some(pids[0]))),
            (2, service(2, "shell.service", None)),
            (3, service(3, "user@1000.service", Some(pids[3]))),
        ]
        .into();
        readings.user_services = [(1, service(1, "shell.service", Some(pids[1])))].into();
        let link = |readings: &Readings, key: &str| {
            let tree = Tree::apps(readings);
            let index = tree.find_by_key(&format!("cgroups/hlocal{key}")).unwrap();
            tree.nodes[index].linked_service.clone()
        };
        let sshd = "/csystem.slice/csshd.service";
        let user = "/cuser.slice/cuser-1000.slice/cuser@1000.service";
        let shell = format!("{user}/csession.slice/cshell.service");
        for (key, service) in [
            ("/csystem.slice".to_owned(), None),
            (sshd.to_owned(), Some("system/s1")),
            (format!("{sshd}/p{}", pids[0]), Some("system/s1")),
            (user.to_owned(), Some("system/s3")),
            (format!("{user}/csession.slice"), None),
            (shell.clone(), Some("user/s1")),
            (format!("{shell}/cinner/p{}", pids[1]), Some("user/s1")),
            (format!("{user}/capp.slice/capp.scope"), None),
        ] {
            assert_eq!(link(&readings, &key).as_deref(), service, "{key}");
        }
        // Every row of a process knows its service, in the other sections too
        let tree = Tree::apps(&readings);
        for (pid, service) in [(pids[0], Some("system/s1")), (pids[2], None)] {
            let rows = tree
                .nodes
                .iter()
                .filter(|n| n.pid == pid && n.kind == RowKind::Process);
            let mut sections = HashSet::new();
            for node in rows {
                sections.insert(node.section);
                assert_eq!(node.linked_service.as_deref(), service);
                // The root of all processes has the icon of the machine
                if node.icon != RowIcon::Computer {
                    assert_eq!(node.icon == RowIcon::ServiceProcess, service.is_some());
                }
            }
            assert!(sections.is_superset(&[CGROUPS_SECTION, PROCESSES_SECTION].into()));
        }
        // The same service of another user is not the one in the list
        readings
            .process_cgroups
            .insert(pids[2], format!("{manager}/session.slice/shell.service"));
        readings
            .process_cgroups
            .insert(pids[1], "/user.slice/other".into());
        assert_eq!(link(&readings, &shell), None);
    }

    #[test]
    fn read_only_system_counter_has_no_pid_zero_search_match() {
        let node = Node::outside_memory("system/hlocal/slab".into(), "Slab".into(), 4096);
        assert!(!Tree::matches_search(&node, "100"));
        assert!(!Tree::matches_search(&node, "0"));
        assert!(Tree::matches_search(&node, "slab"));
    }

    #[test]
    fn only_actual_user_manager_groups_use_the_user_service_list() {
        for valid in [
            "/user.slice/user-1000.slice/user@1000.service",
            "/user.slice/user-1000.slice/user@1000.service/session.slice",
        ] {
            assert!(below_user_manager(valid), "{valid}");
        }
        for unrelated in [
            "/system.slice/user@proxied.service",
            "/user.slice/user-1000.slice/user@2000.service/session.slice",
            "/user.slice/user-abc.slice/user@abc.service",
            "/other/user.slice/user-1000.slice/user@1000.service",
        ] {
            assert!(!below_user_manager(unrelated), "{unrelated}");
        }
    }

    #[test]
    fn service_link_requires_a_matching_observed_main_pid() {
        let mut r = readings();
        let path = "/user.slice/user-2000.slice/user@2000.service/session.slice/shell.service";
        r.process_cgroups.insert(10, path.into());
        // The user unit belongs to another manager or has no observed main PID.
        let service = |pid| Service {
            id: 1,
            name: "shell.service".into(),
            pid,
            ..Default::default()
        };
        r.user_services = [(1, service(None))].into();
        assert_eq!(linked_service(&r, path, "shell.service", true), None);
        r.user_services = [(1, service(Some(11)))].into();
        // PID 11 is not mapped in this snapshot: insufficient evidence.
        r.process_cgroups.remove(&11);
        assert_eq!(linked_service(&r, path, "shell.service", true), None);
        r.process_cgroups
            .insert(11, "/unrelated/shell.service".into());
        assert_eq!(linked_service(&r, path, "shell.service", true), None);
        r.process_cgroups.insert(11, format!("{path}/inner"));
        assert_eq!(
            linked_service(&r, path, "shell.service", true).as_deref(),
            Some("user/s1")
        );
    }

    #[test]
    fn rows_of_another_host_have_other_keys() {
        let mut r = readings();
        r.process_cgroups.insert(10, "/a.slice".into());
        let keys = |r: &Readings| -> HashSet<String> {
            let tree = Tree::apps(r);
            let nodes = tree.nodes.iter();
            nodes
                .map(|n| n.key.clone())
                .filter(|key| key.contains('/')) // not the section headers
                .collect()
        };
        let local = keys(&r);
        r.host.id = "other".into();
        let other = keys(&r);
        assert_eq!(local.len(), other.len());
        assert!(local.is_disjoint(&other));
    }

    #[test]
    fn groups_and_processes_in_a_group_sort_together() {
        let mut r = readings();
        for (pid, path) in [(10, "/a.slice"), (21, "/"), (11, "/b.slice"), (30, "/")] {
            r.process_cgroups.insert(pid, path.into());
        }
        let tree = Tree::apps(&r);
        let options = ViewOptions {
            sort_column: Some(Column::Cpu),
            sort_order: SortOrder::Descending,
            ..Default::default()
        };
        let mut children = tree.nodes[tree.find_by_key("cgroups/hlocal").unwrap()]
            .children
            .clone();
        tree.sort_children(&mut children, &options);
        let names: Vec<_> = children
            .iter()
            .map(|&i| tree.nodes[i].name.as_str())
            .collect();
        // Missing memberships form their own sortable group, not lost rows.
        assert_eq!(names, ["top", "a.slice", "Unknown", "b.slice", "sshd"]);
    }

    #[test]
    fn processes_inherit_the_app_icon() {
        let tree = Tree::apps(&readings());
        let child = tree.find_by_key("processes/hlocal/p1/p10/p11").unwrap();
        assert_eq!(
            tree.nodes[child].icon,
            RowIcon::App("org.mozilla.firefox".into())
        );
        let bash = tree.find_by_key("processes/hlocal/p1/p20").unwrap();
        assert_eq!(tree.nodes[bash].icon, RowIcon::Default);
    }

    #[test]
    fn flatten_respects_expansion() {
        let tree = Tree::apps(&readings());
        let mut expanded = HashSet::new();
        let count =
            |expanded: &HashSet<String>| tree.flatten(expanded, &ViewOptions::default()).len();
        // Two headers, the app and PID 1
        assert_eq!(count(&expanded), 4);
        expanded.insert("processes/hlocal/p1".into());
        assert_eq!(count(&expanded), 7);
        expanded.insert("processes/hlocal/p1/p20".into());
        assert_eq!(count(&expanded), 8);

        toggle_expanded(&mut expanded, &tree.nodes[tree.roots[1]]);
        assert_eq!(count(&expanded), 3);
    }

    #[test]
    fn sorting_by_cpu_descending() {
        let tree = Tree::apps(&readings());
        let options = ViewOptions {
            sort_column: Some(Column::Cpu),
            sort_order: SortOrder::Descending,
            ..Default::default()
        };
        let rows = tree.flatten(&HashSet::from(["processes/hlocal/p1".to_owned()]), &options);
        let names = rows
            .iter()
            .map(|r| tree.nodes[r.node].name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "Apps",
                "Firefox",
                "Processes",
                "systemd",
                "firefox",
                "bash",
                "sshd"
            ]
        );
    }

    #[test]
    fn process_rows_show_the_branch_until_expanded() {
        let mut r = readings();
        r.running_processes.get_mut(&12).unwrap().children = vec![13];
        r.running_processes
            .insert(13, process(13, 12, "firefox-nested", &[], 4.));
        let tree = Tree::apps(&r);
        let cpu = |key: &str, expanded: bool| {
            let node = &tree.nodes[tree.find_by_key(key).unwrap()];
            node.shown_usage(expanded).stats.cpu_usage
        };
        for parent in ["processes/hlocal/p1", "apps/hlocal/aorg.mozilla.firefox"] {
            assert_eq!(cpu(&format!("{parent}/p10"), false), 14.);
            assert_eq!(cpu(&format!("{parent}/p10"), true), 5.);
            assert_eq!(cpu(&format!("{parent}/p10/p11"), false), 2.);
            assert_eq!(cpu(&format!("{parent}/p10/p12"), false), 7.);
            assert_eq!(cpu(&format!("{parent}/p10/p12"), true), 3.);
        }
        // The app itself is not a process: nothing is left when its processes are listed
        assert_eq!(cpu("apps/hlocal/aorg.mozilla.firefox", false), 14.);
        assert_eq!(cpu("apps/hlocal/aorg.mozilla.firefox", true), 0.);

        // Fully expanded, the section adds up to the plain process list
        let all: HashSet<String> = tree.nodes.iter().map(|n| n.key.clone()).collect();
        let shown: f32 = tree
            .flatten(&all, &ViewOptions::default())
            .iter()
            .filter(|row| tree.nodes[row.node].key.starts_with("processes/hlocal/p1/"))
            .map(|row| {
                let usage = tree.nodes[row.node].shown_usage(row.expanded);
                usage.stats.cpu_usage
            })
            .sum();
        assert_eq!(shown, 5. + 2. + 3. + 4. + 1. + 7.);
    }

    #[test]
    fn expanding_a_row_does_not_reorder_its_siblings() {
        let tree = Tree::apps(&readings());
        let options = ViewOptions {
            sort_column: Some(Column::Cpu),
            sort_order: SortOrder::Descending,
            ..Default::default()
        };
        // bash: 1 alone, 8 with its child; firefox: 5 alone, 10 with its children
        let expanded = [
            "processes/hlocal/p1",
            "processes/hlocal/p1/p10",
            "processes/hlocal/p1/p20",
        ];
        let expanded = HashSet::from(expanded.map(String::from));
        let keys: Vec<_> = tree
            .flatten(&expanded, &options)
            .iter()
            .map(|row| tree.nodes[row.node].key.as_str())
            .filter(|key| key.starts_with("processes/hlocal/p1/"))
            .collect();
        assert_eq!(
            keys,
            [
                "processes/hlocal/p1/p10",
                "processes/hlocal/p1/p10/p12",
                "processes/hlocal/p1/p10/p11",
                "processes/hlocal/p1/p20",
                "processes/hlocal/p1/p20/p21",
                "processes/hlocal/p1/p30"
            ]
        );
    }

    #[test]
    fn search_finds_nested_rows() {
        let tree = Tree::apps(&readings());
        let options = ViewOptions {
            search: "top".into(),
            ..Default::default()
        };
        let rows = tree.flatten(&HashSet::new(), &options);
        assert!(rows.iter().any(|r| tree.nodes[r.node].name == "top"));
        assert!(!rows.iter().any(|r| tree.nodes[r.node].name == "sshd"));
    }

    #[test]
    fn services_tree_and_filter() {
        let mut r = readings();
        r.user_services.insert(
            1,
            Service {
                id: 1,
                name: "pipewire.service".into(),
                enabled: true,
                running: true,
                pid: Some(20),
                ..Default::default()
            },
        );
        r.system_services.insert(
            2,
            Service {
                id: 2,
                name: "cups.service".into(),
                enabled: true,
                failed: true,
                ..Default::default()
            },
        );
        let tree = Tree::services(&r);
        let all = tree.flatten(&HashSet::new(), &ViewOptions::default());
        assert_eq!(all.len(), 4);

        let failed_only = ViewOptions {
            service_filter: ServiceFilter {
                failed: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let rows = tree.flatten(&HashSet::new(), &failed_only);
        let names = rows
            .iter()
            .map(|r| tree.nodes[r.node].name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["User Services", "System Services", "cups.service"]);
    }

    #[test]
    fn column_order_parsing() {
        let order = parse_column_order("cpu;name;bogus;cpu");
        assert_eq!(order[0], Column::Cpu);
        assert_eq!(order[1], Column::Name);
        assert_eq!(order.len(), Column::ALL.len());
        assert_eq!(parse_column_order(&serialize_column_order(&order)), order);
    }

    #[test]
    fn pretty_names() {
        let mut p = process(5, 1, "x", &[], 0.);
        p.exe = "/usr/lib/wine/wine64-preloader".into();
        p.cmd = vec!["C:\\Games\\game.exe".into()];
        assert_eq!(pretty_process_name(&p), "game.exe");

        p.exe = String::new();
        p.cmd = vec!["kworker/0:1H:".into()];
        assert_eq!(pretty_process_name(&p), "0:1H");
    }

    #[test]
    fn system_network_total_counts_physical_interfaces_only() {
        use mc_magpie::magpie_types::network::{Connection, ConnectionKind, ConnectionState};
        let mut r = Readings::new();
        for (id, kind, rate) in [
            ("eth0", ConnectionKind::Wired, 1000.),
            ("wlan0", ConnectionKind::Wireless, 500.),
            ("br-1", ConnectionKind::Bridge, 1000.),
            ("docker0", ConnectionKind::Docker, 1000.),
        ] {
            r.network_connections.insert(
                id.into(),
                Connection {
                    id: id.into(),
                    kind: kind as i32,
                    state: ConnectionState::Connected as i32,
                    tx_rate_bytes_ps: rate,
                    rx_rate_bytes_ps: rate,
                    max_speed_bytes_ps: Some(125_000_000),
                    ..Default::default()
                },
            );
        }
        let totals = ColumnTotals::from_readings(&r, &GpuSnapshot::default());
        assert_eq!(totals.system_network_bytes_ps, 3000.);
        assert_eq!(totals.system_network_capacity_bytes_ps, Some(250_000_000.));
    }

    #[test]
    fn system_network_capacity_requires_every_active_link_speed() {
        use mc_magpie::magpie_types::network::{Connection, ConnectionKind, ConnectionState};
        let mut r = Readings::new();
        r.network_connections.insert(
            "eth0".into(),
            Connection {
                kind: ConnectionKind::Wired as i32,
                state: ConnectionState::Connected as i32,
                tx_rate_bytes_ps: 5_000_000.,
                rx_rate_bytes_ps: 7_500_000.,
                max_speed_bytes_ps: Some(125_000_000),
                ..Default::default()
            },
        );
        r.network_connections.insert(
            "wlan0".into(),
            Connection {
                kind: ConnectionKind::Wireless as i32,
                state: ConnectionState::Connected as i32,
                ..Default::default()
            },
        );
        // An idle connected link with unknown speed still makes the denominator incomplete.
        for speed in [None, Some(0)] {
            r.network_connections
                .get_mut("wlan0")
                .unwrap()
                .max_speed_bytes_ps = speed;
            let totals = ColumnTotals::from_readings(&r, &GpuSnapshot::default());
            assert_eq!(totals.system_network_bytes_ps, 12_500_000.);
            assert_eq!(totals.system_network_capacity_bytes_ps, None);
        }
        r.network_connections.get_mut("wlan0").unwrap().state =
            ConnectionState::Disconnected as i32;
        let totals = ColumnTotals::from_readings(&r, &GpuSnapshot::default());
        assert_eq!(totals.system_network_capacity_bytes_ps, Some(125_000_000.));
        assert_eq!(
            totals.system_network_bytes_ps * 100.
                / totals.system_network_capacity_bytes_ps.unwrap(),
            10.
        );
        // Traffic keeps a link in the calculation even if NetworkManager cannot report state.
        let wifi = r.network_connections.get_mut("wlan0").unwrap();
        wifi.state = ConnectionState::Unknown as i32;
        wifi.rx_rate_bytes_ps = 12_500_000.;
        assert_eq!(
            ColumnTotals::from_readings(&r, &GpuSnapshot::default())
                .system_network_capacity_bytes_ps,
            None
        );
        r.network_connections
            .get_mut("wlan0")
            .unwrap()
            .max_speed_bytes_ps = Some(125_000_000);
        let totals = ColumnTotals::from_readings(&r, &GpuSnapshot::default());
        assert_eq!(totals.system_network_bytes_ps, 25_000_000.);
        assert_eq!(totals.system_network_capacity_bytes_ps, Some(250_000_000.));
        r.network_connections.remove("wlan0");
        assert_eq!(
            ColumnTotals::from_readings(&r, &GpuSnapshot::default())
                .system_network_capacity_bytes_ps,
            Some(125_000_000.)
        );
    }

    #[test]
    fn system_network_totals_follow_speed_changes_and_missing_links() {
        let mut r = mc_magpie::synthetic_readings(0, 0);
        let wifi = r.network_connections.get_mut("wlan0").unwrap();
        wifi.tx_rate_bytes_ps = 0.;
        wifi.rx_rate_bytes_ps = 0.;
        wifi.max_speed_bytes_ps = Some(6_750_000);
        let totals = ColumnTotals::from_readings(&r, &GpuSnapshot::default());
        assert_eq!(totals.system_network_bytes_ps, 0.);
        assert_eq!(totals.system_network_capacity_bytes_ps, Some(6_750_000.));
        r.network_connections
            .get_mut("wlan0")
            .unwrap()
            .max_speed_bytes_ps = Some(12_500_000);
        assert_eq!(
            ColumnTotals::from_readings(&r, &GpuSnapshot::default())
                .system_network_capacity_bytes_ps,
            Some(12_500_000.)
        );
        for rate in [-1., f32::NAN, f32::INFINITY] {
            r.network_connections
                .get_mut("wlan0")
                .unwrap()
                .rx_rate_bytes_ps = rate;
            assert_eq!(
                ColumnTotals::from_readings(&r, &GpuSnapshot::default())
                    .system_network_capacity_bytes_ps,
                None
            );
        }
        r.network_connections.clear();
        let totals = ColumnTotals::from_readings(&r, &GpuSnapshot::default());
        assert_eq!(totals.system_network_bytes_ps, 0.);
        assert_eq!(totals.system_network_capacity_bytes_ps, None);
    }
}
