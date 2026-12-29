/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! Dialog of the jobs of the root helper (own design), "Return from swap to memory" and the
//! release of the GPU driver's pool: password wait, progress, problems. A job that completes
//! closes it, the table shows the result.

use egui::{Context, Id, Key, Ui};
use mc_core::format::{DataType, to_human_readable_nice};
use mc_core::i18n::{i18n, i18n_f};
use mc_magpie::{Request, SWAP_IN_RESERVE, SwapInOutcome, SwapInStatus, SwapInTarget};

use crate::cx::Command;
use crate::win10::dialog;

/// Swapped processes of one table row.
#[derive(Debug, Clone, PartialEq)]
pub struct SwapInRequest {
    pub name: String,
    pub targets: Vec<SwapInTarget>,
    /// Bytes in swap
    pub swapped: u64,
}

#[derive(Debug)]
enum State {
    /// Refused before asking for the password
    NotEnoughMemory {
        swapped: u64,
        room: u64,
    },
    Helper(SwapInStatus),
}

impl State {
    fn is_active(&self) -> bool {
        matches!(self, State::Helper(status) if status.is_active())
    }
}

#[derive(Debug)]
struct Open {
    title: String,
    /// What it is about, empty if the title says it
    name: String,
    state: State,
}

#[derive(Default)]
pub struct SwapInDialog {
    open: Option<Open>,
}

fn bytes(value: u64) -> String {
    to_human_readable_nice(value as f32, &DataType::MemoryBytes)
}

impl SwapInDialog {
    pub fn is_active(&self) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.state.is_active())
    }

    /// Opens the dialog. Returns the request for the helper if the memory fits in RAM.
    pub fn start(&mut self, request: SwapInRequest, ram_available: u64) -> Option<Request> {
        if self.is_active() {
            return None;
        }
        let room = ram_available.saturating_sub(SWAP_IN_RESERVE);
        let fits = request.swapped <= room;
        let state = if fits {
            State::Helper(SwapInStatus::Authorizing)
        } else {
            State::NotEnoughMemory {
                swapped: request.swapped,
                room,
            }
        };
        self.open = Some(Open {
            title: i18n("Return from swap to memory"),
            name: request.name,
            state,
        });
        fits.then_some(Request::SwapIn(request.targets))
    }

    /// Opens the dialog for the release of the GPU driver's pool. Returns the request.
    pub fn start_gpu_pool_release(&mut self) -> Option<Request> {
        if self.is_active() {
            return None;
        }
        self.open = Some(Open {
            title: i18n("Return to the system"),
            name: i18n("RAM kept by the GPU driver for reuse"),
            state: State::Helper(SwapInStatus::Authorizing),
        });
        Some(Request::ReleaseGpuPool)
    }

    /// Problem of the helper outside its jobs.
    pub fn show_error(&mut self, title: String, message: String) {
        if !self.is_active() {
            self.open = Some(Open {
                title,
                name: String::new(),
                state: State::Helper(SwapInStatus::Failed(message)),
            });
        }
    }

    pub fn fail(&mut self, message: String) {
        if let Some(open) = &mut self.open {
            open.state = State::Helper(SwapInStatus::Failed(message));
        }
    }

    pub fn update(&mut self, status: SwapInStatus) {
        let done = matches!(
            status,
            SwapInStatus::Finished {
                outcome: SwapInOutcome::Completed | SwapInOutcome::Cancelled,
                ..
            }
        );
        if done {
            self.open = None;
        } else if let Some(open) = &mut self.open {
            open.state = State::Helper(status);
        }
    }

    pub fn ui(&mut self, ctx: &Context, commands: &mut Vec<Command>) {
        let Some(Open { title, name, state }) = &self.open else {
            return;
        };
        let active = state.is_active();
        let mut close = false;
        let open = dialog::window(
            ctx,
            Id::new("swap-in"),
            title,
            |ui| {
                if !name.is_empty() {
                    ui.label(name);
                }
                state_ui(ui, state);
            },
            |ui| {
                let label = i18n(if active { "Cancel" } else { "Close" });
                close = dialog::button(ui, &label, true, !active).clicked();
            },
        );
        if close || !open || ctx.input(|i| i.key_pressed(Key::Escape)) {
            if active {
                commands.push(Command::Magpie(Request::CancelSwapIn));
            } else {
                self.open = None;
            }
        }
    }
}

