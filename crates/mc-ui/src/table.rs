/* crates/mc-ui/src/table.rs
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

//! Virtualised tree table shared by the Apps and Services pages. The tree and the flattened
//! row list are rebuilt only when data, sorting, search, filter or expansion change; each frame
//! only lays out the rows inside the viewport.

use std::cell::OnceCell;
use std::collections::HashSet;

use egui::{Key, Sense, Ui, Vec2};
use mc_core::config::{Config, SortOrder};
use mc_core::format::{DataType, to_human_readable_nice};
use mc_core::memory::MemoryUsage;
use mc_core::table::{
    Column, ColumnTotals, Node, RowIcon, RowKind, SYSTEM_SECTION_KEY, Tree, Usage, ViewOptions,
    VisibleRow, outside_memory_name, toggle_expanded,
};
use mc_magpie::{GpuMemoryOwner, GpuMemoryOwners, Readings, Request, SwapInTarget};

use crate::cx::{Command, Cx};
use crate::swap_in::SwapInRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Apps,
    Services,
}

pub struct TableView {
    pub(crate) kind: TableKind,
    pub(crate) tree: Tree,
    pub(crate) rows: Vec<VisibleRow>,
    pub(crate) rows_dirty: bool,
    pub(crate) expanded: HashSet<String>,
    /// Bumped whenever `expanded` changes (the app saves the stable keys then)
    pub(crate) expanded_version: u64,
    pub options: ViewOptions,
    pub selected: Option<String>,
    pub(crate) hide_network: bool,
    pub(crate) hide_swap: bool,
    pub(crate) totals: ColumnTotals,
    pub(crate) scroll_to: Option<usize>,
    /// Owners of the RAM used by GPU buffers, once reading them as root was authorized
    gpu_memory_owners: Option<Vec<GpuMemoryOwner>>,
    host: mc_magpie::host::Host,
    /// The user was asked for the root password
    unlocking: bool,
    /// Capacities used for heat levels (bytes)
    pub(crate) mem_total: u64,
    pub(crate) mem_available: u64,
    pub(crate) swap_total: u64,
    pub(crate) gpu_mem_total: Option<u64>,
    pub(crate) gpu_dedicated_total: Option<u64>,
    pub(crate) gpu_shared_total: Option<u64>,
    pub(crate) gpu_usage: mc_core::gpu::GpuUsage,
    pub(crate) gpu_summary: String,
    /// Indexed by tree node, then by whether the row is expanded (`Node::shown_usage`).
    /// Only rows drawn with a GPU column need the five strings for this snapshot.
    gpu_cells: Vec<[OnceCell<Box<[String; 5]>>; 2]>,
}

fn sort_from_config(config: &Config, kind: TableKind) -> (Option<Column>, SortOrder) {
    let (name, order) = match kind {
        // Until the user picks a sort: the largest users of memory first
        TableKind::Apps if config.apps_page_sorting_column_name.is_empty() => {
            return (Some(Column::Memory), SortOrder::Descending);
        }
        TableKind::Apps => (
            &config.apps_page_sorting_column_name,
            config.apps_page_sorting_order,
        ),
        TableKind::Services => (
            &config.services_page_sorting_column_name,
            config.services_page_sorting_order,
        ),
    };
    (Column::from_id(name), order)
}

impl TableView {
    pub fn new(kind: TableKind, config: &mut Config) -> Self {
        let (sort_column, sort_order) = sort_from_config(config, kind);
        Self {
            kind,
            tree: Tree::default(),
            rows: vec![],
            rows_dirty: true,
            // See `persistent_expanded`
            expanded: match kind {
                TableKind::Apps => config
                    .apps_page_expanded
                    .split(';')
                    .filter(|k| !k.is_empty())
                    // Apps saved before keys included the host
                    .map(|k| match k.strip_prefix("apps/a") {
                        Some(app) => format!("apps/hlocal/a{app}"),
                        None => k.to_owned(),
                    })
                    .collect(),
                TableKind::Services => HashSet::new(),
            },
            expanded_version: 0,
            options: ViewOptions {
                sort_column,
                sort_order: if sort_column.is_some() {
                    sort_order
                } else {
                    SortOrder::None
                },
                ..Default::default()
            },
            selected: None,
            hide_network: false,
            hide_swap: false,
            totals: ColumnTotals::default(),
            scroll_to: None,
            gpu_memory_owners: None,
            host: Default::default(),
            unlocking: false,
            mem_total: 0,
            mem_available: 0,
            swap_total: 0,
            gpu_mem_total: None,
            gpu_dedicated_total: None,
            gpu_shared_total: None,
            gpu_usage: Default::default(),
            gpu_summary: "—".into(),
            gpu_cells: Default::default(),
        }
    }

    pub fn update(&mut self, readings: &Readings, gpu: &mc_core::gpu::GpuSnapshot) {
        use mc_magpie::profile::{Phase, Span};
        let stage = Span::new(Phase::TableTree);
        let selected_process = self
            .selected_node()
            .filter(|node| node.kind == RowKind::Process)
            .map(|node| (node.pid, node.process_start_time_ticks));
        self.host = readings.host.clone();
        self.tree = match self.kind {
            TableKind::Apps => {
                let mut tree = Tree::apps(readings);
                tree.add_system(readings, gpu, self.gpu_memory_owners.as_deref());
                tree
            }
            TableKind::Services => Tree::services(readings),
        };
        // A reused PID is not the process the user selected on the previous snapshot.
        if selected_process.is_some_and(|identity| {
            self.selected_node().is_none_or(|node| {
                node.kind != RowKind::Process
                    || (node.pid, node.process_start_time_ticks) != identity
            })
        }) {
            self.selected = None;
            self.scroll_to = None;
        }
        drop(stage);
        let stage = Span::new(Phase::TableGpu);
        self.tree.apply_gpu(readings, gpu);
        drop(stage);
        let stage = Span::new(Phase::TableTotals);
        self.totals = ColumnTotals::from_readings(readings, gpu);
        drop(stage);
        self.gpu_usage = gpu.usage.clone();
        self.gpu_summary = gpu.usage.text();
        self.hide_network = readings.network_unavailable;
        self.hide_swap = readings.mem_info.swap_total == 0;
        self.mem_total = readings.mem_info.mem_total;
        self.mem_available = MemoryUsage::from_memory(&readings.mem_info).available;
        self.swap_total = readings.mem_info.swap_total;
        self.gpu_dedicated_total = gpu.dedicated_capacity();
        self.gpu_shared_total = if gpu.devices.is_empty() {
            None
        } else {
            gpu.devices
                .values()
                .try_fold(0u64, |sum, d| sum.checked_add(d.memory.shared_total_bytes?))
        };
        self.gpu_mem_total = self
            .gpu_dedicated_total
            .and_then(|d| d.checked_add(self.gpu_shared_total?));
        self.gpu_cells = (0..self.tree.nodes.len())
            .map(|_| Default::default())
            .collect();
        self.rows_dirty = true;
    }

    /// Reformat section captions and clear localized GPU cells in place.
    /// No snapshot replacement: expansion, rows' process identity and selection survive.
    pub fn relocalize(&mut self) {
        use mc_core::i18n::i18n;
        for node in &mut self.tree.nodes {
            if node.kind == RowKind::SectionHeader {
                node.name = match node.key.as_str() {
                    "apps" => i18n("Apps"),
                    "cgroups" => i18n("Control groups"),
                    "processes" => i18n("Processes"),
                    SYSTEM_SECTION_KEY => i18n("System"),
                    "user" => i18n("User Services"),
                    "system" => i18n("System Services"),
                    _ => continue,
                };
            } else if node.kind == RowKind::Cgroup
                && node
                    .key
                    .strip_prefix("cgroups/h")
                    .and_then(|key| key.split_once('/'))
                    .is_some_and(|(_, tail)| tail == "u")
            {
                // Synthetic bucket: a real cgroup's literal name is never localized.
                node.name = i18n("Unknown");
            } else if node.kind == RowKind::OutsideMemory && node.pid == 0 {
                node.name = outside_memory_name(&node.key, &self.host.name);
            }
        }
        for cells in self.gpu_cells.iter_mut().flatten() {
            cells.take();
        }
        self.rows_dirty = true;
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn node(&self, key: &str) -> Option<&Node> {
        self.tree.find_by_key(key).map(|i| &self.tree.nodes[i])
    }

    /// Row key and name of a running service.
    pub(crate) fn running_service(&self, id: u64) -> Option<(&str, String)> {
        self.tree
            .nodes
            .iter()
            .find(|node| {
                node.kind == RowKind::Service
                    && node
                        .service
                        .as_ref()
                        .is_some_and(|service| service.id == id && service.running)
            })
            .map(|node| (node.key.as_str(), node.name.clone()))
    }

    /// Name of the app a process belongs to.
    pub(crate) fn app_name_of(&self, pid: u32) -> Option<String> {
        self.tree
            .nodes
            .iter()
            .find(|node| node.app_pids.contains(&pid))
            .map(|node| node.name.clone())
    }

    fn service_group_rows(&self) -> impl Iterator<Item = (&Node, &String)> {
        self.tree
            .nodes
            .iter()
            .filter(|node| matches!(node.icon, RowIcon::Service(_)))
            .filter_map(|node| Some((node, node.linked_service.as_ref()?)))
    }

    /// Services that have a control group here.
    pub(crate) fn service_groups(&self) -> HashSet<String> {
        self.service_group_rows()
            .map(|(_, service)| service.clone())
            .collect()
    }

    /// Expands the control group of a service with everything above it, selects it and brings it
    /// into view.
    pub(crate) fn open_service_group(&mut self, service: &str) {
        let Some(key) = self
            .service_group_rows()
            .find(|(_, linked)| *linked == service)
            .map(|(node, _)| node.key.clone())
        else {
            return;
        };
        // The keys of the groups above are prefixes of the key
        self.expanded.remove("!cgroups");
        let above: Vec<String> = self
            .tree
            .nodes
            .iter()
            .filter(|node| {
                node.kind == RowKind::Cgroup
                    && key
                        .strip_prefix(&node.key)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .map(|node| node.key.clone())
            .collect();
        self.reveal(above, key);
    }

    /// Expands the branch of a row down to the process that uses the most of a resource itself,
    /// selects it and brings it into view. Returns `false` if there is none.
    pub(crate) fn open_largest_user(&mut self, key: &str, column: Column) -> bool {
        let way = self
            .tree
            .find_by_key(key)
            .and_then(|index| self.tree.way_to_largest_user(index, column));
        let Some(way) = way else {
            return false;
        };
        // The user too, if it has children: then its row shows its own usage, not the branch
        let keys: Vec<String> = way
            .iter()
            .map(|&index| &self.tree.nodes[index])
            .filter(|node| !node.children.is_empty())
            .map(|node| node.key.clone())
            .collect();
        let target = self.tree.nodes[way[way.len() - 1]].key.clone();
        self.reveal(keys, target);
        true
    }

    /// Expands rows, then selects one and brings it into view.
    fn reveal(&mut self, expand: Vec<String>, key: String) {
        self.expanded.extend(expand);
        self.expanded_version += 1;
        self.rows_dirty = true;
        self.refresh_rows();
        self.scroll_to = self
            .rows
            .iter()
            .position(|row| self.tree.nodes[row.node].key == key);
        self.selected = Some(key);
    }

    pub fn selected_node(&self) -> Option<&Node> {
        self.selected.as_deref().and_then(|k| self.node(k))
    }

    /// Expanded/collapsed keys that survive a restart, `;` separated: sections, control groups
    /// and PID 1. Other process keys contain PIDs that mean nothing later.
    pub fn persistent_expanded(&self) -> String {
        let mut keys: Vec<&str> = self
            .expanded
            .iter()
            .map(String::as_str)
            .filter(|k| k.split_once("/p").is_none_or(|(_, pids)| pids == "1"))
            .collect();
        keys.sort_unstable();
        keys.join(";")
    }

    pub fn expand_all(&mut self) {
        self.expanded_version += 1;
        self.expanded = self
            .tree
            .nodes
            .iter()
            .filter(|n| n.kind != RowKind::SectionHeader && !n.children.is_empty())
            .map(|n| n.key.clone())
            .collect();
        self.rows_dirty = true;
    }

    pub fn collapse_all(&mut self) {
        self.expanded_version += 1;
        self.expanded.clear();
        for root in &self.tree.roots {
            let node = &self.tree.nodes[*root];
            self.expanded.insert(format!("!{}", node.key));
        }
        self.rows_dirty = true;
    }

    pub(crate) fn refresh_rows(&mut self) {
        if self.rows_dirty {
            let mut profile =
                mc_magpie::profile::Span::new(mc_magpie::profile::Phase::TableFlatten);
            self.rows = self.tree.flatten(&self.expanded, &self.options);
            profile.items(self.rows.len());
            self.rows_dirty = false;
        }
    }

    pub(crate) fn cell_text(&self, column: Column, node_index: usize, expanded: bool) -> String {
        let node = &self.tree.nodes[node_index];
        let Usage { stats: s, gpu } = node.shown_usage(expanded);
        if node.kind == RowKind::SectionHeader {
            return String::new();
        }
        match column {
            Column::Name => node.name.clone(),
            Column::Pid => match node.kind {
                RowKind::Process => node.pid.to_string(),
                _ => String::new(),
            },
            Column::Cpu => format!("{}%", s.cpu_usage.round() as u32),
            Column::Memory => to_human_readable_nice(s.memory_usage as f32, &DataType::MemoryBytes),
            Column::Swap => to_human_readable_nice(s.swap_usage as f32, &DataType::MemoryBytes),
            Column::Drive => to_human_readable_nice(s.disk_usage, &DataType::DriveBytesPerSecond),
            Column::Network => {
                to_human_readable_nice(s.network_usage, &DataType::NetworkBytesPerSecond)
            }
            Column::Gpu
            | Column::GpuEngine
            | Column::GpuMemory
            | Column::GpuDedicatedMemory
            | Column::GpuSharedMemory => {
                let index = match column {
                    Column::Gpu => 0,
                    Column::GpuEngine => 1,
                    Column::GpuMemory => 2,
                    Column::GpuDedicatedMemory => 3,
                    _ => 4,
                };
                let cells = self.gpu_cells[node_index][usize::from(expanded)].get_or_init(|| {
                    use mc_magpie::profile::{Phase, Span};
                    let mut stage = Span::new(Phase::TableFormat);
                    stage.items(1);
                    let bytes = |value: Option<u64>| {
                        value.map_or_else(
                            || "—".into(),
                            |value| to_human_readable_nice(value as f32, &DataType::MemoryBytes),
                        )
                    };
                    Box::new([
                        gpu.usage.text(),
                        gpu.usage.engine_text(),
                        bytes(gpu.memory),
                        bytes(gpu.dedicated),
                        bytes(gpu.shared),
                    ])
                });
                cells[index].clone()
            }
        }
    }

    /// Sorts by `column`; a new column starts with `first`, the current one flips.
    pub(crate) fn sort_by_starting(
        &mut self,
        column: Column,
        first: SortOrder,
        config: &mut Config,
    ) {
        let order = if self.options.sort_column == Some(column) {
            match self.options.sort_order {
                SortOrder::Ascending => SortOrder::Descending,
                _ => SortOrder::Ascending,
            }
        } else {
            first
        };
        self.options.sort_column = Some(column);
        self.options.sort_order = order;
        self.rows_dirty = true;
        match self.kind {
            TableKind::Apps => {
                config.apps_page_sorting_column_name = column.id().into();
                config.apps_page_sorting_order = order;
            }
            TableKind::Services => {
                config.services_page_sorting_column_name = column.id().into();
                config.services_page_sorting_order = order;
            }
        }
    }

    /// PIDs targeted by process actions for the selected row.
    pub fn selected_pids(&self) -> Vec<u32> {
        let Some(index) = self
            .selected
            .as_deref()
            .and_then(|k| self.tree.find_by_key(k))
        else {
            return vec![];
        };
        let node = &self.tree.nodes[index];
        match node.kind {
            // PID 1 became an explicit row in the process and cgroup trees.
            // Neither init nor the special PID 0 is an application task.
            RowKind::Process if node.pid > 1 => vec![node.pid],
            RowKind::App => self.app_process_targets(node).collect(),
            RowKind::Service if node.pid != 0 => vec![node.pid],
            _ => vec![],
        }
    }

    /// Use the app's semantic primary roots, not all display roots. A recovered
    /// depth-cap tail or inconsistent snapshot link is still shown, but must
    /// not silently add an unrelated End task/Kill target.
    fn app_process_targets<'a>(&'a self, node: &'a Node) -> impl Iterator<Item = u32> + 'a {
        node.children
            .iter()
            .copied()
            .filter(move |&index| node.app_action_pids.contains(&self.tree.nodes[index].pid))
            .map(move |index| self.find_stoppable_child(index))
            .filter(|&pid| pid > 1)
    }

    /// Descends past `bwrap` sandbox wrappers (as the GTK `find_stoppable_child`).
    fn find_stoppable_child(&self, mut index: usize) -> u32 {
        loop {
            let node = &self.tree.nodes[index];
            if node.name == "bwrap"
                && let Some(&first) = node.children.first()
            {
                index = first;
                continue;
            }
            return node.pid;
        }
    }

    fn move_selection(&mut self, delta: isize) {
        self.refresh_rows();
        if self.rows.is_empty() {
            return;
        }
        let current = self.selected.as_deref().and_then(|k| {
            self.rows
                .iter()
                .position(|r| self.tree.nodes[r.node].key == k)
        });
        let next = match current {
            Some(i) => (i as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
            None => 0,
        };
        self.selected = Some(self.tree.nodes[self.rows[next].node].key.clone());
        self.scroll_to = Some(next);
    }

    /// RAM without a known owner that is worth asking for the root password: more than 1 % of it all.
    pub(crate) fn unowned_memory(&self) -> Option<u64> {
        self.tree
            .unowned_memory
            .filter(|&bytes| bytes > self.mem_total / 100)
    }

    /// Whether to ask for the owners now; not while the last question is open.
    pub(crate) fn start_unlocking(&mut self) -> bool {
        !std::mem::replace(&mut self.unlocking, true)
    }

    /// Whether the memory has owners read as root, which have to be kept up to date.
    pub(crate) fn has_gpu_memory_owners(&self) -> bool {
        self.gpu_memory_owners.is_some()
    }

    /// Takes the answer over for the next snapshot. Returns an error to show.
    pub(crate) fn set_gpu_memory_owners(&mut self, owners: GpuMemoryOwners) -> Option<String> {
        let asked = std::mem::take(&mut self.unlocking);
        let (owners, error) = match owners {
            GpuMemoryOwners::Read(owners) => (Some(owners), None),
            // Nothing more to find out: do not offer it again
            GpuMemoryOwners::Unavailable => (
                Some(vec![]),
                asked.then(|| {
                    mc_core::i18n::i18n("Not available for recorded data and in the Flatpak build.")
                }),
            ),
            GpuMemoryOwners::NotAuthorized => (None, None),
            GpuMemoryOwners::Failed(message) => (None, Some(message)),
        };
        self.gpu_memory_owners = owners;
        error
    }

    pub(crate) fn set_expanded(&mut self, key: &str, expand: bool) {
        let Some(index) = self.tree.find_by_key(key) else {
            return;
        };
        let node = &self.tree.nodes[index];
        let is_expanded = if node.kind == RowKind::SectionHeader {
            !self.expanded.contains(&format!("!{}", node.key))
        } else {
            self.expanded.contains(&node.key)
        };
        if is_expanded != expand && !node.children.is_empty() {
            toggle_expanded(&mut self.expanded, node);
            self.expanded_version += 1;
            self.rows_dirty = true;
        }
    }

    pub(crate) fn handle_keys(&mut self, ui: &Ui) {
        if ui.ctx().egui_wants_keyboard_input() || ui.ctx().memory(|m| m.focused().is_some()) {
            return;
        }
        let (up, down, left, right) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
            )
        });
        if up {
            self.move_selection(-1);
        }
        if down {
            self.move_selection(1);
        }
        if let Some(key) = self.selected.clone() {
            if right {
                self.set_expanded(&key, true);
            }
            if left {
                self.set_expanded(&key, false);
            }
        }
    }

    // Actions bound to buttons / shortcuts

    pub fn can_process_action(&self) -> bool {
        self.selected_node().is_some_and(|node| match node.kind {
            RowKind::Process => node.pid > 1,
            RowKind::App => self.app_process_targets(node).next().is_some(),
            _ => false,
        })
    }

    pub fn process_action(&self, make: fn(Vec<u32>) -> Request) -> Option<Command> {
        let node = self.selected_node()?;
        if !matches!(node.kind, RowKind::App | RowKind::Process) {
            return None;
        }
        let pids = self.selected_pids();
        (!pids.is_empty()).then(|| Command::Magpie(make(pids)))
    }

    /// Swapped memory of the processes whose usage the row shows, `None` without any.
    pub fn swap_in_request(&self, key: &str, expanded: bool) -> Option<SwapInRequest> {
        let index = self.tree.find_by_key(key)?;
        let mut swapped = 0;
        let targets: Vec<SwapInTarget> = self
            .tree
            .shown_processes(index, expanded)
            .into_iter()
            .filter(|process| process.own.stats.swap_usage > 0)
            .filter_map(|process| {
                let start_time_ticks = process.process_start_time_ticks?;
                swapped += process.own.stats.swap_usage;
                Some(SwapInTarget {
                    pid: process.pid,
                    start_time_ticks,
                })
            })
            .collect();
        (!targets.is_empty()).then(|| SwapInRequest {
            name: self.tree.nodes[index].name.clone(),
            targets,
            swapped,
        })
    }

    pub fn service_action(&self, make: fn(u64) -> Request) -> Option<Command> {
        let id = self.selected_node()?.service.as_ref()?.id;
        (self.selected_node()?.kind == RowKind::Service).then(|| Command::Magpie(make(id)))
    }
}

/// Allocates `size`² points and paints the row icon (dialogs).
pub fn row_icon(ui: &mut Ui, cx: &mut Cx, icon: &RowIcon, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    match icon {
        RowIcon::Service(_) => crate::win10::flatlist::service_glyph(ui.painter(), rect),
        _ => crate::win10::processes::row_icon(ui.painter(), ui.ctx(), cx, icon, rect),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_in_takes_the_processes_whose_swap_the_row_shows() {
        let mut readings = mc_magpie::synthetic_readings(0, 10);
        for pid in [1, 100, 101] {
            let process = readings.running_processes.get_mut(&pid).unwrap();
            process.usage_stats.swap_usage = u64::from(pid);
        }
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&readings, &Default::default());
        let request = |key: &str, expanded| {
            table.swap_in_request(key, expanded).map(|request| {
                let mut pids: Vec<u32> = request.targets.iter().map(|t| t.pid).collect();
                pids.sort_unstable();
                (pids, request.swapped)
            })
        };
        let root = "processes/hlocal/p1";
        assert_eq!(request(root, false), Some((vec![1, 100, 101], 202)));
        assert_eq!(request(root, true), Some((vec![1], 1)));
        assert_eq!(
            request("processes/hlocal/p1/p100", false),
            Some((vec![100], 100))
        );
        assert_eq!(request("processes/hlocal/p1/p102", false), None);
        assert_eq!(request("cgroups/hlocal", true), None);
    }

    /// Only opening the row itself asks for the password, once, and the answer opens it.
    #[test]
    fn processes_are_sorted_by_memory_until_another_sort_is_picked() {
        let sort = |config: &mut Config| {
            let options = TableView::new(TableKind::Apps, config).options;
            (options.sort_column, options.sort_order)
        };
        let mut config = Config::default();
        assert_eq!(
            sort(&mut config),
            (Some(Column::Memory), SortOrder::Descending)
        );
        config.apps_page_sorting_column_name = "name".into();
        config.apps_page_sorting_order = SortOrder::Ascending;
        assert_eq!(
            sort(&mut config),
            (Some(Column::Name), SortOrder::Ascending)
        );
    }

    #[test]
    fn root_is_offered_for_unowned_memory_until_its_owners_are_read() {
        let mut readings = mc_magpie::synthetic_readings(0, 10);
        let percent = readings.mem_info.mem_total / 100;
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        let mut offered = |table: &mut TableView, unowned| {
            readings.outside_memory = Some(mc_magpie::OutsideMemory {
                gpu: Some(unowned),
                ..Default::default()
            });
            table.update(&readings, &Default::default());
            table.unowned_memory()
        };
        assert_eq!(offered(&mut table, percent), None, "too little");
        assert_eq!(offered(&mut table, 5 * percent), Some(5 * percent));

        assert!(table.start_unlocking());
        assert!(!table.start_unlocking(), "one prompt");
        table.set_gpu_memory_owners(GpuMemoryOwners::NotAuthorized);
        assert!(!table.has_gpu_memory_owners());
        assert!(offered(&mut table, 5 * percent).is_some(), "asked again");
        assert!(table.start_unlocking());
        table.set_gpu_memory_owners(GpuMemoryOwners::Read(vec![]));
        assert!(table.has_gpu_memory_owners());
        assert_eq!(offered(&mut table, 5 * percent), None, "already read");
        let quiet = table.set_gpu_memory_owners(GpuMemoryOwners::Unavailable);
        assert_eq!(quiet, None, "nobody asked");
    }

    #[test]
    fn process_selection_does_not_follow_a_reused_pid() {
        let mut readings = mc_magpie::synthetic_readings(0, 10);
        readings
            .running_processes
            .get_mut(&100)
            .unwrap()
            .start_time_ticks = Some(42);
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&readings, &Default::default());
        table.selected = Some("processes/hlocal/p1/p100".into());
        table.update(&readings, &Default::default());
        assert_eq!(table.selected_pids(), [100]);

        readings
            .running_processes
            .get_mut(&100)
            .unwrap()
            .start_time_ticks = Some(43);
        table.update(&readings, &Default::default());
        assert!(table.selected.is_none());
        assert!(table.process_action(Request::TerminateProcesses).is_none());
    }

    #[test]
    fn root_init_and_cgroup_rows_do_not_emit_process_actions() {
        let mut readings = mc_magpie::synthetic_readings(0, 10);
        readings.process_cgroups.insert(1, "/init.scope".into());
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&readings, &Default::default());
        for key in [
            "processes/hlocal/p1",
            "cgroups/hlocal/cinit.scope/p1",
            "cgroups/hlocal",
        ] {
            table.selected = Some(key.into());
            assert!(table.selected_node().is_some(), "{key}");
            assert!(table.selected_pids().is_empty(), "{key}");
            assert!(!table.can_process_action(), "{key}");
            assert!(table.process_action(Request::TerminateProcesses).is_none());
            assert!(table.process_action(Request::KillProcesses).is_none());
        }
        table.selected = Some("processes/hlocal/p1/p100".into());
        assert!(table.can_process_action());
        assert_eq!(table.selected_pids(), [100]);
        assert!(table.process_action(Request::KillProcesses).is_some());
    }

    #[test]
    fn app_action_does_not_target_promoted_display_roots() {
        let mut readings = mc_magpie::synthetic_readings(0, 520);
        readings
            .running_apps
            .retain(|id, _| id == "org.example.Editor");
        let pids: Vec<_> = std::iter::once(1).chain(100..=618).collect();
        for (i, &pid) in pids.iter().enumerate() {
            let process = readings.running_processes.get_mut(&pid).unwrap();
            process.parent = if i == 0 { 0 } else { pids[i - 1] };
            process.children = pids.get(i + 1).into_iter().copied().collect();
        }
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&readings, &Default::default());
        table.selected = Some("apps/hlocal/aorg.example.Editor".into());
        let app = table.selected_node().unwrap();
        assert!(
            app.children.len() > 1,
            "depth-cap tail must be present in UI"
        );
        assert_eq!(app.app_action_pids, [100]);
        assert_eq!(table.selected_pids(), [100]);
        assert!(table.can_process_action());
    }

    #[test]
    fn gpu_text_is_lazy_and_expires_with_the_snapshot() {
        let readings = mc_magpie::synthetic_readings(3, 10);
        let mut gpu = mc_core::gpu::GpuSnapshot::default();
        let stats = gpu.processes.entry(100).or_default();
        stats.usage.percent = Some(0.);
        stats.dedicated = Some(1024);
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&readings, &gpu);
        let row = table.tree.find_by_key("processes/hlocal/p1/p100").unwrap();
        assert_eq!(table.cell_text(Column::Pid, row, false), "100");
        assert!(
            table
                .gpu_cells
                .iter()
                .flatten()
                .all(|slot| slot.get().is_none())
        );
        assert_eq!(table.cell_text(Column::Gpu, row, false), "0%");
        assert_eq!(table.cell_text(Column::GpuEngine, row, false), "");
        assert_eq!(table.cell_text(Column::GpuMemory, row, false), "—");
        assert_eq!(
            table.cell_text(Column::GpuDedicatedMemory, row, false),
            to_human_readable_nice(1024., &DataType::MemoryBytes)
        );
        assert_eq!(table.cell_text(Column::GpuSharedMemory, row, false), "—");
        assert_eq!(
            table
                .gpu_cells
                .iter()
                .flatten()
                .filter(|slot| slot.get().is_some())
                .count(),
            1
        );

        gpu.processes.insert(100, Default::default());
        table.update(&readings, &gpu);
        assert!(table.gpu_cells[row][0].get().is_none());
        assert_eq!(table.cell_text(Column::Gpu, row, false), "—");
        assert_eq!(table.cell_text(Column::GpuEngine, row, false), "—");
        assert_eq!(table.cell_text(Column::GpuDedicatedMemory, row, false), "—");
    }

    #[test]
    fn only_lasting_expansion_is_saved() {
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.expanded.extend(
            [
                "cgroups/hlocal/cpodman.scope",
                "processes/hlocal/p1/p100",
                "processes/hlocal/p100",
            ]
            .map(String::from),
        );
        assert_eq!(
            table.persistent_expanded(),
            "cgroups/hlocal;cgroups/hlocal/cpodman.scope;processes/hlocal/p1"
        );
    }

    #[test]
    fn cgroup_expansion_round_trips_delimiters_without_aliases() {
        let mut readings = mc_magpie::synthetic_readings(0, 10);
        readings.process_cgroups.insert(100, "/team;blue".into());
        readings.process_cgroups.insert(101, "/team%3Bblue".into());
        readings.process_cgroups.insert(102, "/team;blue".into());

        let mut config = Config::default();
        let mut table = TableView::new(TableKind::Apps, &mut config);
        table.update(&readings, &Default::default());
        let semicolon = "cgroups/hlocal/cteam%3Bblue";
        let percent = "cgroups/hlocal/cteam%253Bblue";
        assert_eq!(table.node(semicolon).unwrap().name, "team;blue");
        assert_eq!(table.node(percent).unwrap().name, "team%3Bblue");
        table.set_expanded(semicolon, true);
        table.set_expanded(percent, true);
        table.set_expanded("processes/hlocal/p1", false);
        config.apps_page_expanded = table.persistent_expanded();
        let mut restored_config = Config::from_toml(&config.to_toml()).unwrap();
        let mut restored = TableView::new(TableKind::Apps, &mut restored_config);
        restored.update(&readings, &Default::default());
        assert!(restored.expanded.contains(semicolon));
        assert!(restored.expanded.contains(percent));
        assert!(!restored.expanded.contains("processes/hlocal/p1"));
        assert_eq!(restored.expanded, table.expanded);
    }

    #[test]
    fn legacy_app_expansion_keys_still_restore() {
        let mut config = Config {
            apps_page_expanded: "!apps;apps/aorg.example.App".into(),
            ..Default::default()
        };
        let table = TableView::new(TableKind::Apps, &mut config);
        assert!(table.expanded.contains("!apps"));
        assert!(table.expanded.contains("apps/hlocal/aorg.example.App"));
    }

    #[test]
    fn gpu_text_follows_expansion_within_one_snapshot() {
        let mut readings = mc_magpie::synthetic_readings(3, 10);
        let processes = &mut readings.running_processes;
        processes
            .get_mut(&1)
            .unwrap()
            .children
            .retain(|pid| *pid != 101);
        processes.get_mut(&101).unwrap().parent = 100;
        processes.get_mut(&100).unwrap().children = vec![101];
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&readings, &Default::default());
        let row = table.tree.find_by_key("processes/hlocal/p1/p100").unwrap();
        let node = &mut table.tree.nodes[row];
        node.own.gpu.usage.percent = Some(1.);
        node.branch.as_mut().unwrap().gpu.usage.percent = Some(80.);
        assert_eq!(table.cell_text(Column::Gpu, row, false), "80%");
        assert_eq!(table.cell_text(Column::Gpu, row, true), "1%");
        assert_eq!(table.cell_text(Column::Gpu, row, false), "80%");
    }
}
