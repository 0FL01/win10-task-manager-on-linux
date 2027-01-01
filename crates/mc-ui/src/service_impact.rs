/* Copyright 2027 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! Universal confirmation for service Stop/Restart; optional evidence is never permission.
use std::time::{Duration, Instant};

use egui::{Context, Id, Key, Ui};
use mc_core::i18n::i18n;
use mc_magpie::{Request, ServiceAction, ServiceImpact, ServiceTarget};

use crate::win10::dialog::{self, ModalOptions};

#[derive(Debug)]
struct Question {
    token: u64,
    target: ServiceTarget,
    action: ServiceAction,
    evidence: Option<ServiceImpact>,
    started: Instant,
}

#[derive(Clone, Copy)]
enum ReceiptFence {
    AwaitingFrame,
    Through(u64),
}

#[derive(Default)]
pub(crate) struct ServiceImpactDialog {
    next: u64,
    question: Option<Question>,
    pending: Option<(u64, ServiceTarget, Instant)>,
    receipt_fence: Option<ReceiptFence>,
    rejected: bool,
}

impl ServiceImpactDialog {
    pub(crate) fn is_open(&self) -> bool {
        self.question.is_some() || self.pending.is_some() || self.rejected
    }

    /// The first accepted click owns the dialog. Later commands cannot replace it.
    pub(crate) fn ask(&mut self, target: ServiceTarget, action: ServiceAction) -> Option<Request> {
        if self.is_open() {
            return None;
        }
        self.next = self.next.wrapping_add(1);
        self.question = Some(Question {
            token: self.next,
            target: target.clone(),
            action,
            evidence: None,
            started: Instant::now(),
        });
        Some(Request::InspectServiceImpact {
            token: self.next,
            target,
        })
    }

    pub(crate) fn unavailable(&mut self) {
        if let Some(question) = &mut self.question {
            question.evidence = Some(ServiceImpact {
                incomplete: true,
                ..Default::default()
            });
        }
    }

    pub(crate) fn receive(&mut self, token: u64, target: &ServiceTarget, impact: ServiceImpact) {
        if let Some(question) = &mut self.question
            && question.token == token
            && &question.target == target
            && question.evidence.is_none()
        {
            question.evidence = Some(impact);
        }
    }

    pub(crate) fn rejected(&mut self) {
        self.question = None;
        self.pending = None;
        self.receipt_fence = None;
        self.rejected = true;
    }

    pub(crate) fn action_result(&mut self, token: u64, accepted: bool) {
        if self.receipt_fence.is_none()
            && self
                .pending
                .as_ref()
                .is_some_and(|(current, _, _)| *current == token)
        {
            if accepted {
                // Ingest may finish before App::ui handles input. Keep the pending
                // modal through that frame so queued input cannot reach controls
                // that were behind the modal when the input was generated.
                self.receipt_fence = Some(ReceiptFence::AwaitingFrame);
            } else {
                self.rejected();
            }
        }
    }

    /// The frame number, unlike the pass number, stays constant over egui
    /// repasses. Do not release input ownership in a second pass of the same frame.
    pub(crate) fn begin_frame(&mut self, frame: u64) {
        match self.receipt_fence {
            Some(ReceiptFence::AwaitingFrame) => {
                self.receipt_fence = Some(ReceiptFence::Through(frame));
            }
            Some(ReceiptFence::Through(previous)) if previous != frame => {
                self.receipt_fence = None;
                self.pending = None;
            }
            _ => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn pending_token_for_test(&self) -> Option<u64> {
        self.pending.as_ref().map(|(token, _, _)| *token)
    }

    fn cancel(&mut self) {
        self.question = None;
        self.pending = None;
        self.receipt_fence = None;
        self.rejected = false;
    }

    fn confirm(&mut self, current: impl FnOnce(u64) -> Option<ServiceTarget>) -> Option<Request> {
        self.question.as_ref()?.evidence.as_ref()?;
        let question = self.question.take()?;
        if current(question.target.id).as_ref() != Some(&question.target) {
            self.rejected();
            return None;
        }
        let now = Instant::now();
        self.pending = Some((question.token, question.target.clone(), now));
        Some(Request::ConfirmedServiceAction {
            token: question.token,
            expires_at: now + Duration::from_secs(3),
            target: question.target,
            action: question.action,
        })
    }

    pub(crate) fn ui(
        &mut self,
        ctx: &Context,
        current: impl FnOnce(u64) -> Option<ServiceTarget>,
    ) -> Option<Request> {
        if self.rejected {
            let mut close = false;
            let open = dialog::modal(
                ctx,
                Id::new("service-impact-rejected"),
                &i18n("Service"),
                |ui| {
                    ui.label(i18n("The service action was not acknowledged. Refresh the service state before trying again."));
                },
                |ui| close = dialog::button(ui, &i18n("Close"), true, true).clicked(),
            );
            if !open || close || dialog::default_pressed(ctx, Id::new("service-impact-rejected")) {
                self.cancel();
            }
            return None;
        }
        if let Some((_, target, started)) = &self.pending {
            if self.receipt_fence.is_some() {
                // Render one final modal frame, then clear the acknowledged
                // operation on the next actual frame even without new readings.
                ctx.request_repaint();
            } else {
                let remaining = Duration::from_secs(30).saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    self.rejected();
                    ctx.request_repaint();
                    return None;
                }
                ctx.request_repaint_after(remaining);
            }
            // The request is on its way, there is nothing to cancel
            let options = ModalOptions {
                closable: false,
                ..Default::default()
            };
            dialog::modal_with(
                ctx,
                Id::new("service-impact-pending"),
                &i18n("Waiting"),
                options,
                |ui| {
                    ui.label(&target.name);
                },
                |_| {},
            );
            return None;
        }
        let question = self.question.as_mut()?;
        if question.evidence.is_none() {
            let remaining = Duration::from_secs(3).saturating_sub(question.started.elapsed());
            if remaining.is_zero() {
                question.evidence = Some(ServiceImpact {
                    incomplete: true,
                    ..Default::default()
                });
            } else {
                // One deadline repaint, not a spin animation while the worker runs.
                ctx.request_repaint_after(remaining);
            }
        }
        let restart = question.action == ServiceAction::Restart;
        let title = if restart {
            i18n("Restart service")
        } else {
            i18n("Stop service")
        };
        let answer = if restart {
            i18n("Restart anyway")
        } else {
            i18n("Stop anyway")
        };
        let content = |ui: &mut Ui| {
            let scope = if question.target.user {
                i18n("User Services")
            } else {
                i18n("System Services")
            };
            dialog::properties(ui, &[(scope, question.target.name.clone())]);
            dialog::separator(ui);
            ui.label(i18n("Other services or applications may stop, and your desktop session may end. Unsaved work may be lost."));
            ui.label(i18n(
                "If this service manages your desktop session, log out normally instead.",
            ));
            if restart && !question.target.running {
                ui.label(i18n(
                    "Restarting a stopped service may start it and stop conflicting services.",
                ));
            }
            dialog::separator(ui);
            match &question.evidence {
                None => {
                    ui.label(i18n("Checking service dependencies…"));
                }
                Some(impact) => {
                    if !impact.units.is_empty() {
                        ui.label(i18n("Potentially affected systemd units:"));
                        for name in &impact.units {
                            dialog::caption(ui, name);
                        }
                    }
                    if impact.incomplete {
                        ui.label(i18n(
                            "Service dependency information is unavailable or incomplete.",
                        ));
                    } else if impact.units.is_empty() {
                        ui.label(i18n("No active stop-propagation dependencies were found."));
                    }
                }
            }
            dialog::caption(
                ui,
                i18n(
                    "This check cannot identify every affected application or predict whether a restart will succeed.",
                ),
            );
        };
        let mut cancel = false;
        let mut confirm = false;
        let open = dialog::modal(
            ctx,
            Id::new("service-impact"),
            &title,
            |ui| dialog::scroll(ui, content),
            |ui| {
                cancel = dialog::button(ui, &i18n("Cancel"), true, true).clicked();
                confirm = dialog::button(ui, &answer, question.evidence.is_some(), false)
                    .clicked_by(egui::PointerButton::Primary);
            },
        );
        // Escape, Enter, the close button or explicit Cancel win over any confirmation.
        // Confirm only through a deliberate click, never Enter, even on the focused button.
        // Escape is checked here too: the dialog takes it only from its second frame on.
        let cancel_key = ctx.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter));
        if !open || cancel || cancel_key {
            self.cancel();
            return None;
        }
        if confirm {
            return self.confirm(current);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str, id: u64) -> ServiceTarget {
        ServiceTarget {
            id,
            name: name.into(),
            user: true,
            running: true,
            pid: Some(50),
        }
    }

    #[test]
    fn one_question_owns_token_and_empty_or_unknown_never_dispatches() {
        let mut dialog = ServiceImpactDialog::default();
        let a = target("a.service", 1);
        let b = target("b.service", 2);
        let Some(Request::InspectServiceImpact { token, .. }) =
            dialog.ask(a.clone(), ServiceAction::Stop)
        else {
            panic!("no query")
        };
        assert!(dialog.ask(b.clone(), ServiceAction::Restart).is_none());
        dialog.receive(token, &b, ServiceImpact::default());
        assert!(dialog.question.as_ref().unwrap().evidence.is_none());
        dialog.receive(token, &a, ServiceImpact::default());
        assert!(dialog.is_open());
        assert!(dialog.question.as_ref().unwrap().evidence.is_some());
        let Some(Request::ConfirmedServiceAction {
            token: confirmed,
            target: resolved,
            action,
            expires_at,
        }) = dialog.confirm(|_| Some(a.clone()))
        else {
            panic!("confirmation did not submit");
        };
        assert_eq!(
            (confirmed, resolved, action),
            (token, a, ServiceAction::Stop)
        );
        assert!(expires_at > Instant::now());
        assert!(dialog.is_open());
        assert!(dialog.ask(b.clone(), ServiceAction::Restart).is_none());
        dialog.action_result(token.wrapping_add(1), false);
        assert!(dialog.is_open());
        dialog.action_result(token, true);
        assert!(dialog.is_open());
        dialog.begin_frame(10);
        assert!(dialog.is_open());
        // A contradictory later duplicate and another layout pass must not
        // change the accepted operation or let other actions through.
        dialog.action_result(token, false);
        dialog.begin_frame(10);
        assert!(dialog.is_open());
        assert!(!dialog.rejected);
        assert!(dialog.ask(b.clone(), ServiceAction::Restart).is_none());
        dialog.begin_frame(11);
        assert!(!dialog.is_open());
        assert!(dialog.confirm(|_| Some(b.clone())).is_none());
    }

    #[test]
    fn cancelled_and_old_result_cannot_replace_new_action() {
        let mut dialog = ServiceImpactDialog::default();
        let a = target("a.service", 1);
        let b = target("b.service", 2);
        dialog.ask(a.clone(), ServiceAction::Stop);
        let old = dialog.next;
        dialog.cancel();
        dialog.receive(old, &a, ServiceImpact::default());
        assert!(!dialog.is_open());
        dialog.ask(b.clone(), ServiceAction::Restart);
        dialog.receive(old, &a, ServiceImpact::default());
        assert!(dialog.question.as_ref().unwrap().evidence.is_none());
        dialog.unavailable();
        assert!(
            dialog
                .question
                .as_ref()
                .unwrap()
                .evidence
                .as_ref()
                .unwrap()
                .incomplete
        );
        assert!(dialog.confirm(|_| Some(a)).is_none());
        assert!(dialog.rejected);
    }
}
