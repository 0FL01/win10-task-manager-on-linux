/* crates/mc-ui/src/dialogs.rs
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

//! Modal dialogs. Data they need from Magpie is requested when they open and arrives as
//! events; nothing here blocks.

use std::num::NonZeroU32;

use egui::{Context, Id, RichText, Ui};
use mc_core::format::{DataType, to_human_readable_nice};
use mc_core::i18n::n_;
use mc_core::i18n::{i18n, i18n_f};
use mc_core::table::RowKind;
use mc_magpie::{About, ErrorEjectFailed, Event, MagpieClient, Request, SmartData};

use crate::cx::{Command, Cx, Dialog};
use crate::smart;
use crate::table::{TableView, row_icon};
use crate::win10::{dialog, metrics, paint};

#[derive(Default)]
pub struct Dialogs {
    open: Vec<Dialog>,
    about: Option<About>,
    service_logs: Option<(u64, String)>,
    smart: Option<(String, Option<SmartData>)>,
    eject: Option<(String, ErrorEjectFailed)>,
}

impl Dialogs {
    pub(crate) fn close_service_details(&mut self) {
        self.open
            .retain(|dialog| !matches!(dialog, Dialog::ServiceDetails(_)));
    }

    #[cfg(test)]
    pub(crate) fn any_open(&self) -> bool {
        !self.open.is_empty() || self.eject.is_some()
    }

    pub(crate) fn nonmodal_open(&self) -> bool {
        self.open
            .iter()
            .any(|dialog| matches!(dialog, Dialog::ProcessDetails(_)))
    }

    pub(crate) fn modal_open(&self) -> bool {
        self.eject.is_some()
            || self
                .open
                .iter()
                .any(|d| !matches!(d, Dialog::ProcessDetails(_)))
    }

    pub fn open(&mut self, dialog: Dialog, magpie: &MagpieClient) {
        match &dialog {
            Dialog::AboutSystem => {
                magpie.send(Request::AboutSystem);
            }
            Dialog::SmartData(disk_id) => {
                self.smart = None;
                magpie.send(Request::SmartData(disk_id.clone()));
                // Shown once data arrives
                return;
            }
            // One Properties window: it does not block the table, another row replaces its content
            Dialog::ProcessDetails(_) => {
                self.open
                    .retain(|d| !matches!(d, Dialog::ProcessDetails(_)));
            }
            _ => {}
        }
        if !self.open.contains(&dialog) {
            self.open.push(dialog);
        }
    }

    fn request_logs(&mut self, magpie: &MagpieClient, service_id: u64, pid: u32) {
        self.service_logs = None;
        magpie.send(Request::ServiceLogs(service_id, NonZeroU32::new(pid)));
    }

    pub fn handle_event(&mut self, event: Event, _apps: &TableView, magpie: &MagpieClient) {
        match event {
            Event::About(about) => self.about = Some(about),
            Event::ServiceLogs { service_id, logs } => self.service_logs = Some((service_id, logs)),
            Event::SmartData { disk_id, data } => {
                self.smart = Some((disk_id.clone(), data));
                let dialog = Dialog::SmartData(disk_id);
                if !self.open.contains(&dialog) {
                    self.open.push(dialog);
                }
            }
            Event::EjectResult { disk_id, result } => match result {
                Ok(()) => self.eject = None,
                Err(e) => self.eject = Some((disk_id, e)),
            },
            Event::IconsReady(_)
            | Event::ServiceImpact { .. }
            | Event::ServiceActionResult { .. }
            | Event::Fatal(_)
            | Event::HardwareAccess { .. }
            | Event::Spd { .. } => {}
        }
        let _ = magpie;
    }

    pub fn ui(
        &mut self,
        ctx: &Context,
        cx: &mut Cx,
        apps: &TableView,
        services: &TableView,
        modal: bool,
    ) {
        let mut close = vec![];
        let to_show = if modal {
            // Eject takes precedence over existing ordinary dialogs.
            if self.eject.is_some() {
                vec![]
            } else {
                self.open
                    .iter()
                    .rev()
                    .find(|dialog| !matches!(dialog, Dialog::ProcessDetails(_)))
                    .cloned()
                    .into_iter()
                    .collect()
            }
        } else {
            self.open
                .iter()
                .filter(|dialog| matches!(dialog, Dialog::ProcessDetails(_)))
                .cloned()
                .collect()
        };
        for dialog in to_show {
            let keep = match &dialog {
                Dialog::KeyboardShortcuts => shortcuts(ctx),
                Dialog::About => about_app(ctx, cx),
                Dialog::AboutSystem => about_system(ctx, cx, self.about.as_ref()),
                Dialog::ProcessDetails(key) => {
                    process_details(ctx, cx, apps.node(key).or(services.node(key)))
                }
                Dialog::ServiceDetails(key) => self.service_details(ctx, cx, services, key),
                Dialog::SmartData(_) => match &self.smart {
                    Some((_, Some(data))) => smart::smart_dialog(ctx, data),
                    Some((_, None)) => smart::smart_failure(ctx),
                    None => true,
                },
            };
            if !keep {
                close.push(dialog);
            }
        }
        self.open.retain(|d| !close.contains(d));

        if modal && let Some((disk_id, error)) = &self.eject {
            match smart::eject_failure(ctx, cx, disk_id, error, apps) {
                smart::EjectAction::None => {}
                smart::EjectAction::Close => self.eject = None,
                smart::EjectAction::Retry => {
                    cx.send(Command::Magpie(Request::EjectDisk(disk_id.clone())));
                }
                smart::EjectAction::Kill(pids) => {
                    cx.send(Command::Magpie(Request::KillProcesses(pids)));
                    cx.send(Command::Magpie(Request::EjectDisk(disk_id.clone())));
                }
            }
        }
    }

    fn service_details(
        &mut self,
        ctx: &Context,
        cx: &mut Cx,
        services: &TableView,
        key: &str,
    ) -> bool {
        let Some(node) = services.node(key) else {
            return false;
        };
        let Some(info) = node.service.clone() else {
            return false;
        };
        let wants_logs = match &self.service_logs {
            Some((id, _)) => *id != info.id,
            None => true,
        };
        if wants_logs
            && !ctx.memory(|m| {
                m.data
                    .get_temp::<bool>(Id::new(("logs-req", info.id)))
                    .unwrap_or(false)
            })
        {
            ctx.memory_mut(|m| m.data.insert_temp(Id::new(("logs-req", info.id)), true));
            cx.send(Command::Magpie(Request::ServiceLogs(
                info.id,
                NonZeroU32::new(node.pid),
            )));
        }

        let snap = std::env::var_os("SNAP_CONTEXT").is_some();
        let status = if info.running {
            i18n("Running")
        } else if info.failed {
            i18n("Failed")
        } else {
            i18n("Stopped")
        };
        let state = [
            (i18n("Description"), info.description.clone()),
            (i18n("Status"), status),
        ];
        let or = |value: &str, missing: &str| {
            if value.is_empty() {
                i18n(missing)
            } else {
                value.to_owned()
            }
        };
        let pid = if node.pid == 0 {
            String::new()
        } else {
            node.pid.to_string()
        };
        let process = [
            (i18n("Process ID"), or(&pid, "N/A")),
            (i18n("User"), or(&info.user, "N/A")),
            (i18n("Group"), or(&info.group, "N/A")),
            (i18n("File Location"), or(&info.file_path, "Unknown")),
        ];
        let no_process = pid.is_empty()
            && info.user.is_empty()
            && info.group.is_empty()
            && info.file_path.is_empty();
        let logs = self
            .service_logs
            .as_ref()
            .filter(|(id, logs)| *id == info.id && !logs.is_empty())
            .map(|(_, logs)| logs);
        let content = |ui: &mut Ui| {
            ui.horizontal(|ui| {
                let size = if matches!(&node.icon, mc_core::table::RowIcon::Service(_)) {
                    metrics::DIALOG_SERVICE_ICON
                } else {
                    metrics::DIALOG_ICON
                };
                row_icon(ui, cx, &node.icon, size);
                ui.add_space(8.);
                let response = ui.add(egui::Label::new(&node.name).selectable(false).wrap());
                paint::copy_value(ui, response.rect, &node.name);
            });
            dialog::separator(ui);
            let enabled_label = i18n("Enabled");
            // Both groups share the value column
            let labels = state.iter().chain(&process).map(|(label, _)| label);
            let label_width = dialog::labels_width(
                ui,
                labels.chain([&enabled_label]).map(|label| label.as_str()),
            );
            ui.label(i18n("State"))
                .on_hover_text(i18n("The current state of the service"));
            for (label, value) in &state {
                dialog::property(ui, label_width, label, value, None);
            }
            dialog::row(ui, label_width, &enabled_label, |ui| {
                let mut enabled = info.enabled;
                ui.add_enabled_ui(!snap, |ui| {
                    if dialog::switch(ui, &mut enabled).changed() {
                        cx.send(Command::Magpie(if enabled {
                            Request::EnableService(info.id)
                        } else {
                            Request::DisableService(info.id)
                        }));
                    }
                });
            });
            if !snap {
                ui.add_space(4.);
                ui.horizontal_wrapped(|ui| {
                    dialog::light_buttons(ui);
                    if dialog::button(ui, &i18n("Start"), !info.running, false)
                        .on_hover_text(i18n("Start service"))
                        .clicked()
                    {
                        cx.send(Command::Magpie(Request::StartService(info.id)));
                    }
                    if dialog::button(ui, &i18n("Stop"), info.running, false)
                        .on_hover_text(i18n("Stop service"))
                        .clicked()
                    {
                        cx.send(Command::Magpie(Request::StopService(info.id)));
                    }
                    if dialog::button(ui, &i18n("Restart"), true, false)
                        .on_hover_text(i18n("Restart service"))
                        .clicked()
                    {
                        cx.send(Command::Magpie(Request::RestartService(info.id)));
                    }
                });
            }
            if !no_process {
                dialog::separator(ui);
                ui.label(i18n("Process"))
                    .on_hover_text(i18n("Process and user information"));
                for (label, value) in &process {
                    dialog::property(ui, label_width, label, value, None);
                }
            }
            if let Some(logs) = logs {
                dialog::separator(ui);
                egui::CollapsingHeader::new(i18n("Logs"))
                    .default_open(false)
                    .show(ui, |ui| {
                        dialog::light_buttons(ui);
                        if dialog::button(ui, &i18n("Copy logs to clipboard"), true, false)
                            .clicked()
                        {
                            cx.send(Command::CopyText(logs.clone()));
                        }
                        egui::ScrollArea::vertical()
                            .max_height(260.)
                            .min_scrolled_height(260.)
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(logs).monospace()).wrap());
                            });
                    });
            }
        };
        let mut close = false;
        let open = dialog::modal(
            ctx,
            Id::new(("service-details", key)),
            &i18n("Service Details"),
            |ui| dialog::scroll(ui, content),
            |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
        );
        let open =
            open && !close && !dialog::default_pressed(ctx, Id::new(("service-details", key)));
        if !open {
            ctx.memory_mut(|m| m.data.remove::<bool>(Id::new(("logs-req", info.id))));
        }
        let _ = Self::request_logs;
        open
    }
}

pub fn fatal_dialog(ctx: &Context, message: &str, commands: &mut Vec<Command>) {
    let options = dialog::ModalOptions {
        closable: false,
        ..Default::default()
    };
    let mut quit = false;
    dialog::modal_with(
        ctx,
        Id::new("fatal"),
        "A fatal error has occurred",
        options,
        |ui| {
            dialog::scroll(ui, |ui| {
                ui.label(message);
            });
        },
        |ui| {
            let label = mc_core::i18n::strip_mnemonic(&i18n("_Quit")).to_string();
            quit = dialog::button(ui, &label, true, true).clicked();
        },
    );
    if quit || dialog::default_pressed(ctx, Id::new("fatal")) {
        commands.push(Command::Quit);
        std::process::exit(-1);
    }
}

fn process_details(ctx: &Context, cx: &mut Cx, node: Option<&mc_core::table::Node>) -> bool {
    let Some(node) = node.filter(|node| {
        node.kind != RowKind::OutsideMemory && node.key != mc_core::table::SYSTEM_SECTION_KEY
    }) else {
        return false;
    };
    let h = |v: f32, t: DataType| to_human_readable_nice(v, &t);
    // A process alone, an app or a control group with everything in it
    let usage = node.shown_usage(!matches!(node.kind, RowKind::App | RowKind::Cgroup));
    let s = &usage.stats;
    let kind = match node.kind {
        RowKind::SectionHeader => i18n("Section Header"),
        RowKind::Service => i18n("Service"),
        RowKind::App => i18n("App"),
        RowKind::Cgroup => i18n("Control group"),
        RowKind::Process => i18n("Process"),
        RowKind::OutsideMemory => i18n("Memory"),
    };
    let id_label = match node.kind {
        RowKind::App => i18n("App ID"),
        RowKind::Cgroup => i18n("Name"),
        _ => i18n("PID"),
    };
    let id_value = match node.kind {
        RowKind::App => node
            .key
            .split_once("/a")
            .map_or_else(String::new, |(_, id)| id.to_owned()),
        RowKind::Cgroup => node.name.clone(),
        _ => node.pid.to_string(),
    };
    let mut identity = vec![(id_label, id_value), (i18n("Type"), kind)];
    if !node.command_line.is_empty() {
        identity.push((i18n("Command Line"), node.command_line.clone()));
    }
    let resources = [
        (i18n("CPU"), format!("{}%", s.cpu_usage.round() as u32)),
        (
            i18n("Memory"),
            h(s.memory_usage as f32, DataType::MemoryBytes),
        ),
        (i18n("Swap"), h(s.swap_usage as f32, DataType::MemoryBytes)),
        (
            i18n("Drives"),
            h(s.disk_usage, DataType::DriveBytesPerSecond),
        ),
        (
            i18n("Network"),
            h(s.network_usage, DataType::NetworkBytesPerSecond),
        ),
        (i18n("GPU"), usage.gpu.usage.text()),
        (i18n("GPU engine"), usage.gpu.usage.engine_text()),
    ];
    let gpu_memory = [
        (
            i18n("GPU Memory"),
            usage.gpu.memory,
            usage.gpu.memory_state,
            usage.gpu.memory_tooltip(usage.gpu.memory_state),
        ),
        (
            i18n("Dedicated GPU memory"),
            usage.gpu.dedicated,
            usage.gpu.dedicated_state,
            mc_core::gpu::state_reason(usage.gpu.dedicated_state),
        ),
    ]
    .map(|(label, value, state, tooltip)| {
        let value = mc_core::gpu::format_memory_value(value, state, |value| {
            h(value as f32, DataType::MemoryBytes)
        });
        (label, value, tooltip)
    });
    let mut close = false;
    let title = i18n("Properties");
    let keyboard_owned = dialog::window_has_focus(ctx, Id::new("process-details"));
    let open = dialog::window(
        ctx,
        Id::new("process-details"),
        &title,
        |ui| {
            dialog::scroll(ui, |ui| {
                ui.horizontal(|ui| {
                    let size = if matches!(&node.icon, mc_core::table::RowIcon::Service(_)) {
                        metrics::DIALOG_SERVICE_ICON
                    } else {
                        metrics::DIALOG_ICON
                    };
                    row_icon(ui, cx, &node.icon, size);
                    ui.add_space(8.);
                    let response = ui.add(egui::Label::new(&node.name).selectable(false).wrap());
                    paint::copy_value(ui, response.rect, &node.name);
                });
                // Both groups share the value column
                let labels = identity
                    .iter()
                    .chain(&resources)
                    .map(|(label, _)| label)
                    .chain(gpu_memory.iter().map(|(label, _, _)| label));
                let label_width = dialog::labels_width(ui, labels.map(|label| label.as_str()));
                dialog::separator(ui);
                for (label, value) in &identity {
                    dialog::property(ui, label_width, label, value, None);
                }
                dialog::separator(ui);
                ui.label(i18n("Resource Usage"));
                for (label, value) in &resources {
                    dialog::property(ui, label_width, label, value, None);
                }
                for (label, value, tooltip) in &gpu_memory {
                    dialog::property(ui, label_width, label, value, Some(tooltip));
                }
            });
        },
        |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
    );
    // This is nonmodal. Enter/Escape in the main window must not dismiss it;
    // a focused Close button still supports ordinary keyboard activation.
    open && !close && !(keyboard_owned && dialog::consume_initial_key(ctx, egui::Key::Escape))
}

fn shortcuts(ctx: &Context) -> bool {
    let sections: [(&str, &[(&str, &str)]); 4] = [
        (
            n_("Global"),
            &[
                (n_("Open Menu"), "F10"),
                (n_("Close Window"), "Ctrl+Q, Ctrl+W"),
                (n_("Show Keyboard Shortcuts"), "Ctrl+?"),
                (n_("Show Performance Page"), "Alt+1, Ctrl+1"),
                (n_("Show Apps Page"), "Alt+2, Ctrl+2"),
                (n_("Show Services Page"), "Alt+3, Ctrl+3"),
                ("Show System Information", "Ctrl+A"),
                (n_("Toggle Sidebar"), "F9, Ctrl+T"),
                ("Pause Updates", "Ctrl"),
            ],
        ),
        (
            n_("Performance Page"),
            &[
                (n_("Copy Device Information"), "Ctrl+C"),
                (n_("Toggle Summary Mode"), "Ctrl+M"),
                (n_("Select a Device"), "F1...F8"),
            ],
        ),
        (
            n_("Apps Page"),
            &[
                (n_("Search"), "Ctrl+F"),
                (n_("Collapse All"), "Ctrl+L"),
                (n_("Stop App or Process"), "Ctrl+E"),
                (n_("Force Stop App or Process"), "Ctrl+X"),
                (n_("Show Details Dialog"), "Ctrl+I"),
            ],
        ),
        (
            n_("Services Page"),
            &[
                (n_("Search"), "Ctrl+F"),
                (n_("Collapse All"), "Ctrl+L"),
                (n_("Start Service"), "Ctrl+S"),
                (n_("Stop Service"), "Ctrl+E"),
                (n_("Restart Service"), "Ctrl+R"),
                (n_("Show Details Dialog"), "Ctrl+I"),
            ],
        ),
    ];
    let mut close = false;
    let content = |ui: &mut Ui| {
        let keys_width = sections
            .iter()
            .flat_map(|(_, items)| items.iter())
            .map(|(_, keys)| dialog::label_width(ui, keys))
            .fold(0., f32::max);
        let label_width = ui.available_width() - keys_width - metrics::DIALOG_LABEL_GAP;
        for (index, (title, items)) in sections.into_iter().enumerate() {
            if index > 0 {
                dialog::separator(ui);
            }
            ui.label(i18n(title));
            for (label, keys) in items {
                dialog::row(ui, label_width, &i18n(label), |ui| {
                    ui.label(*keys);
                });
                if *label == "Pause Updates" {
                    dialog::caption(ui, i18n("Hold to pause"));
                }
            }
        }
    };
    let open = dialog::modal(
        ctx,
        Id::new("shortcuts"),
        &i18n("Keyboard Shortcuts"),
        |ui| dialog::scroll(ui, content),
        |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
    );
    open && !close && !dialog::default_pressed(ctx, Id::new("shortcuts"))
}

fn about_app(ctx: &Context, cx: &mut Cx) -> bool {
    let mut close = false;
    let title = i18n_f("About {}", &[crate::APP_NAME]);
    let content = |ui: &mut Ui| {
        ui.horizontal(|ui| {
            if let Some(logo) = cx.icons.app_logo(ui.ctx(), metrics::DIALOG_ICON) {
                ui.image((logo.id(), egui::Vec2::splat(metrics::DIALOG_ICON)));
            }
            ui.add_space(8.);
            ui.vertical(|ui| {
                ui.label(crate::APP_NAME);
                dialog::caption(ui, crate::VERSION);
            });
        });
        dialog::separator(ui);
        dialog::caption(ui, "GNU General Public License v3.0");
        let credits = i18n("translator-credits");
        if credits != n_("translator-credits") {
            dialog::caption(ui, credits);
        }

        // Project contributor credit, separate from the retained upstream attribution.
        if ui.link("imakiri · #19, #21, #23, #25, #26").clicked() {
            cx.send(Command::OpenUrl("https://github.com/imakiri".into()));
        }

        // The statistics backend and much of the logic come from Mission Center
        dialog::separator(ui);
        ui.label(i18n("Based on Mission Center"));
        dialog::caption(
            ui,
            i18n(
                "Uses the Mission Center statistics backend (magpie) and code from the Mission Center project.",
            ),
        );
        dialog::caption(ui, "© 2023-2025 Mission Center Developers");
        dialog::caption(ui, "Romeo Calota, QwertyChouskie, jojo2357, Jan Luca");
        if ui.link("https://missioncenter.io").clicked() {
            cx.send(Command::OpenUrl("https://missioncenter.io".into()));
        }

        dialog::separator(ui);
        ui.label(i18n("Standing on the shoulders of giants"));
        for line in [
            "egui https://github.com/emilk/egui",
            "NVTOP https://github.com/Syllo/nvtop",
            "Open Sans (SIL OFL 1.1)",
            i18n("And many more... Thank you all!").as_str(),
        ] {
            dialog::caption(ui, line);
        }
    };
    let open = dialog::modal(
        ctx,
        Id::new("about-app"),
        &title,
        |ui| dialog::scroll(ui, content),
        |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
    );
    open && !close && !dialog::default_pressed(ctx, Id::new("about-app"))
}

fn about_system(ctx: &Context, cx: &mut Cx, about: Option<&About>) -> bool {
    let groups = about.map(crate::smart::about_groups);
    let content = |ui: &mut Ui| {
        let Some(groups) = &groups else {
            ui.vertical_centered(|ui| ui.spinner());
            return;
        };
        let known = |rows: &[(String, Option<String>)]| {
            rows.iter()
                .filter_map(|(label, value)| Some((label.clone(), value.clone()?)))
                .collect::<Vec<_>>()
        };
        let groups: Vec<_> = groups
            .iter()
            .map(|(title, rows)| (title, known(rows)))
            .filter(|(_, rows)| !rows.is_empty())
            .collect();
        if groups.is_empty() {
            ui.label(i18n("N/A"));
        }
        let labels = groups.iter().flat_map(|(_, rows)| rows);
        let label_width = dialog::labels_width(ui, labels.map(|(label, _)| label.as_str()));
        for (index, (title, rows)) in groups.iter().enumerate() {
            if index > 0 {
                dialog::separator(ui);
            }
            ui.label(*title);
            for (label, value) in rows {
                dialog::property(ui, label_width, label, value, None);
            }
        }
    };
    let mut close = false;
    let mut copy = false;
    let open = dialog::modal(
        ctx,
        Id::new("about-system"),
        &i18n("System Information"),
        |ui| dialog::scroll(ui, content),
        |ui| {
            close = dialog::button(ui, &i18n("Close"), true, true).clicked();
            copy = dialog::button(ui, &i18n("Copy All"), groups.is_some(), false).clicked();
        },
    );
    if copy && let Some(groups) = &groups {
        cx.send(Command::CopyText(crate::smart::about_copy_all(groups)));
    }
    open && !close && !dialog::default_pressed(ctx, Id::new("about-system"))
}
