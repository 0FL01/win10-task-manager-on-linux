/* crates/mc-ui/src/win10/processes.rs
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

//! Processes tab: Win10 list with a summary header, heat cells and groups
//! (docs/win10-spec/spec.md, "Processes tab").

use egui::{Align, Color32, Id, Pos2, Rect, Ui, pos2};
use mc_core::config::{Config, SortOrder};
use mc_core::config::{parse_widths, serialize_widths};
use mc_core::i18n::{i18n, n_};
use mc_core::table::{
    Column, RowIcon, RowKind, SYSTEM_SECTION_KEY, Usage, VisibleRow, parse_column_order,
    serialize_column_order,
};
use mc_magpie::Request;

use super::listview::{self, ColumnHeader, HeaderKind, ListState};
use super::paint::{self, Font};
use super::{menu, metrics as m, palette as pal};
use crate::cx::{Command, Cx, Dialog};
use crate::table::TableView;

pub const ROW_H: f32 = 28.;
/// Network column: what the per-process values (TCP socket counters) include
pub const NETWORK_TCP_HINT: &str = n_(
    "Per-process values count TCP traffic of your processes; UDP (such as QUIC) and other users' processes are not visible.",
);
/// Network column while the kernel's socket statistics cannot be read
pub const NETWORK_HINT: &str = n_(
    "Per-process network usage is unavailable: the kernel's socket statistics could not be read. The column total shows all network interfaces.",
);
const NETWORK_LINK_HINT: &str =
    n_("Utilization is relative to the reported local link speed, not your Internet plan's speed.");
const NETWORK_LINK_UNKNOWN_HINT: &str =
    n_("Link utilization is unavailable: no usable link speed data.");
const NAME_W: f32 = 234.;
const VALUE_W: f32 = 72.;
/// The default columns fit the default window
const GPU_ENGINE_W: f32 = 104.;
const GPU_MEMORY_W: f32 = 140.;
const INDENT: f32 = 22.;
/// Own: retain readable names in deeply nested trees.
const TREE_NAME_RESERVE: f32 = 96.;
/// Own design: capacities for the heat of rate columns (100 MB/s disk, 100 Mbit/s network)
const DISK_HEAT_FULL: f32 = 100e6;
const NETWORK_HEAT_FULL: f32 = 12.5e6;

/// Numeric columns the user can show (header context menu), in display order.
const OPTIONAL: [Column; 11] = [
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

pub fn column_title(column: Column) -> String {
    match column {
        Column::Name => i18n("Name"),
        Column::Pid => i18n("PID"),
        Column::Cpu => i18n("CPU"),
        Column::Memory => i18n("Memory"),
        Column::Swap => i18n("Swap"),
        Column::Drive => i18n("Disk"),
        Column::Network => i18n("Network"),
        Column::Gpu => i18n("GPU"),
        Column::GpuEngine => i18n("GPU engine"),
        Column::GpuMemory => i18n("GPU Memory"),
        Column::GpuDedicatedMemory => i18n("Dedicated GPU memory"),
        Column::GpuSharedMemory => i18n("Shared GPU memory"),
    }
}

/// One displayed row (group headers dropped when not grouping).
#[derive(Debug, Clone, Copy)]
struct Row {
    visible: VisibleRow,
    /// Headers of control groups and processes: processes in the section (while searching, the
    /// matching ones). Other rows, the Apps header included: shown children.
    child_count: usize,
    /// During search only a matching individual process may be selected, never its ancestors.
    actionable: bool,
}

#[derive(Default)]
pub struct ProcessesPage {
    list: ListState,
    columns: Vec<Column>,
    rows: Vec<Row>,
    rows_source: usize,
    rows_group: bool,
    filter: String,
    context: Option<(String, Pos2)>,
    header_menu: Option<Pos2>,
    /// Settings the columns were built from (visible, order, widths)
    columns_key: Option<(String, String, String)>,
}

impl ProcessesPage {
    /// Visible columns in the saved order with the saved widths; recomputed only when the
    /// settings change (a resize in progress lives in `list.widths` until it ends).
    fn sync_columns(&mut self, config: &Config) {
        // Unchanged settings: nothing to do (compared in place, no per-frame allocation)
        if let Some((visible, order, widths)) = &self.columns_key
            && !self.columns.is_empty()
            && *visible == config.apps_page_visible_columns
            && *order == config.apps_page_column_order
            && *widths == config.apps_page_column_widths
        {
            return;
        }
        let key = (
            config.apps_page_visible_columns.clone(),
            config.apps_page_column_order.clone(),
            config.apps_page_column_widths.clone(),
        );
        let visible: Vec<Column> = config
            .apps_page_visible_columns
            .split(';')
            .filter_map(Column::from_id)
            .collect();
        let mut columns = vec![Column::Name];
        columns.extend(
            parse_column_order(&key.1)
                .into_iter()
                .filter(|c| *c != Column::Name && visible.contains(c)),
        );
        let saved = parse_widths(&key.2);
        self.list.widths = columns
            .iter()
            .map(|c| {
                saved.get(c.id()).copied().unwrap_or(match c {
                    Column::Name => NAME_W,
                    Column::GpuEngine => GPU_ENGINE_W,
                    Column::GpuDedicatedMemory => GPU_MEMORY_W,
                    Column::GpuMemory | Column::GpuSharedMemory => m::GPU_MEMORY_W,
                    _ => VALUE_W,
                })
            })
            .collect();
        self.columns = columns;
        self.columns_key = Some(key);
    }

    /// Stores a header drop (column order) and finished resizes (widths) in the settings.
    fn save_columns(&self, config: &mut Config, moved: Option<(usize, usize)>, resized: bool) {
        if let Some((from, to)) = moved {
            let mut shown = self.columns.clone();
            listview::apply_move(&mut shown, from, to);
            // Hidden columns keep their relative place after the shown ones
            let mut order = shown;
            for c in parse_column_order(&config.apps_page_column_order) {
                if !order.contains(&c) {
                    order.push(c);
                }
            }
            config.apps_page_column_order = serialize_column_order(&order);
        }
        if resized {
            let mut saved = parse_widths(&config.apps_page_column_widths);
            for (c, w) in self.columns.iter().zip(&self.list.widths) {
                saved.insert(c.id().to_owned(), *w);
            }
            let mut entries: Vec<(&str, f32)> =
                saved.iter().map(|(id, w)| (id.as_str(), *w)).collect();
            entries.sort_by_key(|(id, _)| {
                Column::from_id(id).and_then(|c| Column::ALL.iter().position(|x| *x == c))
            });
            config.apps_page_column_widths = serialize_widths(entries);
        }
    }

    pub(crate) fn clear_popup(&mut self) {
        self.context = None;
        self.header_menu = None;
    }

    /// Walk the full tree in display order, independent of the saved expansion. Retain the
    /// path to a hit, but drop empty branches. An app or control group name also matches
    /// the processes directly in it: it need not be the same as the executable name.
    fn append_matches(
        &mut self,
        table: &TableView,
        index: usize,
        depth: u16,
        query: &str,
        matching_group: bool,
    ) -> bool {
        let node = &table.tree.nodes[index];
        let group = matches!(node.kind, RowKind::App | RowKind::Cgroup)
            && super::fold_table_search(&node.name).contains(query);
        let actionable = node.kind == RowKind::Process
            && node.pid != 0
            && (matching_group
                || super::fold_table_search(&node.name).contains(query)
                || node.pid.to_string().contains(query));
        let at = self.rows.len();
        self.rows.push(Row {
            visible: VisibleRow {
                node: index,
                depth,
                has_children: false, // no expander while filtering
                expanded: true,
            },
            child_count: 0,
            actionable,
        });
        let mut children = node.children.clone();
        table.tree.sort_children(&mut children, &table.options);
        for child in children {
            if self.append_matches(table, child, depth + 1, query, group) {
                self.rows[at].child_count += 1;
            }
        }
        let has_shown_children = self.rows[at].child_count > 0;
        if !actionable && !group && !has_shown_children {
            self.rows.pop();
            return false;
        }
        if node.kind == RowKind::SectionHeader && node.key != "apps" {
            self.rows[at].child_count = self.rows[at..].iter().filter(|r| r.actionable).count();
        }
        // A process whose descendants did not match shows their usage in its own row
        self.rows[at].visible.expanded = has_shown_children;
        true
    }

    /// Processes in a section; the number of children for the Apps header and other rows.
    fn process_count(table: &TableView, index: usize) -> usize {
        let node = &table.tree.nodes[index];
        if node.kind != RowKind::SectionHeader || node.key == "apps" {
            return node.children.len();
        }
        let mut count = 0;
        let mut pending = node.children.clone();
        while let Some(i) = pending.pop() {
            let node = &table.tree.nodes[i];
            count += usize::from(node.kind == RowKind::Process);
            pending.extend_from_slice(&node.children);
        }
        count
    }

    /// Navigation from another tab clears the old search projection before selecting a row.
    /// Doing it afterward would discard the selection and pending scroll in sync_rows.
    pub(crate) fn clear_filter_for_navigation(&mut self, table: &mut TableView, group: bool) {
        self.sync_rows(table, group, "");
    }

    fn sync_rows(&mut self, table: &mut TableView, group: bool, filter: &str) {
        let changed = self.filter != filter;
        if changed {
            filter.clone_into(&mut self.filter);
            self.clear_popup();
            self.list.offset = 0.;
            table.scroll_to = None;
            table.reveal_key = None;
            // The scroll offset also jumps to the first result.
            table.selected = None;
        }
        let dirty = table.rows_dirty;
        table.refresh_rows();
        if !dirty && !changed && self.rows_source == table.rows.len() && self.rows_group == group {
            return;
        }
        self.rows_source = table.rows.len();
        self.rows_group = group;
        self.rows.clear();
        if filter.is_empty() {
            self.rows.extend(table.rows.iter().map(|&visible| Row {
                visible,
                child_count: Self::process_count(table, visible.node),
                actionable: true,
            }));
        } else {
            let query = super::fold_table_search(filter);
            for &root in &table.tree.roots {
                self.append_matches(table, root, 0, &query, false);
            }
            // A snapshot can change a name without changing the PID/key or number of rows.
            if let Some(key) = &table.selected
                && !self
                    .rows
                    .iter()
                    .any(|row| row.actionable && table.tree.nodes[row.visible.node].key == *key)
            {
                table.selected = None;
                self.clear_popup();
            }
        }
        if !group {
            // The System counters are deliberately non-additive. Keep their scope
            // warning visible even when the ordinary process groups are hidden.
            self.rows.retain(|row| {
                let node = &table.tree.nodes[row.visible.node];
                node.kind != RowKind::SectionHeader || node.key == SYSTEM_SECTION_KEY
            });
        }
    }

    /// Resolve a navigation key against the rows actually drawn after any new readings.
    fn pending_scroll(&self, table: &mut TableView) -> Option<usize> {
        if let Some(key) = table.reveal_key.take() {
            table.scroll_to = None;
            return self
                .rows
                .iter()
                .position(|row| table.tree.nodes[row.visible.node].key == key);
        }
        let index = table.scroll_to.take()?;
        let source = table.rows.get(index)?;
        self.rows
            .iter()
            .position(|row| row.visible.node == source.node)
    }

    /// Share that colours a cell; `None` for text columns. An unknown value (a dash) has the
    /// lightest colour, the same in every column.
    fn heat_percent(table: &TableView, column: Column, usage: &Usage) -> Option<f32> {
        let Usage { stats: s, gpu } = usage;
        let share = |v: f64, total: u64| {
            if total == 0 {
                0.
            } else {
                (v * 100. / total as f64) as f32
            }
        };
        let known_share = |v: Option<u64>, total: Option<u64>| {
            v.zip(total).map_or(0., |(v, total)| share(v as f64, total))
        };
        Some(match column {
            Column::Cpu => s.cpu_usage,
            Column::Memory => share(s.memory_usage as f64, table.mem_total),
            Column::Swap => share(s.swap_usage as f64, table.swap_total),
            Column::Drive => s.disk_usage * 100. / DISK_HEAT_FULL,
            Column::Network => s.network_usage * 100. / NETWORK_HEAT_FULL,
            Column::Gpu => gpu.usage.percent.unwrap_or(0.),
            Column::GpuMemory => known_share(gpu.memory, table.gpu_mem_total),
            Column::GpuDedicatedMemory => known_share(gpu.dedicated, table.gpu_dedicated_total),
            Column::GpuSharedMemory => known_share(gpu.shared, table.gpu_shared_total),
            Column::Name | Column::Pid | Column::GpuEngine => return None,
        })
    }

    fn summary(table: &TableView, column: Column) -> (Option<String>, bool) {
        let t = &table.totals;
        let pct = |v: f32| (Some(format!("{}%", v.round() as u32)), v >= 90.);
        match column {
            Column::Cpu => pct(t.cpu_percent),
            Column::Memory => pct(t.memory_percent),
            Column::Swap => pct(t.swap_percent),
            Column::Drive => pct(t.drive_percent),
            Column::Gpu => (
                Some(table.gpu_summary.clone()),
                t.gpu_percent.is_some_and(|v| v >= 90.),
            ),
            Column::GpuMemory => t
                .gpu_memory_percent
                .map(pct)
                .unwrap_or((Some("—".into()), false)),
            Column::GpuDedicatedMemory => t
                .gpu_dedicated_percent
                .map(pct)
                .unwrap_or((Some("—".into()), false)),
            // System-wide; unknown capacity is not zero or a throughput summary.
            Column::Network => t
                .system_network_capacity_bytes_ps
                .map(|capacity| pct((t.system_network_bytes_ps / capacity * 100.).clamp(0., 100.)))
                .unwrap_or((Some("—".into()), false)),
            Column::Name | Column::Pid | Column::GpuEngine | Column::GpuSharedMemory => {
                (None, false)
            }
        }
    }

    fn cell_text(table: &TableView, column: Column, node_index: usize, expanded: bool) -> String {
        let node = &table.tree.nodes[node_index];
        match column {
            Column::Pid if node.kind != RowKind::Process => String::new(),
            Column::Name => node.name.clone(),
            _ if node.memory_only && column != Column::Memory => "—".into(),
            _ if node.usage_is_in_children(expanded) => "—".into(),
            Column::Cpu => {
                let v = node.shown_usage(expanded).stats.cpu_usage;
                if v < 0.05 {
                    "0%".into()
                } else {
                    format!("{v:.1}%")
                }
            }
            // The machine row has a separate host-interface measurement. Never
            // hide it just because the per-PID TCP observation is unavailable.
            Column::Network
                if node.kind == RowKind::OutsideMemory && node.icon == RowIcon::Computer =>
            {
                if table.totals.system_network_observed {
                    table.cell_text(column, node_index, expanded)
                } else {
                    "—".into()
                }
            }
            // Per-process network data unavailable (no capture permissions)
            Column::Network if table.hide_network => "—".into(),
            _ => table.cell_text(column, node_index, expanded),
        }
    }

    /// Draws the tab into `content` (between the tab strip and the footer).
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        cx: &mut Cx,
        table: &mut TableView,
        content: Rect,
        filter: Option<&str>,
    ) {
        self.sync_columns(cx.config);
        let group = cx.config.apps_page_group_by_type;
        let filter = filter.unwrap_or_default().trim();
        self.sync_rows(table, group, filter);
        // TableView navigation follows the unfiltered expansion, not this projection.
        if filter.is_empty() {
            table.handle_keys(ui);
        }
        let horizontal = listview::horizontal_scrollbar(ui, content, &mut self.list);

        let header_rect = Rect::from_min_max(
            content.min,
            pos2(
                content.right() - m::SCROLLBAR_W,
                content.top() + HeaderKind::Summary.height(),
            ),
        );
        let body = Rect::from_min_max(
            pos2(content.left(), header_rect.bottom() + 1.),
            pos2(
                content.right() - m::SCROLLBAR_W,
                content.bottom() - horizontal,
            ),
        );
        let track = Rect::from_min_max(
            pos2(body.right(), body.top()),
            pos2(content.right(), body.bottom()),
        );
        paint::hline(
            ui.painter(),
            content.left(),
            content.right() - 1.,
            header_rect.bottom(),
            pal::LIST_FRAME,
        );

        // Header
        let headers: Vec<ColumnHeader> = self
            .columns
            .iter()
            .map(|&c| {
                let (summary, alert) = Self::summary(table, c);
                ColumnHeader {
                    title: column_title(c),
                    summary,
                    align: if matches!(c, Column::Name | Column::GpuEngine) {
                        Align::Min
                    } else {
                        Align::Max
                    },
                    sort: if table.options.sort_column == Some(c) {
                        table.options.sort_order
                    } else {
                        SortOrder::None
                    },
                    alert,
                }
            })
            .collect();
        let response = listview::header(
            ui,
            header_rect,
            HeaderKind::Summary,
            &headers,
            &mut self.list,
        );
        if let Some(i) = response.clicked {
            let column = self.columns[i];
            let first = if column == Column::Name {
                SortOrder::Ascending
            } else {
                SortOrder::Descending
            };
            table.sort_by_starting(column, first, cx.config);
        }
        if let Some(pos) = response.context_menu {
            self.header_menu = Some(pos);
        }
        if response.moved.is_some() || response.resized {
            self.save_columns(cx.config, response.moved, response.resized);
        }
        if let Some(i) = self.columns.iter().position(|c| *c == Column::Network) {
            let (x0, sep) = self.list.columns(content.left())[i];
            let cell =
                Rect::from_min_max(pos2(x0, header_rect.top()), pos2(sep, header_rect.bottom()));
            let rate = mc_core::format::to_human_readable_nice(
                table.totals.system_network_bytes_ps,
                &mc_core::format::DataType::NetworkBytesPerSecond,
            );
            let mut tip = mc_core::i18n::i18n_f("All network interfaces: {}", &[&rate]);
            tip = format!("{tip}\n\n{}", i18n(NETWORK_LINK_HINT));
            if table.totals.system_network_capacity_bytes_ps.is_none() {
                tip = format!("{tip}\n\n{}", i18n(NETWORK_LINK_UNKNOWN_HINT));
            }
            if table.hide_network {
                tip = format!("{tip}\n\n{}", i18n(NETWORK_HINT));
            } else {
                tip = format!("{tip}\n\n{}", i18n(NETWORK_TCP_HINT));
            }
            ui.interact(
                cell.intersect(header_rect),
                Id::new("network-header-tip"),
                egui::Sense::hover(),
            )
            .on_hover_text(tip);
        }
        if let Some(i) = self.columns.iter().position(|c| *c == Column::Gpu) {
            let (x0, sep) = self.list.columns(content.left())[i];
            let cell =
                Rect::from_min_max(pos2(x0, header_rect.top()), pos2(sep, header_rect.bottom()))
                    .intersect(header_rect);
            if cell.is_positive() {
                ui.interact(cell, Id::new("gpu-header-tip"), egui::Sense::hover())
                    .on_hover_text(table.gpu_usage.tooltip());
            }
        }

        // Rows
        self.sync_rows(table, group, filter);
        let count = self.rows.len();
        if let Some(row) = self.pending_scroll(table) {
            self.list.scroll_to_row(row, ROW_H, body.height());
        }
        listview::scrollbar(
            ui,
            track,
            &mut self.list,
            ROW_H,
            count as f32 * ROW_H,
            body.height(),
        );
        let (range, rows) = listview::rows(
            ui,
            Id::new("processes-rows"),
            body,
            &mut self.list,
            ROW_H,
            count,
        );
        let painter = ui.painter().with_clip_rect(body);
        let spans = self.list.columns(content.left());
        let selected = table.selected.clone();

        let mut toggle = None;
        for index in range {
            let row = self.rows[index];
            let node = &table.tree.nodes[row.visible.node];
            let top = listview::row_top(body, &self.list, ROW_H, index);
            let bottom = top + ROW_H - 1.;
            let is_selected = selected.as_deref() == Some(node.key.as_str());
            let highlight = if is_selected {
                Some(pal::SELECTION)
            } else if row.actionable && rows.hovered == Some(index) {
                Some(pal::HOVER)
            } else {
                None
            };
            if let Some(color) = highlight {
                paint::fill(&painter, body.left(), top, body.right() - 1., bottom, color);
            }

            if node.kind == RowKind::SectionHeader {
                // "System" holds no processes to count
                let label = if node.key == SYSTEM_SECTION_KEY {
                    node.name.clone()
                } else {
                    format!("{} ({})", node.name, row.child_count)
                };
                paint::text(
                    &painter,
                    body.left() + 8.,
                    top + 9.,
                    &label,
                    Font::Body,
                    pal::GROUP_TEXT,
                    Align::Min,
                );
                continue;
            }

            let usage = node.shown_usage(row.visible.expanded);
            for (i, &column) in self.columns.iter().enumerate() {
                let (x0, sep) = spans[i];
                if let Some(percent) = Self::heat_percent(table, column, usage) {
                    if highlight.is_none() {
                        paint::fill(&painter, x0, top, sep - 1., bottom, heat(percent));
                    }
                    paint::vline(&painter, sep, top, bottom, pal::HEAT_SEPARATOR);
                    if i > 0 && Self::heat_percent(table, self.columns[i - 1], usage).is_none() {
                        paint::vline(&painter, x0 - 1., top, bottom, pal::HEAT_SEPARATOR);
                    }
                }
                if column == Column::Name {
                    // Deep process/cgroup trees must keep their names and expanders
                    // inside the Name column, not disappear into the numeric cells.
                    // The normal name origin and trailing padding consume 52 + 6 points.
                    let indent = (row.visible.depth.saturating_sub(1) as f32 * INDENT)
                        .min((sep - x0 - 58. - TREE_NAME_RESERVE).max(0.));
                    let name_rect = Rect::from_min_max(pos2(x0, top), pos2(sep - 1., bottom + 1.))
                        .intersect(body);
                    let cell = painter.with_clip_rect(name_rect);
                    if row.visible.has_children {
                        let ex = x0 + 10. + indent;
                        expander(&cell, ex, top, row.visible.expanded);
                        if rows.clicked == Some(index)
                            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| {
                                p.x >= x0 && p.x < sep && p.x >= ex - 4. && p.x <= ex + 12.
                            })
                        {
                            toggle = Some(node.key.clone());
                        }
                    }
                    let icon_rect = Rect::from_min_size(
                        pos2(x0 + 29. + indent, top + 6.),
                        egui::vec2(16., 16.),
                    );
                    row_icon(&cell, ui.ctx(), cx, &node.icon, icon_rect);
                    let name_x = x0 + 52. + indent;
                    let name = paint::elide(&painter, &node.name, Font::Body, sep - 6. - name_x);
                    paint::text(
                        &cell,
                        name_x,
                        top + 9.,
                        &name,
                        Font::Body,
                        if row.actionable {
                            pal::TEXT
                        } else {
                            pal::DISABLED_TEXT
                        },
                        Align::Min,
                    );
                    // Keep the measured Name width: the longer, non-additive System
                    // labels remain readable in full without changing other rows' geometry.
                    if node.kind == RowKind::OutsideMemory
                        && name != node.name
                        && name_rect.is_positive()
                        && ui.rect_contains_pointer(name_rect)
                    {
                        ui.interact(
                            name_rect,
                            Id::new((&node.key, "memory-name-tip")),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(node.name.as_str());
                    }
                } else {
                    let text =
                        Self::cell_text(table, column, row.visible.node, row.visible.expanded);
                    let rect =
                        Rect::from_min_max(pos2(x0, top), pos2(sep, bottom + 1.)).intersect(body);
                    let cell = painter.with_clip_rect(rect);
                    let align = if column == Column::GpuEngine {
                        Align::Min
                    } else {
                        Align::Max
                    };
                    let text = paint::elide(&cell, &text, Font::Body, sep - x0 - 10.);
                    paint::text(
                        &cell,
                        if align == Align::Min {
                            x0 + 8.
                        } else {
                            sep - 5.
                        },
                        top + 9.,
                        &text,
                        Font::Body,
                        pal::TEXT,
                        align,
                    );
                    if rect.is_positive()
                        && !node.usage_is_in_children(row.visible.expanded)
                        && !node.memory_only
                        && ui.rect_contains_pointer(rect)
                    {
                        let tooltip = match column {
                            Column::Gpu | Column::GpuEngine => Some(usage.gpu.usage.tooltip()),
                            Column::GpuMemory => {
                                Some(usage.gpu.memory_tooltip(usage.gpu.memory_state))
                            }
                            Column::GpuDedicatedMemory => {
                                Some(mc_core::gpu::state_reason(usage.gpu.dedicated_state))
                            }
                            Column::GpuSharedMemory => {
                                Some(mc_core::gpu::state_reason(usage.gpu.shared_state))
                            }
                            _ => None,
                        };
                        if let Some(tooltip) = tooltip {
                            ui.interact(
                                rect,
                                Id::new((&node.key, column.id(), "gpu-tip")),
                                egui::Sense::hover(),
                            )
                            .on_hover_text(tooltip);
                        }
                    }
                }
            }
        }

        if let Some(index) = rows
            .clicked
            .or(rows.double_clicked)
            .or(rows.context_menu.map(|(i, _)| i))
        {
            let row = self.rows[index];
            table.selected = row
                .actionable
                .then(|| table.tree.nodes[row.visible.node].key.clone());
            self.context = None;
        }
        if let Some(index) = rows.double_clicked
            && self.rows[index].actionable
        {
            let node = &table.tree.nodes[self.rows[index].visible.node];
            if self.rows[index].visible.has_children {
                // On a value: down to who uses it. On the name: this row alone
                let column = ui
                    .input(|i| i.pointer.interact_pos())
                    .and_then(|at| spans.iter().position(|&(x0, x1)| at.x >= x0 && at.x < x1))
                    .map(|column| self.columns[column]);
                let key = node.key.clone();
                let found = filter.is_empty()
                    && column.is_some_and(|column| table.open_largest_user(&key, column));
                if !found {
                    toggle = Some(key);
                }
            } else if node.kind != RowKind::OutsideMemory {
                cx.send(Command::OpenDialog(Dialog::ProcessDetails(
                    node.key.clone(),
                )));
            }
        }
        if let Some(key) = toggle {
            let expanded = self
                .rows
                .iter()
                .any(|r| table.tree.nodes[r.visible.node].key == key && r.visible.expanded);
            table.set_expanded(&key, !expanded);
        }
        if let Some((_, pos)) = rows.context_menu {
            self.context = table.selected.clone().map(|key| (key, pos));
        }

        self.row_menu(ui, cx, table, !filter.is_empty());
        self.columns_menu(ui, cx);
    }

    fn row_menu(&mut self, ui: &mut Ui, cx: &mut Cx, table: &mut TableView, filtering: bool) {
        let Some((key, pos)) = self.context.clone() else {
            return;
        };
        // The menu and End task/Kill must refer to the same selection.
        let Some(node) = table.selected_node().filter(|n| n.key == key) else {
            self.context = None;
            return;
        };
        let has_children = !filtering && !node.children.is_empty();
        let expanded = self
            .rows
            .iter()
            .any(|r| table.tree.nodes[r.visible.node].key == key && r.visible.expanded);
        let is_section = node.kind == RowKind::SectionHeader;
        let has_properties = node.kind != RowKind::OutsideMemory;
        if !has_properties && !has_children {
            self.context = None;
            return;
        }
        let service = node.linked_service.clone();
        // Keep all UI entry points in agreement with the actual action guard.
        let can_end = table.can_process_action();
        let mut open = true;
        menu::context(ui, Id::new("processes-row-menu"), pos, &mut open, |ui| {
            if has_children
                && menu::item(
                    ui,
                    &i18n(if expanded { "Collapse" } else { "Expand" }),
                    "",
                    true,
                )
            {
                table.set_expanded(&key, !expanded);
            }
            if !is_section && has_properties {
                if has_children {
                    menu::separator(ui);
                }
                if menu::item(ui, &i18n("End task"), "Del", can_end) {
                    cx.commands
                        .extend(table.process_action(Request::TerminateProcesses));
                }
                if menu::item(ui, &i18n("Kill"), "", can_end) {
                    cx.commands
                        .extend(table.process_action(Request::KillProcesses));
                }
                let swap_in = cx
                    .swap_in_available
                    .then(|| table.swap_in_request(&key, expanded))
                    .flatten();
                if menu::item(
                    ui,
                    &i18n("Return from swap to memory"),
                    "",
                    swap_in.is_some(),
                ) && let Some(request) = swap_in
                {
                    cx.send(Command::SwapIn(request));
                }
                menu::separator(ui);
                if menu::item(ui, &i18n("Go to service"), "", service.is_some())
                    && let Some(service) = service.clone()
                {
                    cx.send(Command::GoToService(service));
                }
                if menu::item(ui, &i18n("Properties"), "", has_properties) {
                    cx.send(Command::OpenDialog(Dialog::ProcessDetails(key.clone())));
                }
            }
        });
        if !open {
            self.context = None;
        }
    }

    fn columns_menu(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(pos) = self.header_menu else {
            return;
        };
        let mut open = true;
        let config = &mut *cx.config;
        menu::context(
            ui,
            Id::new("processes-columns-menu"),
            pos,
            &mut open,
            |ui| {
                for column in OPTIONAL {
                    let shown = self.columns.contains(&column);
                    if menu::check(ui, &column_title(column), shown) {
                        let mut visible: Vec<Column> = self
                            .columns
                            .iter()
                            .copied()
                            .filter(|c| *c != Column::Name)
                            .collect();
                        if shown {
                            visible.retain(|c| *c != column);
                        } else {
                            visible.push(column);
                        }
                        config.apps_page_visible_columns = serialize_column_order(&visible);
                    }
                }
            },
        );
        if !open {
            self.header_menu = None;
        }
    }
}

/// Heat colour of a cell from the share of its column's capacity (own levels above "low").
pub fn heat(percent: f32) -> Color32 {
    if percent <= 0. {
        pal::HEAT_ZERO
    } else if percent < 5. {
        pal::HEAT_LOW
    } else if percent < 20. {
        pal::HEAT_LEVELS[0]
    } else if percent < 50. {
        pal::HEAT_LEVELS[1]
    } else if percent < 80. {
        pal::HEAT_LEVELS[2]
    } else {
        pal::HEAT_LEVELS[3]
    }
}

/// Group expander: `>` 5×9 when collapsed, `v` 9×5 when expanded (`#a6a6a6`).
fn expander(painter: &egui::Painter, x: f32, top: f32, expanded: bool) {
    let (at, direction) = if expanded {
        ((x - 2., top + 11.), paint::Direction::Down)
    } else {
        ((x + 1., top + 9.), paint::Direction::Right)
    };
    paint::chevron(painter, at, 9., 1., direction, pal::EXPANDER);
}

/// Paints a row icon: app icons come from the icon theme; control groups and other processes
/// get our own glyphs.
pub fn row_icon(
    painter: &egui::Painter,
    ctx: &egui::Context,
    cx: &mut Cx,
    icon: &RowIcon,
    rect: Rect,
) {
    let texture = match icon {
        RowIcon::App(id) => cx.icons.app(ctx, id, rect.width()).map(|t| t.id()),
        _ => None,
    };
    match (texture, icon) {
        (Some(id), _) => {
            painter.image(
                id,
                rect,
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        (None, RowIcon::None) => {}
        (None, RowIcon::Cgroup) => cgroup_glyph(painter, rect),
        (None, RowIcon::Service(_)) => super::flatlist::service_glyph(painter, rect),
        (None, RowIcon::Kernel) => kernel_glyph(painter, rect, pal::KERNEL_BORDER),
        (None, RowIcon::Computer) => computer_glyph(painter, rect),
        (None, RowIcon::Memory) => memory_glyph(painter, rect),
        (None, RowIcon::ServiceProcess) => service_process_glyph(painter, rect),
        (None, _) => process_glyph(painter, rect),
    }
}

/// Geometry of the kernel glyph, a chip with three pins on each side, in whole physical pixels
/// from its corner. `unit`: physical pixels per step of the 16×16 grid.
struct KernelGlyph {
    line: f32,
    pin: f32,
    gap: f32,
}

impl KernelGlyph {
    const PINS: usize = 3;

    fn new(unit: f32) -> Self {
        let line = unit.round();
        let pin = (1.5 * unit).round();
        let pins = Self::PINS as f32;
        // Equal gaps between the pins and to the corners decide the size
        let gap = (((16. * unit).floor() - 2. * pin - pins * line) / (pins + 1.)).floor();
        Self { line, pin, gap }
    }

    fn body(&self) -> f32 {
        let pins = Self::PINS as f32;
        pins * self.line + (pins + 1.) * self.gap
    }

    fn size(&self) -> f32 {
        self.body() + 2. * self.pin
    }

    /// Offset of a pin along its side
    fn pin_at(&self, index: usize) -> f32 {
        self.pin + self.gap + index as f32 * (self.line + self.gap)
    }
}

/// Paints the kernel glyph.
pub fn kernel_glyph(painter: &egui::Painter, rect: Rect, die_color: egui::Color32) {
    let ppp = painter.ctx().pixels_per_point();
    let glyph = KernelGlyph::new(rect.width() * ppp / 16.);
    let size = glyph.size();
    let origin = (rect.min.to_vec2() * ppp).round()
        + egui::Vec2::splat(((rect.width() * ppp - size) / 2.).round());
    // Not `rect_filled`: egui makes lines one pixel high two pixels high
    let fill = |x: f32, y: f32, w: f32, h: f32, color| {
        let (x, y) = (origin.x + x, origin.y + y);
        let color = pal::resolve(painter.ctx(), color);
        paint::mesh_rect(painter, x, y, x + w, y + h, color);
    };
    let (line, pin, body) = (glyph.line, glyph.pin, glyph.body());
    for index in 0..KernelGlyph::PINS {
        let at = glyph.pin_at(index);
        for far in [0., pin + body] {
            fill(at, far, line, pin, pal::KERNEL_BORDER);
            fill(far, at, pin, line, pal::KERNEL_BORDER);
        }
    }
    fill(pin, pin, body, body, pal::KERNEL_BORDER);
    let inner = body - 2. * line;
    fill(pin + line, pin + line, inner, inner, pal::KERNEL_FILL);
    let inset = line + glyph.gap;
    let die = body - 2. * inset;
    fill(pin + inset, pin + inset, die, die, die_color);
}

/// A memory module: board with chips and contacts, in whole physical pixels.
fn memory_glyph(painter: &egui::Painter, rect: Rect) {
    let ppp = painter.ctx().pixels_per_point();
    let unit = rect.width() * ppp / 16.;
    let line = unit.round().max(1.);
    let origin = (rect.min.to_vec2() * ppp).round();
    let fill = |x: f32, y: f32, w: f32, h: f32, color| {
        let (x, y) = (origin.x + x, origin.y + y);
        paint::mesh_rect(painter, x, y, x + w, y + h, color);
    };
    // Four chips with equal gaps decide the width
    let chip = (2. * unit).round();
    let width = 4. * chip + 5. * line + 2. * line;
    let left = ((16. * unit - width) / 2.).floor();
    let top = (4. * unit).round();
    let height = (7. * unit).round();
    fill(
        left,
        top,
        width,
        height,
        Color32::from_rgb(0x4a, 0x7c, 0xb5),
    );
    fill(
        left + line,
        top + line,
        width - 2. * line,
        height - 2. * line,
        Color32::WHITE,
    );
    for i in 0..4 {
        let x = left + 2. * line + i as f32 * (chip + line);
        fill(
            x,
            top + 2. * line,
            chip,
            height - 4. * line,
            Color32::from_rgb(0x4a, 0x7c, 0xb5),
        );
        fill(
            x,
            top + height,
            chip,
            (1.5 * unit).round(),
            Color32::from_rgb(0x4a, 0x7c, 0xb5),
        );
    }
}

/// Frame and body of the process glyph (left, top, right, bottom) in whole physical pixels from
/// its corner, so that the borders are equally thick in every row at fractional scales.
/// `unit`: physical pixels per step of the 16×16 grid.
fn process_glyph_rects(unit: f32) -> [(f32, f32, f32, f32); 2] {
    let line = unit.round().max(1.);
    let edge = |v: f32| (v * unit).round();
    let (left, top, right, bottom) = (edge(1.), edge(2.), edge(15.), edge(14.));
    [
        (left, top, right, bottom),
        (left + line, top + edge(3.), right - line, bottom - line),
    ]
}

/// Own glyph of the whole machine: a monitor on its stand, in whole physical pixels.
pub fn computer_glyph(painter: &egui::Painter, rect: Rect) {
    let scale = painter.pixels_per_point();
    let k = (rect.width() / 16.).floor().max(1.);
    let (x, y) = ((rect.left() * scale).round(), (rect.top() * scale).round());
    let colors = [
        pal::KERNEL_BORDER,
        pal::KERNEL_FILL,
        pal::KERNEL_BORDER,
        pal::KERNEL_BORDER,
    ];
    for ((x0, y0, x1, y1), color) in computer_glyph_rects(k * scale).into_iter().zip(colors) {
        let color = pal::resolve(painter.ctx(), color);
        paint::mesh_rect(painter, x + x0, y + y0, x + x1, y + y1, color);
    }
}

/// Case, screen, neck and foot of the monitor (left, top, right, bottom), centred on each other.
/// `unit`: physical pixels per step of the 16×16 grid.
fn computer_glyph_rects(unit: f32) -> [(f32, f32, f32, f32); 4] {
    let line = unit.round().max(1.);
    let edge = |v: f32| (v * unit).round();
    let (left, top, right) = (edge(1.), edge(2.), edge(15.));
    let width = right - left;
    // As odd or even as the case, so that both sides stay equal
    let centred = |steps: f32| {
        let like = width % 2.;
        let part = like + 2. * ((steps * unit - like) / 2.).round();
        let start = left + (width - part) / 2.;
        (start, start + part)
    };
    let (neck, foot) = (centred(3.), centred(8.));
    let (case_bottom, foot_bottom) = (edge(12.), edge(14.).max(edge(12.) + 2. * line));
    [
        (left, top, right, case_bottom),
        (left + line, top + line, right - line, case_bottom - line),
        (neck.0, case_bottom, neck.1, foot_bottom - line),
        (foot.0, foot_bottom - line, foot.1, foot_bottom),
    ]
}

/// Own generic process glyph: a small window.
pub fn process_glyph(painter: &egui::Painter, rect: Rect) {
    let scale = painter.pixels_per_point();
    let k = (rect.width() / 16.).floor().max(1.);
    let (x, y) = ((rect.left() * scale).round(), (rect.top() * scale).round());
    let colors = [Color32::from_rgb(0x4a, 0x7c, 0xb5), pal::WHITE];
    for ((x0, y0, x1, y1), color) in process_glyph_rects(k * scale).into_iter().zip(colors) {
        let color = pal::resolve(painter.ctx(), color);
        paint::mesh_rect(painter, x + x0, y + y0, x + x1, y + y1, color);
    }
}

/// Own glyph of a process that belongs to a service: the window with a gear in it.
pub fn service_process_glyph(painter: &egui::Painter, rect: Rect) {
    process_glyph(painter, rect);
    let scale = painter.pixels_per_point();
    let k = (rect.width() / 16.).floor().max(1.);
    let [_, body] = process_glyph_rects(k * scale);
    let corner = (rect.min.to_vec2() * scale).round();
    let center = corner + egui::vec2(body.0 + body.2, body.1 + body.3) / 2.;
    super::flatlist::small_gear(painter, (center / scale).to_pos2(), k);
}

/// Control group glyph in whole physical pixels from its corner. At fractional scales blocks
/// placed on the 16×16 grid would blur differently and look unequal.
#[derive(Debug, PartialEq)]
struct CgroupGlyph {
    /// Side of every block
    block: f32,
    /// Thickness of borders and joining lines
    line: f32,
    /// Corners of the upper and the two lower blocks
    blocks: [(f32, f32); 3],
    /// Joining lines: left, top, right, bottom
    lines: [(f32, f32, f32, f32); 4],
}

impl CgroupGlyph {
    /// `unit`: physical pixels per step of the 16×16 grid.
    fn new(unit: f32) -> Self {
        // The nearest whole number that is as odd or even as `like`, so that halves stay whole
        let nearest = |value: f32, like: f32| like + 2. * ((value - like) / 2.).round();
        let line = unit.round().max(1.);
        let block = nearest(5. * unit, line);
        let gap = nearest(3. * unit, block);
        let drop = nearest(4. * unit, line);
        let left = ((16. * unit - 2. * block - gap) / 2.).floor().max(0.);
        let top = unit.floor();
        let right = left + block + gap;
        let middle = (left + right) / 2.;
        let low = top + block + drop;
        let bar = top + block + (drop - line) / 2.;
        let stem = (block - line) / 2.;
        let (l, m, r) = (left + stem, middle + stem, right + stem);
        Self {
            block,
            line,
            blocks: [(middle, top), (left, low), (right, low)],
            lines: [
                (m, top + block, m + line, bar),
                (l, bar, r + line, bar + line),
                (l, bar + line, l + line, low),
                (r, bar + line, r + line, low),
            ],
        }
    }
}

/// Own control group glyph: a block with two blocks below it, joined by lines. Light blocks
/// with a thin border, slightly rounded, over a soft shadow.
pub fn cgroup_glyph(painter: &egui::Painter, rect: Rect) {
    let scale = painter.pixels_per_point();
    let k = (rect.width() / 16.).floor().max(1.);
    let glyph = CgroupGlyph::new(k * scale);
    let origin = (rect.min.to_vec2() * scale).round();
    let at = |x: f32, y: f32| ((origin + egui::vec2(x, y)) / scale).to_pos2();
    let border = pal::CGROUP_BORDER;
    for (x0, y0, x1, y1) in glyph.lines {
        let (x, y) = (origin.x, origin.y);
        paint::mesh_rect(painter, x + x0, y + y0, x + x1, y + y1, border);
    }
    for (x, y) in glyph.blocks {
        let block = Rect::from_min_max(at(x, y), at(x + glyph.block, y + glyph.block));
        let shadow = egui::Shadow {
            offset: [0, k as i8],
            blur: 2 * k as u8,
            spread: 0,
            color: Color32::from_black_alpha(50),
        };
        painter.add(shadow.as_shape(block, k));
        painter.rect(
            block,
            k,
            pal::CGROUP_FILL,
            egui::Stroke::new(glyph.line / scale, border),
            egui::StrokeKind::Inside,
        );
    }
}

/// Row height of the compact ("Fewer details") app list (own design).
pub const COMPACT_ROW_H: f32 = 24.;

impl ProcessesPage {
    /// "Fewer details": a plain list of running apps.
    pub fn compact_ui(&mut self, ui: &mut Ui, cx: &mut Cx, table: &mut TableView, content: Rect) {
        let apps: Vec<usize> = table
            .tree
            .find_by_key("apps")
            .map(|header| table.tree.nodes[header].children.clone())
            .unwrap_or_default();
        let mut apps = apps;
        apps.sort_by_key(|&i| table.tree.nodes[i].name.to_lowercase());

        let body = Rect::from_min_max(
            pos2(content.left(), content.top() + 1.),
            pos2(content.right() - m::SCROLLBAR_W, content.bottom()),
        );
        let track = Rect::from_min_max(pos2(body.right(), body.top()), content.max);
        let count = apps.len();
        listview::scrollbar(
            ui,
            track,
            &mut self.list,
            COMPACT_ROW_H,
            count as f32 * COMPACT_ROW_H,
            body.height(),
        );
        let (range, rows) = listview::rows(
            ui,
            Id::new("compact-rows"),
            body,
            &mut self.list,
            COMPACT_ROW_H,
            count,
        );
        let painter = ui.painter().with_clip_rect(body);
        for index in range {
            let node = &table.tree.nodes[apps[index]];
            let top = listview::row_top(body, &self.list, COMPACT_ROW_H, index);
            if table.selected.as_deref() == Some(node.key.as_str()) {
                paint::fill(
                    &painter,
                    body.left(),
                    top,
                    body.right() - 1.,
                    top + COMPACT_ROW_H - 1.,
                    pal::SELECTION,
                );
            } else if rows.hovered == Some(index) {
                paint::fill(
                    &painter,
                    body.left(),
                    top,
                    body.right() - 1.,
                    top + COMPACT_ROW_H - 1.,
                    pal::HOVER,
                );
            }
            let icon = Rect::from_min_size(pos2(body.left() + 8., top + 4.), egui::vec2(16., 16.));
            row_icon(&painter, ui.ctx(), cx, &node.icon, icon);
            paint::text(
                &painter,
                body.left() + 32.,
                top + 7.,
                &node.name,
                Font::Body,
                pal::TEXT,
                Align::Min,
            );
        }
        if let Some(index) = rows.clicked.or(rows.context_menu.map(|(i, _)| i)) {
            table.selected = Some(table.tree.nodes[apps[index]].key.clone());
        }
        if let Some((index, pos)) = rows.context_menu {
            self.context = Some((table.tree.nodes[apps[index]].key.clone(), pos));
        }
        self.row_menu(ui, cx, table, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::TableKind;

    #[test]
    fn cgroup_glyph_is_symmetric_in_whole_pixels_at_any_scale() {
        for percent in (100..=400).step_by(5) {
            let unit = percent as f32 / 100.;
            let g = CgroupGlyph::new(unit);
            let [(mx, my), (lx, ly), (rx, ry)] = g.blocks;
            assert_eq!(ly, ry, "{unit}");
            assert_eq!(mx - lx, rx - mx, "{unit}");
            assert!(rx > lx + g.block && ly > my + g.block, "{unit}: {g:?}");
            assert!(rx + g.block <= (16. * unit).ceil(), "{unit}: {g:?}");
            assert!(ly + g.block <= (16. * unit).ceil(), "{unit}: {g:?}");
            let numbers = g.blocks.iter().flat_map(|&(x, y)| [x, y]);
            let lines = g.lines.iter().flat_map(|&(a, b, c, d)| [a, b, c, d]);
            for value in numbers.chain(lines).chain([g.block, g.line]) {
                assert_eq!(value.fract(), 0., "{unit}: {g:?}");
            }
            for &(x0, y0, x1, y1) in &g.lines {
                assert!(x1 > x0 && y1 > y0, "{unit}: {g:?}");
            }
            // The stem leaves the upper block at its middle
            assert_eq!(g.lines[0].0 - mx, mx + g.block - g.lines[0].2, "{unit}");
        }
    }

    #[test]
    fn kernel_glyph_is_symmetric_in_whole_pixels_at_any_scale() {
        for percent in (100..=400).step_by(5) {
            let unit = percent as f32 / 100.;
            let g = KernelGlyph::new(unit);
            for value in [g.line, g.pin, g.gap] {
                assert_eq!(value.fract(), 0., "{unit}");
                assert!(value >= 1., "{unit}");
            }
            assert!(g.size() <= 16. * unit, "{unit}");
            let last = g.pin_at(KernelGlyph::PINS - 1) + g.line;
            assert_eq!(g.pin_at(0), g.size() - last, "{unit}");
            assert!(g.body() > 2. * (g.line + g.gap), "{unit}: core");
        }
    }

    #[test]
    fn computer_glyph_is_symmetric_in_whole_pixels_at_any_scale() {
        for percent in (100..=400).step_by(5) {
            let unit = percent as f32 / 100.;
            let rects = computer_glyph_rects(unit);
            let (left, _, right, _) = rects[0];
            for (x0, y0, x1, y1) in rects {
                for value in [x0, y0, x1, y1] {
                    assert_eq!(value.fract(), 0., "{unit}");
                }
                assert!(x0 < x1 && y0 < y1 && y1 <= (16. * unit).ceil(), "{unit}");
                assert_eq!(x0 - left, right - x1, "{unit}");
            }
        }
    }

    #[test]
    fn process_glyph_borders_are_equal_whole_pixels_at_any_scale() {
        for percent in (100..=400).step_by(5) {
            let unit = percent as f32 / 100.;
            let [frame, body] = process_glyph_rects(unit);
            for value in [
                frame.0, frame.1, frame.2, frame.3, body.0, body.1, body.2, body.3,
            ] {
                assert_eq!(value.fract(), 0., "{unit}");
            }
            let line = unit.round();
            assert_eq!(body.0 - frame.0, line, "{unit}");
            assert_eq!(frame.2 - body.2, line, "{unit}");
            assert_eq!(frame.3 - body.3, line, "{unit}");
            assert!(body.1 - frame.1 > line, "{unit}: title bar");
        }
        assert_eq!(
            process_glyph_rects(1.),
            [(1., 2., 15., 14.), (2., 5., 14., 13.)]
        );
    }

    #[test]
    fn expanded_apps_and_groups_show_dashes_and_processes_their_own_usage() {
        let data = mc_magpie::synthetic_readings(0, 6);
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&data, &Default::default());
        let text =
            |index, column, expanded| ProcessesPage::cell_text(&table, column, index, expanded);
        let values = [Column::Cpu, Column::Memory, Column::Swap, Column::Gpu];
        let mut seen = std::collections::HashSet::new();
        for (index, node) in table.tree.nodes.iter().enumerate() {
            if node.children.is_empty() || node.kind == RowKind::SectionHeader {
                continue;
            }
            seen.insert(node.kind);
            let container = node.kind != RowKind::Process;
            let service = matches!(node.icon, RowIcon::Service(_));
            assert_eq!(
                node.icon == RowIcon::Cgroup || service,
                node.kind == RowKind::Cgroup && node.key != "cgroups/hlocal"
            );
            assert_eq!(service, node.name.ends_with(".service"));
            assert_eq!(text(index, Column::Name, true), node.name);
            for column in values {
                if container {
                    assert_eq!(text(index, column, true), "—", "{}", node.key);
                }
            }
            for column in [Column::Cpu, Column::Memory] {
                assert_ne!(text(index, column, false), "—", "{}", node.key);
                assert_eq!(text(index, column, true) == "—", container, "{}", node.key);
            }
        }
        for kind in [RowKind::App, RowKind::Cgroup, RowKind::Process] {
            assert!(seen.contains(&kind), "no {kind:?} with children");
        }
    }

    #[test]
    fn filter_finds_collapsed_descendants_without_selecting_ancestors_or_changing_expansion() {
        let mut data = mc_magpie::synthetic_readings(0, 6);
        let procs = &mut data.running_processes;
        procs
            .get_mut(&1)
            .unwrap()
            .children
            .retain(|pid| *pid != 103);
        procs.get_mut(&103).unwrap().parent = 100;
        let wrapper = procs.get_mut(&100).unwrap();
        wrapper.exe = "/usr/bin/bwrap".into();
        wrapper.children.push(103);

        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&data, &Default::default());
        table.collapse_all();
        let original = table.expanded.clone();
        let mut page = ProcessesPage::default();
        table.selected = Some("apps/hlocal/aorg.example.Editor".into());
        assert_eq!(table.selected_pids(), [103]); // the normal app action follows bwrap
        page.sync_rows(&mut table, true, "eDitoR");
        assert_eq!(page.rows.len(), 3); // section, app, primary process
        assert_eq!(page.rows[0].child_count, 1);
        assert!(!page.rows[1].actionable);
        assert!(page.rows[2].actionable);
        page.sync_rows(&mut table, true, "aPp-100");
        // section, root group, user.slice, app.slice, the unit, its process
        assert_eq!(page.rows.len(), 6);
        assert_eq!(page.rows[0].child_count, 1);
        assert!(page.rows[..5].iter().all(|row| !row.actionable));
        assert!(table.selected.is_none());
        assert!(page.rows[5].actionable);
        table.selected = Some(table.tree.nodes[page.rows[5].visible.node].key.clone());
        assert_eq!(table.selected_pids(), [100]); // never redirect to the hidden child

        page.sync_rows(&mut table, false, "103");
        assert!(table.selected.is_none()); // wrapper now visible as context only
        // app / wrapper / process, root group / system.slice / service / process and
        // PID 1 / wrapper / process
        assert_eq!(page.rows.len(), 10);
        assert_eq!(page.rows[2].visible.depth, 3);
        assert_eq!(page.rows[6].visible.depth, 4);
        for row in &page.rows {
            assert_eq!(
                row.actionable,
                table.tree.nodes[row.visible.node].pid == 103
            );
            assert!(!row.visible.has_children);
        }
        page.sync_rows(&mut table, true, "");
        assert_eq!(page.rows.len(), 3); // section headers
        assert_eq!(table.expanded, original);
        assert_eq!(table.expanded_version, 1);
    }

    #[test]
    fn reveal_scroll_uses_current_rows_after_an_intervening_snapshot() {
        let mut data = mc_magpie::synthetic_readings(0, 100);
        for path in data.process_cgroups.values_mut() {
            *path = "/system.slice/sshd.service".into();
        }
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        let mut page = ProcessesPage::default();
        table.update(&data, &Default::default());
        page.sync_rows(&mut table, true, "");
        table.open_service_group("system/s1");
        let target = table.selected.clone().expect("group selected");
        // New snapshot can change sort and tree node indices before rendering.
        data.process_cgroups
            .insert(101, "/other.slice/task.scope".into());
        table.update(&data, &Default::default());
        page.sync_rows(&mut table, true, "");
        let index = page.pending_scroll(&mut table).expect("scroll target");
        assert_eq!(table.tree.nodes[page.rows[index].visible.node].key, target);
        assert!(page.pending_scroll(&mut table).is_none());
    }

    #[test]
    fn filter_preserves_sort_and_invalidates_selection_on_snapshot_change() {
        let mut data = mc_magpie::synthetic_readings(0, 6);
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.options.sort_column = Some(Column::Pid);
        table.options.sort_order = SortOrder::Descending;
        table.update(&data, &Default::default());
        let mut page = ProcessesPage::default();
        page.list.offset = 200.;
        page.sync_rows(&mut table, false, "WoRkEr");
        assert_eq!(page.list.offset, 0.);
        let background: Vec<_> = page
            .rows
            .iter()
            .map(|r| &table.tree.nodes[r.visible.node])
            .filter(|n| n.key.starts_with("processes/") && n.pid != 1)
            .map(|n| n.pid)
            .collect();
        assert_eq!(background, [104, 103, 102, 101, 100]);

        table.selected = Some("processes/hlocal/p1/p104".into());
        page.sync_rows(&mut table, false, "104");
        assert!(
            table.selected.is_none(),
            "a new query resets selection with scroll"
        );
        page.sync_rows(&mut table, false, "WoRkEr");
        let key = "processes/hlocal/p1/p104".to_owned();
        table.selected = Some(key.clone());
        page.context = Some((key, Pos2::ZERO));
        data.running_processes.get_mut(&104).unwrap().exe = "/usr/bin/ДРУГОЙ".into();
        table.update(&data, &Default::default());
        page.sync_rows(&mut table, false, "WoRkEr");
        assert!(table.selected.is_none());
        assert!(page.context.is_none());
        page.sync_rows(&mut table, true, "друг");
        // section, root group, system.slice, service, process and section, PID 1, process
        assert_eq!(page.rows.len(), 8);
        assert_eq!(page.rows[0].child_count, 1);
        page.sync_rows(&mut table, true, "1049"); // not a reverse substring of PID 104
        assert!(page.rows.is_empty());
    }

    #[test]
    fn system_non_additive_heading_survives_ungrouped_rows() {
        let mut data = mc_magpie::synthetic_readings(0, 6);
        data.outside_memory = Some(Default::default());
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        let mut page = ProcessesPage::default();
        table.update(&data, &Default::default());
        page.sync_rows(&mut table, false, "");
        let headings: Vec<_> = page
            .rows
            .iter()
            .filter_map(|row| {
                let node = &table.tree.nodes[row.visible.node];
                (node.kind == RowKind::SectionHeader).then_some(node.key.as_str())
            })
            .collect();
        assert_eq!(headings, [SYSTEM_SECTION_KEY]);
        assert!(
            page.rows
                .iter()
                .any(|row| { table.tree.nodes[row.visible.node].kind == RowKind::OutsideMemory })
        );
    }

    #[test]
    fn system_network_rate_does_not_depend_on_per_pid_or_link_capacity() {
        let mut data = mc_magpie::synthetic_readings(0, 6);
        data.outside_memory = Some(Default::default());
        data.network_unavailable = true;
        let wifi = data.network_connections.get_mut("wlan0").unwrap();
        wifi.tx_rate_bytes_ps = 2000.;
        wifi.rx_rate_bytes_ps = 3000.;
        wifi.max_speed_bytes_ps = None;
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.update(&data, &Default::default());
        let machine = table.tree.find_by_key("outside/hlocal").unwrap();
        let sum = table.tree.find_by_key("outside/hlocal/all").unwrap();
        assert_eq!(table.totals.system_network_bytes_ps, 5000.);
        assert_eq!(table.totals.system_network_capacity_bytes_ps, None);
        let expected = table.cell_text(Column::Network, machine, false);
        assert_ne!(expected, "—");
        assert_eq!(
            ProcessesPage::cell_text(&table, Column::Network, machine, false),
            expected
        );
        assert_eq!(
            ProcessesPage::cell_text(&table, Column::Network, sum, false),
            "—"
        );

        for rate in [-1., f32::NAN, f32::INFINITY] {
            data.network_connections
                .get_mut("wlan0")
                .unwrap()
                .rx_rate_bytes_ps = rate;
            table.update(&data, &Default::default());
            let machine = table.tree.find_by_key("outside/hlocal").unwrap();
            assert_eq!(
                ProcessesPage::cell_text(&table, Column::Network, machine, false),
                "—"
            );
        }
        data.network_connections.clear();
        table.update(&data, &Default::default());
        let machine = table.tree.find_by_key("outside/hlocal").unwrap();
        assert_eq!(
            ProcessesPage::cell_text(&table, Column::Network, machine, false),
            "—"
        );
    }

    #[test]
    fn network_summary_is_percent_or_unknown_not_throughput() {
        let mut table = TableView::new(TableKind::Apps, &mut Config::default());
        table.totals.system_network_bytes_ps = 277_500.; // 2.22 Mbps
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("—".into()), false)
        );
        table.totals.system_network_capacity_bytes_ps = Some(125_000_000.);
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("0%".into()), false)
        );
        table.totals.system_network_capacity_bytes_ps = Some(12_500_000.);
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("2%".into()), false)
        );
        table.hide_network = true;
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("2%".into()), false)
        );
        table.totals.system_network_bytes_ps = 0.;
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("0%".into()), false)
        );
        table.totals.system_network_bytes_ps = 11_250_000.;
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("90%".into()), true)
        );
        table.totals.system_network_bytes_ps = 25_000_000.;
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("100%".into()), true)
        );
        table.totals.system_network_capacity_bytes_ps = None;
        assert_eq!(
            ProcessesPage::summary(&table, Column::Network),
            (Some("—".into()), false)
        );
    }
}
