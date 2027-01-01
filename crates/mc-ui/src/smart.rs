/* crates/mc-ui/src/smart.rs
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

//! Disk dialogs (SMART data, SMART failure, eject failure) and System Information helpers.

use std::collections::BTreeMap;

use egui::{Align, Context, Id, Layout, Ui};
use egui_extras::{Column, TableBuilder};
use mc_core::format::{DataType, to_human_readable_nice, to_long_human_readable_time};
use mc_core::i18n::n_;
use mc_core::i18n::{i18n, i18n_f};
use mc_core::table::RowKind;
use mc_magpie::magpie_types::disks::smart_data::{self, ata::PrettyUnit};
use mc_magpie::{About, ErrorEjectFailed, SmartData};

use crate::cx::Cx;
use crate::perf::MK_TO_0_C;
use crate::table::{TableView, row_icon};
use crate::win10::dialog::{self, ModalOptions};
use crate::win10::metrics as m;

fn nvme_rows(data: &smart_data::Nvme) -> Vec<(String, String)> {
    let na = i18n("N/A");
    let o = |v: Option<String>| v.unwrap_or_else(|| na.clone());
    vec![
        (
            i18n("Percent Used"),
            o(data.percent_used.map(|v| format!("{v}%"))),
        ),
        (
            i18n("Available Spare"),
            o(data.avail_spare.map(|v| v.to_string())),
        ),
        (
            i18n("Spare Threshold"),
            o(data.spare_thresh.map(|v| v.to_string())),
        ),
        (
            i18n("Total Data Read"),
            o(data
                .total_data_read
                .map(|v| to_human_readable_nice(v as f32, &DataType::DriveBytes))),
        ),
        (
            i18n("Total Data Written"),
            o(data
                .total_data_written
                .map(|v| to_human_readable_nice(v as f32, &DataType::DriveBytes))),
        ),
        (
            i18n("Warning Temp Time"),
            o(data
                .warn_composite_temp_time
                .map(|v| to_long_human_readable_time(v as u64))),
        ),
        (
            i18n("Critical Temp Time"),
            o(data
                .crit_composite_temp_time
                .map(|v| to_long_human_readable_time(v as u64))),
        ),
        (
            i18n("Control Busy Time"),
            o(data.ctrl_busy_minutes.map(to_long_human_readable_time)),
        ),
        (
            i18n("Warning Temperature"),
            o(data
                .warn_composite_temp_thresh
                .map(|v| i18n_f("{} °C", &[&(v as i64 - 273).to_string()]))),
        ),
        (
            i18n("Critical Temperature"),
            o(data
                .crit_composite_temp_thresh
                .map(|v| i18n_f("{} °C", &[&(v as i64 - 273).to_string()]))),
        ),
        (i18n("Temps"), format!("{:?}", data.temp_sensors)),
        (
            i18n("Unsafe Shutdowns"),
            o(data.unsafe_shutdowns.map(|v| v.to_string())),
        ),
        (
            i18n("Media Errors"),
            o(data.media_errors.map(|v| v.to_string())),
        ),
        (
            i18n("Number Error Log Entries"),
            o(data.num_err_log_entries.map(|v| v.to_string())),
        ),
        (
            i18n("Power Cycles"),
            o(data.power_cycles.map(|v| v.to_string())),
        ),
    ]
}

fn ata_value(pretty: i64, unit: PrettyUnit) -> String {
    match unit {
        PrettyUnit::Unknown => i18n("N/A"),
        PrettyUnit::Milliseconds => to_long_human_readable_time(pretty as u64 / 1000),
        PrettyUnit::Sectors => i18n_f("{} sectors", &[&pretty.to_string()]),
        PrettyUnit::Millikelvin => i18n_f(
            "{} °C",
            &[&((pretty as i32 + MK_TO_0_C) / 1000).to_string()],
        ),
        PrettyUnit::Dimentionless => pretty.to_string(),
    }
}

/// Returns `false` once closed.
pub fn smart_dialog(ctx: &Context, data: &SmartData) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs());
    let last_updated = match now {
        Ok(now) => i18n_f(
            n_("{} ago"),
            &[&to_long_human_readable_time(
                now.saturating_sub(data.last_update_time),
            )],
        ),
        Err(_) => i18n("Unknown"),
    };
    let powered_on = to_long_human_readable_time(data.powered_on_seconds);
    let status = format!("{:?}", data.test_result());

    let common = [
        (i18n("Last Updated:"), last_updated),
        (i18n("Powered On:"), powered_on),
        (i18n("Drive Health:"), String::new()),
        (i18n("SMART Test Status:"), status),
    ];
    let wide = matches!(data.data, Some(smart_data::Data::Ata(_)));
    let options = ModalOptions {
        width: if wide {
            m::SMART_TABLE_DIALOG_W
        } else {
            m::DIALOG_W
        },
        ..Default::default()
    };
    let content = |ui: &mut Ui| {
        let top = ui.cursor().top();
        dialog::properties(ui, &common);
        if data.data.is_some() {
            dialog::separator(ui);
        }
        match &data.data {
            Some(smart_data::Data::Nvme(nvme)) => {
                dialog::properties(ui, &nvme_rows(nvme));
            }
            Some(smart_data::Data::Ata(ata)) => {
                let headers = [
                    n_("ID"),
                    n_("Attribute"),
                    n_("Value"),
                    n_("Normalized"),
                    n_("Threshold"),
                    n_("Worst"),
                    n_("Type"),
                    n_("Updates"),
                    n_("Assessment"),
                ];
                // The table scrolls below its header, in the height the rows above leave
                let room = dialog::content_room(ui.ctx()) - (ui.cursor().top() - top) - 24.;
                let room = room.max(44.);
                let mut builder = TableBuilder::new(ui)
                    .id_salt("smart-ata")
                    .min_scrolled_height(room)
                    .max_scroll_height(room);
                for (i, _) in headers.iter().enumerate() {
                    builder = builder.column(if i == 1 {
                        Column::remainder().at_least(160.)
                    } else {
                        Column::auto()
                    });
                }
                builder
                    .header(24., |mut h| {
                        for t in headers {
                            h.col(|ui| {
                                ui.strong(i18n(t));
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(22., ata.attributes.len(), |mut row| {
                            let a = &ata.attributes[row.index()];
                            let unit =
                                PrettyUnit::try_from(a.pretty_unit).unwrap_or(PrettyUnit::Unknown);
                            let kind = if a.flags & 0b1 == 1 {
                                i18n("Pre-Fail")
                            } else {
                                i18n("Old-Age")
                            };
                            // Same expression as upstream (precedence makes it `flags & 1`)
                            let updates = if a.flags & (0b10 >> 1) == 0 {
                                i18n("Online")
                            } else {
                                i18n("Offline")
                            };
                            let assessment =
                                if a.value > 0 && a.threshold > 0 && a.value <= a.threshold {
                                    i18n("FAILING")
                                } else if a.worst > 0 && a.threshold > 0 && a.worst <= a.threshold {
                                    i18n("Failed in the past")
                                } else {
                                    i18n("Ok")
                                };
                            for text in [
                                a.id.to_string(),
                                a.name.clone(),
                                ata_value(a.pretty, unit),
                                a.value.to_string(),
                                a.threshold.to_string(),
                                a.worst.to_string(),
                                kind,
                                updates,
                                assessment,
                            ] {
                                row.col(|ui| {
                                    ui.label(text);
                                });
                            }
                        });
                    });
            }
            None => {}
        }
    };
    let mut close = false;
    let open = dialog::modal_with(
        ctx,
        Id::new("smart-data"),
        &i18n("Smart Data"),
        options,
        |ui| {
            if wide {
                content(ui);
            } else {
                dialog::scroll(ui, content);
            }
        },
        |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
    );
    open && !close && !dialog::default_pressed(ctx)
}

pub fn smart_failure(ctx: &Context) -> bool {
    let mut close = false;
    let open = dialog::modal(
        ctx,
        Id::new("smart-failure"),
        &i18n("Failed To Get SMART Data"),
        |ui| {
            ui.label(i18n(
                n_("There was a problem fetching SMART data. Try running from the command line to get more information."),
            ));
        },
        |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
    );
    open && !close && !dialog::default_pressed(ctx)
}

pub enum EjectAction {
    None,
    Close,
    Retry,
    Kill(Vec<u32>),
}

pub fn eject_failure(
    ctx: &Context,
    cx: &mut Cx,
    _disk_id: &str,
    error: &ErrorEjectFailed,
    apps: &TableView,
) -> EjectAction {
    // Group blockers by owning app
    type Blockers = Vec<(u32, Vec<String>)>;
    let mut groups: BTreeMap<String, (Option<mc_core::table::RowIcon>, Blockers)> = BTreeMap::new();
    for blocker in &error.blockers {
        let app = apps
            .tree()
            .nodes
            .iter()
            .find(|n| n.kind == RowKind::App && n.app_pids.contains(&blocker.pid));
        let entry = groups
            .entry(app.map(|a| a.name.clone()).unwrap_or_default())
            .or_insert((app.map(|a| a.icon.clone()), vec![]));
        if !blocker.files.is_empty() {
            entry.1.push((blocker.pid, blocker.files.clone()));
        }
        if !blocker.dirs.is_empty() {
            entry.1.push((blocker.pid, blocker.dirs.clone()));
        }
    }

    let options = ModalOptions {
        width: m::EJECT_DIALOG_W,
        ..Default::default()
    };
    let mut kill = None;
    let content = |ui: &mut Ui| {
        let blockers = groups
            .iter()
            .flat_map(|(name, (icon, rows))| rows.iter().map(move |row| (name, icon, row)));
        for (index, (name, icon, (pid, files))) in blockers.enumerate() {
            if index > 0 {
                dialog::separator(ui);
            }
            ui.horizontal(|ui| {
                if let Some(icon) = icon {
                    row_icon(ui, cx, icon, m::DIALOG_ICON);
                    ui.add_space(8.);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    dialog::light_buttons(ui);
                    if dialog::button(ui, &i18n("Kill"), true, false).clicked() {
                        kill = Some(*pid);
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        if !name.is_empty() {
                            ui.label(name);
                        }
                        dialog::caption(ui, format!("{} {pid}", i18n("PID")));
                        ui.add(egui::Label::new(files.join("\n")).wrap());
                    });
                });
            });
        }
    };
    let (mut close, mut retry, mut kill_all) = (false, false, false);
    let open = dialog::modal_with(
        ctx,
        Id::new("eject-failure"),
        &i18n("Failed To Eject"),
        options,
        |ui| dialog::scroll(ui, content),
        |ui| {
            close = dialog::button(ui, &i18n("Close"), true, true).clicked();
            retry = dialog::button(ui, &i18n("Retry"), true, false).clicked();
            kill_all = dialog::button(ui, &i18n("Kill All"), true, false).clicked();
        },
    );
    // Closing wins: processes are killed only by a click on their button
    if !open || close || dialog::default_pressed(ctx) {
        EjectAction::Close
    } else if let Some(pid) = kill {
        EjectAction::Kill(vec![pid])
    } else if kill_all {
        EjectAction::Kill(error.blockers.iter().map(|b| b.pid).collect())
    } else if retry {
        EjectAction::Retry
    } else {
        EjectAction::None
    }
}

pub type AboutGroups = Vec<(String, Vec<(String, Option<String>)>)>;

pub fn about_groups(about: &About) -> AboutGroups {
    let os = &about.os_info;
    let de = &about.de_info;
    let kernel_release = os.kernel_release.as_ref().map(|r| {
        format!(
            "{} {r}",
            os.os_type.clone().unwrap_or_else(|| n_("Unknown").into())
        )
    });
    vec![
        (
            i18n("Operating System Information"),
            vec![
                (i18n("Name"), os.pretty_name.clone().or(os.name.clone())),
                (
                    i18n("Version"),
                    os.version_id.clone().or(os.version.clone()),
                ),
                (i18n("Package Manager"), os.package_manager.clone()),
                (
                    i18n("Package Manager Version"),
                    os.package_manager_version.clone(),
                ),
            ],
        ),
        (
            i18n("Kernel Information"),
            vec![
                (i18n("Kernel Release"), kernel_release),
                (i18n("Version"), os.kernel_version.clone()),
            ],
        ),
        (
            i18n("Desktop Environment Information"),
            vec![
                (i18n("Name"), de.desktop_environment.clone()),
                (i18n("Version"), de.version.clone()),
                (i18n("Windowing System"), de.windowing_system.clone()),
                (i18n("Virtual Terminal"), de.virtual_terminal.clone()),
            ],
        ),
    ]
}

pub fn about_copy_all(groups: &AboutGroups) -> String {
    let v = |g: usize, r: usize| groups[g].1[r].1.clone().unwrap_or_default();
    format!(
        r#"System Information:
    Operating System Information
    Name:                    {}
    Version:                 {}
    Package Manager:         {}
    Package Manager Version: {}

    Kernel Information
    Kernel Release:          {}
    Version:                 {}

    Desktop Environment Information
    Name:                    {}
    Version:                 {}
    Windowing System:        {}
    Virtual Terminal:        {}"#,
        v(0, 0),
        v(0, 1),
        v(0, 2),
        v(0, 3),
        v(1, 0),
        v(1, 1),
        v(2, 0),
        v(2, 1),
        v(2, 2),
        v(2, 3),
    )
}
