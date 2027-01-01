/* crates/mc-ui/src/win10/services.rs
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

//! Services tab: flat list of user and system services (docs/win10-spec/spec.md, "Services tab").

use std::collections::HashSet;

use egui::{Align, Id, Pos2, Rect, Ui};
use mc_core::config::SortOrder;
use mc_core::i18n::i18n;
use mc_core::table::RowKind;
use mc_magpie::Request;

use super::flatlist::{FlatColumn, FlatList, FlatRow};
use super::menu;
use crate::cx::{Command, Cx, Dialog};
use crate::table::TableView;

/// Name, PID, Description, Status, Group (separators at x 181, 231, 813, 913, 1013)
const WIDTHS: [f32; 5] = [180., 49., 581., 99., 99.];
/// Persistent column ids (settings `services-page-*`)
const IDS: [&str; 5] = ["name", "pid", "description", "status", "group"];
/// Column the list is sorted by until the user picks another one
const STATUS: usize = 3;

struct Entry {
    key: String,
    id: u64,
    name: String,
    pid: u32,
    description: String,
    status: String,
    /// Place of the status in the sort order
    status_rank: u8,
    running: bool,
    group: String,
}

pub struct ServicesView {
    list: FlatList,
    entries: Vec<Entry>,
    rows: Vec<FlatRow>,
    filter: String,
    menu: Option<(String, Pos2)>,
    /// Keys of the services with a control group on the Processes tab
    groups: HashSet<String>,
}

impl Default for ServicesView {
    fn default() -> Self {
        Self {
            list: FlatList::new("services", &IDS, &WIDTHS, STATUS),
            entries: vec![],
            rows: vec![],
            filter: String::new(),
            menu: None,
            groups: HashSet::new(),
        }
    }
}

impl ServicesView {
    /// Saved sort, column widths and order.
    pub fn restore(&mut self, config: &mc_core::config::Config) {
        self.list.restore(
            &config.services_page_column_widths,
            &config.services_page_column_order,
            &config.services_page_sorting_column_name,
            config.services_page_sorting_order,
        );
    }

    /// Rebuilds the rows from the services table (after it received new readings).
    pub fn update(&mut self, table: &TableView) {
        self.entries = table
            .tree()
            .nodes
            .iter()
            .filter(|n| n.kind == RowKind::Service)
            .filter_map(|n| {
                let info = n.service.as_ref()?;
                // Order of the sort by status: running services first; the reverse order starts
                // with the failed ones
                let (status_rank, status) = if info.running {
                    (0, i18n("Running"))
                } else if info.failed {
                    (3, i18n("Failed"))
                } else if info.enabled {
                    (1, i18n("Stopped"))
                } else {
                    (2, i18n("Disabled"))
                };
                Some(Entry {
                    key: n.key.clone(),
                    id: info.id,
                    name: n.name.clone(),
                    pid: n.pid,
                    description: info.description.clone(),
                    status,
                    status_rank,
                    running: info.running,
                    group: info.group.clone(),
                })
            })
            .collect();
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let column = self.list.sort_column;
        self.entries.sort_by(|a, b| {
            let ordering = match column {
                1 => a.pid.cmp(&b.pid),
                2 => a.description.cmp(&b.description),
                STATUS => a.status_rank.cmp(&b.status_rank),
                4 => a.group.cmp(&b.group),
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            }
            .then(a.key.cmp(&b.key));
            if self.list.sort_order == SortOrder::Descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
        self.rebuild_rows();
    }

    pub(crate) fn set_groups(&mut self, groups: HashSet<String>) {
        self.groups = groups;
    }

    pub(crate) fn selected_key(&self) -> Option<String> {
        self.list.selected.clone()
    }

    /// Actions use the same selection and visible projection as the flat list.
    pub(crate) fn selected_service(&self) -> Option<(&str, u64, bool)> {
        let key = self.list.selected.as_deref()?;
        if !self.rows.iter().any(|row| row.key == key) {
            return None;
        }
        let entry = self.entries.iter().find(|entry| entry.key == key)?;
        Some((key, entry.id, entry.running))
    }

    pub(crate) fn clear_selection(&mut self) {
        self.list.selected = None;
        self.clear_popup();
    }

    /// Selects a service and brings it into view.
    pub(crate) fn go_to(&mut self, key: String) {
        self.set_filter(None);
        if self.rows.iter().any(|row| row.key == key) {
            self.list.reveal(key);
        } else {
            self.list.selected = None;
        }
    }

    pub(crate) fn clear_popup(&mut self) {
        self.menu = None;
    }

    fn set_filter(&mut self, filter: Option<&str>) {
        let filter = filter.unwrap_or_default().trim();
        if self.filter == filter {
            return;
        }
        filter.clone_into(&mut self.filter);
        self.list.list.offset = 0.;
        self.clear_popup();
        self.list.selected = None;
        self.rebuild_rows();
    }

    // Only project the already sorted entries on edits. Keep the full set for the next query.
    fn rebuild_rows(&mut self) {
        let query = super::fold_table_search(&self.filter);
        self.rows = self
            .entries
            .iter()
            .filter(|e| {
                query.is_empty()
                    || super::fold_table_search(&e.name).contains(&query)
                    || super::fold_table_search(&e.description).contains(&query)
                    || (e.pid != 0 && e.pid.to_string().contains(&query))
            })
            .map(|e| FlatRow {
                key: e.key.clone(),
                icon: Some(mc_core::table::RowIcon::Service(
                    mc_core::table::ServiceIcon::Running,
                )),
                cells: vec![
                    e.name.clone(),
                    if e.pid == 0 {
                        String::new()
                    } else {
                        e.pid.to_string()
                    },
                    e.description.clone(),
                    e.status.clone(),
                    e.group.clone(),
                ],
                tooltips: vec![],
            })
            .collect();

        // A live update can remove a service, or hide it without removing its key (PID changed).
        let visible = |key: &str| self.rows.iter().any(|row| row.key == key);
        if self
            .list
            .selected
            .as_deref()
            .is_some_and(|key| !visible(key))
        {
            self.list.selected = None;
        }
        if self.menu.as_ref().is_some_and(|(key, _)| !visible(key)) {
            self.menu = None;
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, content: Rect, filter: Option<&str>) {
        self.set_filter(filter);
        let columns = [
            (i18n("Name"), Align::Min),
            (i18n("PID"), Align::Min),
            (i18n("Description"), Align::Min),
            (i18n("Status"), Align::Min),
            (i18n("Group"), Align::Min),
        ]
        .into_iter()
        .zip(self.list.list.widths.iter())
        .map(|((title, align), &width)| FlatColumn {
            title,
            width,
            align,
        })
        .collect::<Vec<_>>();
        let response = self.list.ui(ui, cx, content, &columns, &self.rows);
        if response.sorted {
            self.rebuild();
        }
        if response.changed {
            let (widths, order, sort) = self.list.saved();
            let c = &mut *cx.config;
            c.services_page_column_widths = widths;
            c.services_page_column_order = order;
            c.services_page_sorting_column_name = sort;
            c.services_page_sorting_order = self.list.sort_order;
        }
        if let Some(key) = response.double_clicked {
            cx.send(Command::OpenDialog(Dialog::ServiceDetails(key)));
        }
        if let Some(menu) = response.context_menu {
            self.menu = Some(menu);
        }
        if let Some((key, pos)) = self.menu.clone() {
            let Some(entry) = self.entries.iter().find(|e| e.key == key) else {
                self.menu = None;
                return;
            };
            let (id, running) = (entry.id, entry.running);
            let grouped = self.groups.contains(&key);
            let mut open = true;
            menu::context(ui, Id::new("services-menu"), pos, &mut open, |ui| {
                if menu::item(ui, &i18n("Start"), "", !running) {
                    cx.send(Command::Magpie(Request::StartService(id)));
                }
                if menu::item(ui, &i18n("Stop"), "", running) {
                    cx.send(Command::Magpie(Request::StopService(id)));
                }
                if menu::item(ui, &i18n("Restart"), "", running) {
                    cx.send(Command::Magpie(Request::RestartService(id)));
                }
                menu::separator(ui);
                if menu::item(ui, &i18n("Go to processes"), "", grouped) {
                    cx.send(Command::GoToServiceGroup(key.clone()));
                }
                if menu::item(ui, &i18n("Details"), "", true) {
                    cx.send(Command::OpenDialog(Dialog::ServiceDetails(key.clone())));
                }
            });
            if !open {
                self.menu = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::TableKind;
    use mc_magpie::synthetic_readings;

    #[test]
    fn navigation_does_not_select_an_absent_or_removed_service() {
        let mut table = TableView::new(TableKind::Services, &mut Default::default());
        let mut readings = synthetic_readings(0, 100);
        table.update(&readings, &Default::default());
        let mut view = ServicesView::default();
        view.update(&table);
        view.go_to("system/s99999".into());
        assert_eq!(view.selected_key(), None);
        view.go_to("system/s1".into());
        assert_eq!(view.selected_key().as_deref(), Some("system/s1"));
        readings.system_services.remove(&1);
        table.update(&readings, &Default::default());
        view.update(&table);
        assert_eq!(view.selected_key(), None);
    }

    #[test]
    fn default_sort_is_by_status_running_stopped_disabled_failed() {
        let mut table = TableView::new(TableKind::Services, &mut Default::default());
        let mut data = synthetic_readings(0, 100);
        for service in data.system_services.values_mut() {
            (service.running, service.failed, service.enabled) = match service.name.as_str() {
                "sshd.service" => (true, false, true),
                "cups.service" => (false, true, true),
                "bluetooth.service" => (false, false, true),
                _ => (false, false, false),
            };
        }
        data.user_services.clear();
        table.update(&data, &Default::default());
        let mut view = ServicesView::default();
        view.update(&table);
        let statuses = |v: &ServicesView| {
            v.rows
                .iter()
                .map(|r| r.cells[3].clone())
                .collect::<Vec<_>>()
        };
        let mut expected = ["Running", "Stopped", "Disabled", "Failed"].map(i18n);
        assert_eq!(statuses(&view), expected);
        view.list.sort_order = SortOrder::Descending;
        view.update(&table);
        expected.reverse();
        assert_eq!(statuses(&view), expected);
    }

    #[test]
    fn filter_projects_sorted_services_by_name_description_and_displayed_pid() {
        let mut table = TableView::new(TableKind::Services, &mut Default::default());
        let mut data = synthetic_readings(0, 100);
        data.user_services.get_mut(&100).unwrap().description = Some("Музыкальная служба".into());
        table.update(&data, &Default::default());
        let mut view = ServicesView::default();
        view.list.sort_column = 0;
        view.list.sort_order = SortOrder::Descending;
        view.update(&table);
        let names = |v: &ServicesView| {
            v.rows
                .iter()
                .map(|r| r.cells[0].clone())
                .collect::<Vec<_>>()
        };
        let original = names(&view);

        view.list.list.offset = 100.;
        view.set_filter(Some("  PiPeWiRe "));
        assert_eq!(names(&view), ["pipewire.service"]);
        assert_eq!(view.list.list.offset, 0.);
        view.set_filter(Some("СЛУЖБА"));
        assert_eq!(names(&view), ["pipewire.service"]);
        view.set_filter(Some("SSH"));
        assert_eq!(names(&view), ["sshd.service"]);
        view.set_filter(Some("0")); // No PID is a blank cell, not a match for zero.
        assert_eq!(names(&view), ["sshd.service", "pipewire.service"]);
        view.list.list.offset = 42.;
        view.set_filter(Some("0"));
        assert_eq!(view.list.list.offset, 42.);
        view.set_filter(Some("no-such-unit"));
        assert!(view.rows.is_empty());
        view.set_filter(None);
        assert_eq!(names(&view), original);
    }

    #[test]
    fn query_edits_and_refreshes_invalidate_hidden_service_actions() {
        let mut table = TableView::new(TableKind::Services, &mut Default::default());
        let mut data = synthetic_readings(0, 100);
        table.update(&data, &Default::default());
        let mut view = ServicesView::default();
        view.update(&table);
        view.list.selected = Some("system/s1".into());
        view.menu = Some(("system/s1".into(), Pos2::ZERO));
        view.set_filter(Some("101"));
        assert!(view.list.selected.is_none() && view.menu.is_none());
        assert_eq!(view.rows.len(), 1);
        let key = view.rows[0].key.clone();
        view.list.selected = Some(key.clone());
        view.menu = Some((key.clone(), Pos2::ZERO));
        view.update(&table);
        assert_eq!(view.list.selected.as_ref(), Some(&key));
        assert!(view.menu.is_some());

        data.user_services.get_mut(&100).unwrap().pid = Some(120);
        table.update(&data, &Default::default());
        view.update(&table);
        assert!(view.rows.is_empty());
        assert!(view.list.selected.is_none() && view.menu.is_none());
        view.set_filter(None);
        assert!(
            view.rows
                .iter()
                .any(|row| row.key == key && row.cells[1] == "120")
        );
        assert!(view.list.selected.is_none() && view.menu.is_none());
    }
}
