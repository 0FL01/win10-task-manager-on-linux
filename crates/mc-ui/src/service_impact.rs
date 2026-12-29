/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! Question before a service is stopped or restarted that takes other things down with it (own
//! design). A service that nothing depends on is stopped without it.

use egui::{Context, Id, Key, Ui};
use mc_core::i18n::{i18n, i18n_f};
use mc_magpie::{Request, ServiceImpact};

use crate::win10::dialog;

const NAMES_SHOWN: usize = 8;

struct Question {
    action: Request,
    unit: String,
    /// Programs that lose their windows, by the names of the Processes tab
    programs: Vec<String>,
    /// Other processes that lose their connection to the display
    other_clients: usize,
    /// Names of the services that stop too
    services: Vec<String>,
    /// Why the impact is not known
    error: Option<String>,
}

#[derive(Default)]
pub struct ServiceImpactDialog {
    open: Option<Question>,
}

impl ServiceImpactDialog {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Asks about an action. Returns the action if there is nothing to ask. `app_name` gives the
    /// app a process belongs to.
    pub fn ask(
        &mut self,
        action: Request,
        unit: String,
        impact: Result<ServiceImpact, String>,
        app_name: impl Fn(u32) -> Option<String>,
    ) -> Option<Request> {
        let (impact, error) = match impact {
            Ok(impact) if impact.is_empty() => return Some(action),
            Ok(impact) => (impact, None),
            Err(error) => (ServiceImpact::default(), Some(error)),
        };
        let mut programs = Vec::new();
        let mut other_clients = 0;
        for client in &impact.display_clients {
            match app_name(client.pid) {
                Some(name) if programs.contains(&name) => {}
                Some(name) => programs.push(name),
                None => other_clients += 1,
            }
        }
        programs.sort_by_key(|name| name.to_lowercase());
        let displays = !impact.display_clients.is_empty();
        self.open = Some(Question {
            action,
            unit,
            programs,
            other_clients,
            services: service_names(&impact.units, displays),
            error,
        });
        None
    }

    /// Returns the action once the user confirms it.
    pub fn ui(&mut self, ctx: &Context) -> Option<Request> {
        let question = self.open.as_ref()?;
        let restart = matches!(question.action, Request::RestartService(_));
        let title = if restart {
            i18n("Restart service")
        } else {
            i18n("Stop service")
        };
        let (mut confirmed, mut cancelled) = (false, false);
        let open = dialog::window(
            ctx,
            Id::new("service-impact"),
            &title,
            |ui| question_ui(ui, question),
            |ui| {
                cancelled = dialog::button(ui, &i18n("Cancel"), true, true).clicked();
                let label = if restart {
                    i18n("Restart anyway")
                } else {
                    i18n("Stop anyway")
                };
                confirmed = dialog::button(ui, &label, true, false).clicked();
            },
        );
        // Enter presses the default button
        let keys = ctx.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter));
        if confirmed {
            return self.open.take().map(|question| question.action);
        }
        if cancelled || keys || !open {
            self.open = None;
        }
        None
    }
}