fn state_ui(ui: &mut Ui, state: &State) {
    let status = match state {
        State::NotEnoughMemory { swapped, room } => {
            ui.label(i18n_f(
                "Not enough available memory: {} in swap, {} can be used.",
                &[&bytes(*swapped), &bytes(*room)],
            ));
            return;
        }
        State::Helper(status) => status,
    };
    match status {
        SwapInStatus::Authorizing => {
            ui.label(i18n("Waiting for authorization…"));
        }
        SwapInStatus::Running { done, total } => {
            dialog::progress(ui, *done as f32 / (*total).max(1) as f32);
            // Zero until the helper has counted, and for a job without progress
            if *total > 0 {
                ui.label(format!("{} / {}", bytes(*done), bytes(*total)));
            }
        }
        SwapInStatus::Finished {
            outcome: SwapInOutcome::Incomplete,
            after,
            ..
        } => {
            ui.label(i18n_f("Left in swap: {}.", &[&bytes(*after)]));
        }
        SwapInStatus::Finished { after, .. } => {
            ui.label(i18n_f(
                "Stopped to keep memory available for other programs. Left in swap: {}.",
                &[&bytes(*after)],
            ));
        }
        SwapInStatus::NotAuthorized => {
            ui.label(i18n("Authorization was not granted."));
        }
        SwapInStatus::Unavailable => {
            ui.label(i18n(
                "Not available for recorded data and in the Flatpak build.",
            ));
        }
        SwapInStatus::Failed(message) => {
            ui.label(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(swapped: u64) -> SwapInRequest {
        SwapInRequest {
            name: "test".into(),
            targets: vec![],
            swapped,
        }
    }

    #[test]
    fn memory_that_does_not_fit_is_refused_without_a_password() {
        let mut dialog = SwapInDialog::default();
        assert_eq!(
            dialog.start(request(2), SWAP_IN_RESERVE + 1),
            None,
            "the reserve stays free"
        );
        assert!(dialog.open.is_some() && !dialog.is_active());
        assert!(dialog.start(request(1), SWAP_IN_RESERVE + 1).is_some());
        assert!(dialog.is_active());
        assert!(
            dialog.start(request(1), u64::MAX).is_none(),
            "one at a time"
        );
    }

    #[test]
    fn the_gpu_pool_is_released_by_the_same_helper() {
        let mut dialog = SwapInDialog::default();
        assert_eq!(
            dialog.start_gpu_pool_release(),
            Some(Request::ReleaseGpuPool)
        );
        assert!(dialog.is_active());
        assert!(dialog.start_gpu_pool_release().is_none(), "one at a time");
        dialog.update(SwapInStatus::Finished {
            outcome: SwapInOutcome::Completed,
            before: 2,
            after: 0,
        });
        assert!(dialog.open.is_none());
    }

    #[test]
    fn only_problems_stay_on_screen() {
        let finished = |outcome| SwapInStatus::Finished {
            outcome,
            before: 2,
            after: 1,
        };
        for (status, stays) in [
            (finished(SwapInOutcome::Completed), false),
            (finished(SwapInOutcome::Cancelled), false),
            (finished(SwapInOutcome::LowMemory), true),
            (SwapInStatus::NotAuthorized, true),
        ] {
            let mut dialog = SwapInDialog::default();
            dialog.start(request(1), u64::MAX);
            dialog.update(status);
            assert_eq!(dialog.open.is_some(), stays);
            assert!(!dialog.is_active());
        }
    }
}
