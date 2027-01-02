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
use mc_core::table::{
    Column, ColumnTotals, Node, RowIcon, RowKind, SYSTEM_SECTION_KEY, Tree, Usage, ViewOptions,
    VisibleRow, outside_memory_name, toggle_expanded,
};
use mc_magpie::{Readings, Request};

use crate::cx::{Command, Cx};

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
    /// A navigation target survives a new snapshot/sort before the next paint.
    pub(crate) reveal_key: Option<String>,
    host: mc_magpie::host::Host,
    /// Capacities used for heat levels (bytes)
    pub(crate) mem_total: u64,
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
            reveal_key: None,
            host: Default::default(),
            mem_total: 0,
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
                tree.add_system(readings, gpu);
                tree
            }
            TableKind::Services => Tree::services(readings),
        };
        // A reused PID is not the process the user selected on the previous snapshot.
        if (self.selected.is_some() && self.selected_node().is_none())
            || selected_process.is_some_and(|identity| {
                self.selected_node().is_none_or(|node| {
                    node.kind != RowKind::Process
                        || (node.pid, node.process_start_time_ticks) != identity
                })
            })
        {
            self.selected = None;
            self.scroll_to = None;
            self.reveal_key = None;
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
                    SYSTEM_SECTION_KEY => i18n("System (non-additive)"),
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

    /// Finds exactly one service row; duplicate IDs across scopes are ambiguous.
    pub(crate) fn service_target(&self, id: u64) -> Option<mc_magpie::ServiceTarget> {
        let mut rows = self.tree.nodes.iter().filter(|node| {
            node.kind == RowKind::Service
                && node
                    .service
                    .as_ref()
                    .is_some_and(|service| service.id == id)
        });
        let (Some(node), None) = (rows.next(), rows.next()) else {
            return None;
        };
        let service = node.service.as_ref()?;
        let user = if node.key.starts_with("user/") {
            true
        } else if node.key.starts_with("system/") {
            false
        } else {
            return None;
        };
        Some(mc_magpie::ServiceTarget {
            id,
            name: node.name.clone(),
            user,
            running: service.running,
            pid: (node.pid != 0).then_some(node.pid),
        })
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
            .filter(|&index| self.tree.nodes[index].kind != RowKind::OutsideMemory)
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
        self.scroll_to = None;
        self.reveal_key = Some(key.clone());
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
                    let bytes = |value, state| {
                        mc_core::gpu::format_memory_value(value, state, |value| {
                            to_human_readable_nice(value as f32, &DataType::MemoryBytes)
                        })
                    };
                    Box::new([
                        gpu.usage.text(),
                        gpu.usage.engine_text(),
                        bytes(gpu.memory, gpu.memory_state),
                        bytes(gpu.dedicated, gpu.dedicated_state),
                        bytes(gpu.shared, gpu.shared_state),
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
        if !ui.is_enabled()
            || ui.ctx().egui_wants_keyboard_input()
            || ui.ctx().memory(|m| m.focused().is_some())
        {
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
    fn gpu_memory_cells_mark_partial_and_never_materialize_unknown_zero() {
        use mc_magpie::magpie_types::gpus::TelemetryState;
        let readings = mc_magpie::synthetic_readings(0, 10);
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        let mut gpu = mc_core::gpu::GpuSnapshot::default();
        for (value, state) in [
            (Some(0), TelemetryState::Available),
            (Some(1024), TelemetryState::Partial),
            (Some(0), TelemetryState::Unknown),
            (None, TelemetryState::Partial),
        ] {
            gpu.processes.insert(
                100,
                mc_core::gpu::GpuStats {
                    memory: value,
                    dedicated: value,
                    shared: value,
                    memory_state: state,
                    dedicated_state: state,
                    shared_state: state,
                    ..Default::default()
                },
            );
            table.update(&readings, &gpu);
            let row = table.tree.find_by_key("processes/hlocal/p1/p100").unwrap();
            let expected = match (value, state) {
                (Some(value), TelemetryState::Available) => {
                    to_human_readable_nice(value as f32, &DataType::MemoryBytes)
                }
                (Some(value), TelemetryState::Partial) => format!(
                    "~{}",
                    to_human_readable_nice(value as f32, &DataType::MemoryBytes)
                ),
                _ => "—".into(),
            };
            for column in [
                Column::GpuMemory,
                Column::GpuDedicatedMemory,
                Column::GpuSharedMemory,
            ] {
                assert_eq!(table.cell_text(column, row, true), expected, "{column:?}");
            }
        }
    }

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
    fn disappeared_system_selection_and_pending_reveal_do_not_return() {
        let mut r = mc_magpie::synthetic_readings(0, 10);
        r.outside_memory = Some(Default::default());
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&r, &Default::default());
        let key = table
            .tree
            .nodes
            .iter()
            .find(|row| row.kind == RowKind::OutsideMemory)
            .expect("system row")
            .key
            .clone();
        table.reveal(vec![], key.clone());
        assert_eq!(table.selected.as_deref(), Some(key.as_str()));
        r.outside_memory = None;
        table.update(&r, &Default::default());
        assert_eq!(table.selected, None);
        assert_eq!(table.reveal_key, None);
        r.outside_memory = Some(Default::default());
        table.update(&r, &Default::default());
        assert_eq!(table.selected, None);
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
        use mc_magpie::magpie_types::gpus::TelemetryState;
        let readings = mc_magpie::synthetic_readings(3, 10);
        let mut gpu = mc_core::gpu::GpuSnapshot::default();
        let stats = gpu.processes.entry(100).or_default();
        stats.usage.percent = Some(0.);
        stats.usage.state = TelemetryState::Available;
        stats.dedicated = Some(1024);
        stats.dedicated_state = TelemetryState::Available;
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

        // A retained counter from an unusable observation cannot reuse the
        // earlier measured formatting even if the bytes themselves match.
        gpu.processes.get_mut(&100).unwrap().dedicated_state = TelemetryState::Stale;
        table.update(&readings, &gpu);
        assert!(table.gpu_cells[row][0].get().is_none());
        assert_eq!(table.cell_text(Column::GpuDedicatedMemory, row, false), "—");
        assert!(table.gpu_cells[row][0].get().is_some());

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

// Append to crates/mc-ui/src/table.rs. DTO-level regression for the UI contract.
// No destructive IPC is sent; only command enum and rendered model stats are inspected.
#[cfg(test)]
mod issue22_app_model {
    use super::*;
    use mc_magpie::magpie_types::{
        apps::App,
        processes::{Process, ProcessUsageStats},
    };

    #[test]
    fn report_brave_recovered_root_updates_totals_without_foreign_action_targets() {
        let mut r = mc_magpie::synthetic_readings(0, 10);
        r.running_processes.clear();
        r.running_apps.clear();
        r.process_cgroups.clear();
        let process = |pid, parent, name: &str, children: Vec<u32>, cpu, mem| {
            let exe = format!("/opt/brave-bin/{name}");
            Process {
                pid,
                parent,
                name: name.into(),
                exe: exe.clone(),
                cmd: vec![exe],
                children,
                start_time_ticks: Some(pid.into()),
                usage_stats: ProcessUsageStats {
                    cpu_usage: cpu,
                    memory_usage: mem,
                    ..Default::default()
                },
                ..Default::default()
            }
        };
        r.running_processes = [
            process(1, 0, "systemd", vec![11, 12, 31, 40], 0., 0),
            process(11, 1, "chrome_crashpad_handler", vec![], 1., 100),
            process(12, 1, "chrome_crashpad_handler", vec![], 1., 100),
            process(31, 1, "brave", vec![32, 33], 3., 1000),
            process(32, 31, "brave", vec![], 4., 2000),
            process(33, 31, "brave", vec![], 5., 3000),
            process(40, 1, "unrelated-debug-server", vec![], 9., 9000),
        ]
        .into_iter()
        .map(|p| (p.pid, p))
        .collect();
        for pid in [11, 12] {
            r.process_cgroups
                .insert(pid, "/app.slice/app-brave\\x2dbrowser@test.service".into());
        }
        for pid in [31, 32, 33] {
            r.process_cgroups.insert(
                pid,
                "/app.slice/app-org.chromium.Chromium.slice/app-org.chromium.Chromium-31.scope"
                    .into(),
            );
        }
        r.running_apps.insert(
            "brave-browser".into(),
            App {
                id: "brave-browser".into(),
                name: "Brave".into(),
                command: "/usr/bin/brave".into(),
                pids: vec![11, 12],
            },
        );
        let mut t = TableView::new(TableKind::Apps, &mut Config::default());
        let key = "apps/hlocal/abrave-browser";
        t.update(&r, &Default::default());
        t.selected = Some(key.into());
        let before = t.selected_node().unwrap().branch_usage();
        assert_eq!(before.stats.cpu_usage, 2.);
        assert_eq!(before.stats.memory_usage, 200);
        // Input after the qualified backend supplement: only browser root as new
        // seed, renderer and GPU processes reached through snapshot children.
        r.running_apps
            .get_mut("brave-browser")
            .unwrap()
            .pids
            .push(31);
        t.update(&r, &Default::default());
        t.selected = Some(key.into());
        let after = t.selected_node().unwrap().branch_usage();
        assert_eq!(after.stats.cpu_usage, 14.);
        assert_eq!(after.stats.memory_usage, 6200);
        let mut targets = t.selected_pids();
        targets.sort_unstable();
        assert_eq!(targets, vec![11, 12, 31]);
        assert!(
            t.tree
                .nodes
                .iter()
                .any(|n| n.key.starts_with("processes/") && n.pid == 40)
        );
        assert!(
            !t.tree
                .nodes
                .iter()
                .any(|n| n.key.starts_with(key) && n.pid == 40)
        );
        assert!(t.process_action(Request::TerminateProcesses).is_some());
        assert!(t.process_action(Request::KillProcesses).is_some());
    }
}