/// Names of units for people. The desktop runs every app it starts in a unit `app-ID@RANDOM.service`
/// or `app-ID-RANDOM.scope`. These are left out when `apps_named`, as the apps are listed already;
/// otherwise the ID is their name.
fn service_names(units: &[String], apps_named: bool) -> Vec<String> {
    let mut names: Vec<String> = units
        .iter()
        .filter_map(|unit| {
            let name = unit.strip_suffix(".service").unwrap_or(unit);
            let Some(app) = name.strip_prefix("app-") else {
                return Some(name.to_owned());
            };
            let id = match app.strip_suffix(".scope") {
                Some(scope) => scope.rsplit_once('-').map_or(scope, |(id, _)| id),
                None => app.split('@').next().unwrap_or(app),
            };
            // systemd writes a dash inside a name as `\x2d`
            (!apps_named).then(|| id.replace("\\x2d", "-"))
        })
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// The first names and how many are left, `more` of them without a name.
fn names(names: &[String], more: usize) -> String {
    let shown = names.len().min(NAMES_SHOWN);
    let list = names[..shown].join(", ");
    match names.len() - shown + more {
        0 => list,
        left => i18n_f("{} and {} more", &[&list, &left.to_string()]),
    }
}

fn question_ui(ui: &mut Ui, question: &Question) {
    ui.label(&question.unit);
    if let Some(error) = &question.error {
        ui.label(i18n("Could not find out what depends on this service:"));
        dialog::caption(ui, error);
        return;
    }
    let displays = !question.programs.is_empty() || question.other_clients > 0;
    if displays {
        ui.label(i18n(
            "Other programs show their windows through this service. They will most likely close, and unsaved work in them will be lost.",
        ));
        if question.programs.is_empty() {
            dialog::caption(
                ui,
                i18n_f("Processes: {}", &[&question.other_clients.to_string()]),
            );
        } else {
            dialog::caption(ui, names(&question.programs, question.other_clients));
        }
    }
    if !question.services.is_empty() {
        let count = question.services.len();
        ui.label(i18n_f(
            "Services that stop or restart with it: {}",
            &[&count.to_string()],
        ));
        // A line each: in running text the long names break at their dashes
        let mut lines = question.services[..count.min(NAMES_SHOWN)].join("\n");
        if count > NAMES_SHOWN {
            lines.push_str("\n…");
        }
        dialog::caption(ui, lines);
    }
    if displays {
        ui.label(i18n(
            "If this is your desktop, log out and log in again instead.",
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_magpie::DisplayClient;

    fn ask(impact: Result<ServiceImpact, String>) -> (Option<Request>, ServiceImpactDialog) {
        let mut dialog = ServiceImpactDialog::default();
        let action = dialog.ask(Request::StopService(1), "a.service".into(), impact, |pid| {
            (pid < 10).then(|| "Kate".to_owned())
        });
        (action, dialog)
    }

    #[test]
    fn only_a_service_with_an_impact_is_asked_about() {
        let (action, dialog) = ask(Ok(ServiceImpact::default()));
        assert_eq!(action, Some(Request::StopService(1)));
        assert!(!dialog.is_open());

        let (action, dialog) = ask(Err("no answer".into()));
        assert!(action.is_none() && dialog.is_open(), "unknown is not none");

        let client = |pid| DisplayClient {
            pid,
            name: "x".into(),
        };
        let (action, dialog) = ask(Ok(ServiceImpact {
            units: vec![],
            display_clients: vec![client(1), client(2), client(30)],
        }));
        assert_eq!(action, None);
        let question = dialog.open.unwrap();
        assert_eq!(question.programs, ["Kate"], "one app, two processes");
        assert_eq!(question.other_clients, 1);
    }

    #[test]
    fn apps_are_not_listed_as_services_again() {
        let units = [
            "plasma-plasmashell.service",
            "app-org.kde.kate@64a88d68.service",
            "app-org.kde.kate@e2ae493c.service",
            "app-org.kde.konsole-746580.scope",
            "app-brave\\x2dbrowser@02f4.service",
            "gvfs-daemon.service",
        ]
        .map(str::to_owned);
        assert_eq!(
            service_names(&units, true),
            ["gvfs-daemon", "plasma-plasmashell"]
        );
        assert_eq!(
            service_names(&units, false),
            [
                "brave-browser",
                "gvfs-daemon",
                "org.kde.kate",
                "org.kde.konsole",
                "plasma-plasmashell"
            ]
        );
    }

    #[test]
    fn long_lists_are_cut() {
        let list: Vec<String> = (0..10).map(|i| i.to_string()).collect();
        assert_eq!(names(&list[..2], 0), "0, 1");
        assert_eq!(names(&list, 3), "0, 1, 2, 3, 4, 5, 6, 7 and 5 more");
    }
}
