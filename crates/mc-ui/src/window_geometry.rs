/* SPDX-License-Identifier: GPL-3.0-or-later */

//! Normal-window geometry is a preference, not the last size offered by the WM.
//! Keep compositor-constrained geometry out of persistent settings.

use egui::Vec2;

use crate::win10::metrics;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowOutput {
    /// No reliable native output observation (also used by offscreen harnesses).
    #[default]
    Unknown,
    Available,
    Unavailable,
    /// Material display topology, mode or scale change.
    Reconnected,
    /// The window moved to an output already present in the topology.
    Moved,
}

// Coalesce resize/configure events that can arrive before the corresponding
// native output notification. This also avoids writing every drag increment.
// It is a quiet interval, not a sleep in the event loop.
const SETTLE: f64 = 0.35;
// A refused or delayed resize must not start a request loop.
const ACK_TIMEOUT: f64 = 2.0;
const USER_INTENT_TIMEOUT: f64 = 5.0;

#[derive(Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Startup,
    Normal,
    Waiting {
        ready_at: f64,
        allow_restore: bool,
    },
    Requested {
        until: f64,
        ack_since: Option<f64>,
    },
    /// A startup clamp, tiling arrangement or refused request is not a new
    /// preference. Never promote it just because the next frame is identical.
    Protected {
        anchor: Vec2,
        quiet_until: f64,
        restore_when_fits: bool,
    },
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    size: Vec2,
    since: f64,
    explicit: bool,
}

#[derive(Clone, Copy, Debug)]
struct Intent {
    initial: Vec2,
    until: f64,
}

#[derive(Debug, Default)]
pub(crate) struct Geometry {
    phase: Phase,
    output: WindowOutput,
    candidate: Option<Candidate>,
    user_intent: Option<Intent>,
    hidden: bool,
    non_normal: bool,
    imposed: [Option<Vec2>; 8],
    imposed_next: usize,
    imposed_guard_until: f64,
}

#[derive(Default, Debug)]
pub(crate) struct Change {
    pub save: Option<Vec2>,
    pub request: Option<Vec2>,
    /// Absolute deadline in egui input-time seconds; none in steady state.
    pub wake_at: Option<f64>,
}

fn finite_positive(size: Vec2) -> bool {
    size.x.is_finite() && size.y.is_finite() && size.x > 0. && size.y > 0.
}

fn normal_size(size: Vec2) -> bool {
    finite_positive(size)
        && size.x >= metrics::MIN_WINDOW_SIZE[0]
        && size.y >= metrics::MIN_WINDOW_SIZE[1]
}

fn same(a: Vec2, b: Vec2) -> bool {
    // At fractional scaling, the requested logical dimensions round-trip
    // through physical integer pixels. Don't issue another command for 1pt.
    (a.x - b.x).abs() <= 1. && (a.y - b.y).abs() <= 1.
}

fn fits(size: Vec2, monitor: Option<Vec2>) -> bool {
    monitor.is_some_and(|m| finite_positive(m) && size.x <= m.x + 1. && size.y <= m.y + 1.)
}

impl Geometry {
    fn transition(&mut self, now: f64) {
        self.wait(now, true, false);
    }

    fn wait(&mut self, now: f64, allow_restore: bool, keep_user_intent: bool) {
        // Preserve the last tentative resize and imposed-size history
        // through a continuous recovery episode (detach, rebind, mode ready).
        // Clearing on every rebind loses an early configure before detach.
        let was_stable = matches!(self.phase, Phase::Normal | Phase::Startup);
        self.phase = Phase::Waiting {
            ready_at: now + SETTLE,
            allow_restore,
        };
        let pretransition = self
            .candidate
            .take()
            .filter(|candidate| !candidate.explicit);
        if was_stable {
            self.imposed = [None; 8];
            self.imposed_next = 0;
            self.imposed_guard_until = 0.;
        }
        if let Some(candidate) = pretransition {
            self.remember_imposed(candidate.size);
        }
        if !keep_user_intent || self.user_intent.is_some_and(|intent| now > intent.until) {
            self.user_intent = None;
        }
    }

    fn remember_imposed(&mut self, size: Vec2) {
        if self.imposed.iter().flatten().any(|old| same(size, *old)) {
            return;
        }
        let len = self.imposed.len();
        self.imposed[self.imposed_next % len] = Some(size);
        self.imposed_next = (self.imposed_next + 1) % len;
    }

    fn acknowledge(&mut self, now: f64) {
        self.phase = Phase::Normal;
        self.candidate = None;
        // A late duplicate of a previously imposed size can follow a
        // seemingly successful configure. Guard those known values briefly,
        // without blocking an ordinary distinct native resize.
        self.imposed_guard_until = now + ACK_TIMEOUT;
    }

    fn protect(&mut self, now: f64, anchor: Vec2, restore_when_fits: bool) {
        self.phase = Phase::Protected {
            anchor,
            quiet_until: now + SETTLE,
            restore_when_fits,
        };
        self.candidate = None;
        self.remember_imposed(anchor);
    }

    /// May run without a UI pass. Updates lifecycle only; no stale size read.
    pub fn output(&mut self, output: WindowOutput, now: f64) {
        // Unknown before tracking begins is normal (e.g. offscreen test).
        // Unknown after an attached output is not evidence that it is stable.
        let output = if output == WindowOutput::Unknown && self.output != WindowOutput::Unknown {
            WindowOutput::Unavailable
        } else {
            output
        };
        match output {
            WindowOutput::Moved => {
                // A mere move to another still-connected monitor is not a
                // request to force the old size. Guard its temporary size,
                // but resume any already pending recovery if it now fits.
                let recovering = self.phase != Phase::Normal;
                self.wait(now, recovering, true);
            }
            WindowOutput::Reconnected => self.transition(now),
            WindowOutput::Unavailable if self.output != output => self.transition(now),
            WindowOutput::Available if self.output == WindowOutput::Unavailable => {
                self.transition(now);
            }
            _ => {}
        }
        self.output = output;
    }

    pub fn hide(&mut self, now: f64) {
        if !self.hidden {
            if self.phase != Phase::Startup {
                self.transition(now);
            }
            self.hidden = true;
        }
    }

    pub fn user_resize(&mut self, size: Vec2, now: f64) {
        self.candidate = None;
        self.user_intent = Some(Intent {
            initial: size.round(),
            until: now + USER_INTENT_TIMEOUT,
        });
    }

    /// Native interactive resizing (e.g. Wayland xdg_toplevel Resizing)
    /// is user-intent evidence even when the WM owns keyboard/Alt gestures.
    /// Do not reset a CSD intent if the first configure is already resized.
    pub fn native_user_resize(&mut self, previous: Vec2, now: f64) {
        if self.user_intent.is_none_or(|intent| now > intent.until) {
            self.user_resize(previous, now);
        }
    }

    /// An explicit normal-mode restoration command has already been issued
    /// (leaving compact/summary mode). Keep its original target until it is
    /// acknowledged, or until a topology change makes that target fit again.
    pub fn mode_return(&mut self, now: f64) {
        self.non_normal = false;
        self.candidate = None;
        self.user_intent = None;
        self.imposed = [None; 8];
        self.imposed_next = 0;
        self.phase = Phase::Requested {
            until: now + ACK_TIMEOUT,
            ack_since: None,
        };
    }

    pub fn can_save_maximized(&self) -> bool {
        self.phase == Phase::Normal && self.output != WindowOutput::Unavailable && !self.hidden
    }

    pub fn user_mode_change(&mut self, now: f64) {
        self.transition(now);
    }

    /// Called only on a fresh first UI pass. Preferred is the durable normal
    /// size in logical units (not the currently mapped physical surface).
    pub fn sample(
        &mut self,
        now: f64,
        preferred: Vec2,
        size: Vec2,
        monitor: Option<Vec2>,
        hidden: bool,
        non_normal: bool,
    ) -> Change {
        let mut change = Change::default();
        if hidden {
            self.hide(now);
            return change;
        }
        if self.hidden {
            self.hidden = false;
            if self.phase != Phase::Startup {
                self.wait(now, true, true);
            }
        }
        if self.output == WindowOutput::Unavailable {
            return change;
        }
        if non_normal {
            if !self.non_normal {
                if self.phase != Phase::Startup {
                    self.transition(now);
                }
                self.non_normal = true;
            }
            return change;
        }
        if self.non_normal {
            self.non_normal = false;
            if self.phase != Phase::Startup {
                // A fresh native interactive resize can coincide with the
                // configure that leaves tiled/maximized state.
                self.wait(now, true, true);
            }
        }
        if !normal_size(size) {
            // A minimized/zero/invalid or tiny transient frame is not a
            // confirmed normal size. Invalidate any ambiguous candidate.
            self.candidate = None;
            return change;
        }
        let size = size.round();
        let monitor = monitor.filter(|m| finite_positive(*m));
        let matches = same(size, preferred);
        let constrained = monitor.is_some() && !fits(preferred, monitor);
        let explicit = self
            .user_intent
            .is_some_and(|intent| now <= intent.until && !same(size, intent.initial));
        if self.user_intent.is_some_and(|intent| now > intent.until) {
            self.user_intent = None;
        }

        // Explicit CSD resize takes precedence over recovery, provided an
        // actual new surface size follows the gesture. A click alone is not
        // permission to replace a previously clamped size.
        if explicit {
            self.phase = Phase::Normal;
            if self
                .candidate
                .is_none_or(|candidate| candidate.size != size)
                && let Some(intent) = &mut self.user_intent
            {
                intent.until = now + USER_INTENT_TIMEOUT;
            }
        } else {
            if !matches && matches!(self.phase, Phase::Waiting { .. } | Phase::Requested { .. }) {
                self.remember_imposed(size);
            }
            match &mut self.phase {
                Phase::Startup => {
                    if matches && !constrained {
                        self.phase = Phase::Normal;
                    } else {
                        // A tiling WM or startup clamp can choose a size
                        // unrelated to the startup preference. Don't promote
                        // that size just because it remained unchanged.
                        self.protect(now, size, constrained);
                    }
                    return change;
                }
                Phase::Waiting {
                    ready_at,
                    allow_restore,
                } => {
                    if now < *ready_at {
                        change.wake_at = Some(*ready_at);
                        return change;
                    }
                    if matches && !constrained {
                        self.acknowledge(now);
                    } else if *allow_restore && fits(preferred, monitor) {
                        self.phase = Phase::Requested {
                            until: now + ACK_TIMEOUT,
                            ack_since: None,
                        };
                        change.request = Some(preferred);
                        change.wake_at = Some(now + ACK_TIMEOUT);
                    } else {
                        // Unknown/too-small output: don't force an oversized
                        // window. Re-evaluate only on an actual new sample.
                        self.protect(now, size, !fits(preferred, monitor));
                    }
                    return change;
                }
                Phase::Requested { until, ack_since } => {
                    if matches {
                        let ack = *ack_since.get_or_insert(now);
                        if now >= ack + SETTLE {
                            if constrained {
                                self.protect(now, size, true);
                            } else {
                                self.acknowledge(now);
                            }
                        } else {
                            change.wake_at = Some(ack + SETTLE);
                        }
                    } else {
                        *ack_since = None;
                        if now >= *until {
                            self.protect(now, size, !fits(preferred, monitor));
                        } else {
                            change.wake_at = Some(*until);
                        }
                    }
                    return change;
                }
                Phase::Protected {
                    anchor,
                    quiet_until,
                    restore_when_fits,
                } => {
                    if matches {
                        if !constrained {
                            self.acknowledge(now);
                        } else if !*restore_when_fits {
                            *restore_when_fits = true;
                        }
                        self.candidate = None;
                        return change;
                    }
                    if constrained {
                        *restore_when_fits = true;
                    }
                    if *restore_when_fits && fits(preferred, monitor) {
                        self.transition(now);
                        change.wake_at = Some(now + SETTLE);
                        return change;
                    }
                    if now < *quiet_until {
                        // Further configure messages belong to the same
                        // constraint, not to an independent resize gesture.
                        if !same(size, *anchor) {
                            *anchor = size;
                            *quiet_until = now + SETTLE;
                        }
                        self.candidate = None;
                        self.remember_imposed(size);
                        return change;
                    }
                    if same(size, *anchor)
                        || self.imposed.iter().flatten().any(|old| same(size, *old))
                    {
                        // Repeated imposed geometry must never be persisted.
                        self.candidate = None;
                        return change;
                    }
                    // A distinct new size after the stable constraint can be
                    // a native keyboard/Alt drag resize. Winit doesn't expose
                    // its provenance; permit it after the normal quiet gate,
                    // unless another topology/visibility transition appears.
                    // An explicit CSD gesture bypasses this ambiguity.
                }
                Phase::Normal => {
                    if !matches
                        && now <= self.imposed_guard_until
                        && self.imposed.iter().flatten().any(|old| same(size, *old))
                    {
                        self.protect(now, size, false);
                        return change;
                    }
                }
            }
        }

        if matches {
            if constrained && !explicit {
                self.protect(now, size, true);
            }
            self.candidate = None;
            // The BeginResize frame still has the old size. Keep intent
            // until an actual new size arrives or the bounded interval ends.
            if explicit {
                self.user_intent = None;
            }
            return change;
        }
        if !explicit
            && self.phase == Phase::Normal
            && monitor.is_some()
            && !fits(preferred, monitor)
        {
            self.transition(now);
            return change;
        }

        // A normal WM resize with no topology change is accepted after quiet.
        let candidate = match &mut self.candidate {
            Some(candidate) if candidate.size == size => candidate,
            _ => self.candidate.insert(Candidate {
                size,
                since: now,
                explicit,
            }),
        };
        candidate.explicit |= explicit;
        let ready_at = candidate.since + SETTLE;
        if now >= ready_at {
            change.save = Some(candidate.size);
            self.phase = Phase::Normal;
            self.candidate = None;
            self.user_intent = None;
            self.imposed = [None; 8];
            self.imposed_next = 0;
            self.imposed_guard_until = 0.;
            // Deliberate user resizes can establish a new size on a smaller
            // display; it now becomes the preferred normal size.
        } else {
            change.wake_at = Some(ready_at);
        }
        change
    }

    /// A deliberate, observed resize can be saved on immediate close, without
    /// waiting for the debounce. Ambiguous compositor changes never flush.
    pub fn finish(&mut self) -> Option<Vec2> {
        self.candidate
            .take()
            .filter(|candidate| candidate.explicit && self.phase == Phase::Normal)
            .map(|candidate| candidate.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    const LARGE: Vec2 = vec2(1300., 850.);
    const SMALL: Vec2 = vec2(800., 540.);
    const OTHER: Vec2 = vec2(1100., 700.);
    const DISPLAY: Option<Vec2> = Some(vec2(1600., 1000.));
    const LOW: Option<Vec2> = Some(vec2(1000., 700.));

    fn frame(g: &mut Geometry, time: f64, size: Vec2) -> Change {
        g.sample(time, LARGE, size, DISPLAY, false, false)
    }

    fn assert_unchanged(change: Change) {
        assert_eq!(change.save, None, "{change:?}");
        assert_eq!(change.request, None, "{change:?}");
    }

    fn normal() -> Geometry {
        let mut g = Geometry::default();
        g.output(WindowOutput::Available, 0.);
        assert_unchanged(frame(&mut g, 0., LARGE));
        assert_eq!(g.phase, Phase::Normal);
        g
    }

    #[test]
    fn early_resize_does_not_destroy_preference_and_same_id_can_return() {
        let mut g = normal();
        let change = frame(&mut g, 1., SMALL);
        assert_unchanged(change);
        assert!(g.candidate.is_some());
        // Configure can arrive before monitor loss.
        g.output(WindowOutput::Unavailable, 1.1);
        assert_unchanged(frame(&mut g, 1.2, SMALL));
        // Even if tracker reports Available rather than a new ID, recover.
        g.output(WindowOutput::Available, 2.);
        assert_unchanged(frame(&mut g, 2.1, SMALL));
        let change = frame(&mut g, 2.5, SMALL);
        assert_eq!(change.request, Some(LARGE));
        assert_eq!(change.save, None);
    }

    #[test]
    fn delayed_ack_duplicate_configures_never_overwrite_preference() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        assert_unchanged(frame(&mut g, 1.1, SMALL));
        assert_eq!(frame(&mut g, 1.5, SMALL).request, Some(LARGE));
        // Acknowledgement can arrive, then be superseded by a delayed configure.
        for (now, size) in [(1.6, SMALL), (1.7, LARGE), (1.8, SMALL), (2., LARGE)] {
            assert_unchanged(frame(&mut g, now, size));
        }
        assert_unchanged(frame(&mut g, 2.5, LARGE));
        assert_eq!(g.phase, Phase::Normal);
        assert_unchanged(frame(&mut g, 3., OTHER));
        assert_eq!(frame(&mut g, 3.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn refused_request_not_repeated_and_later_distinct_native_resize_persists() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        assert_eq!(frame(&mut g, 1.5, SMALL).request, Some(LARGE));
        for now in [2., 3., 4., 5., 8., 10.] {
            assert_unchanged(frame(&mut g, now, SMALL));
        }
        assert_eq!(frame(&mut g, 11., SMALL).wake_at, None);
        // No stale duplicate may be persisted; a distinct stable WM resize
        // after the settled constraint still gets accepted.
        assert_unchanged(frame(&mut g, 12., OTHER));
        assert_eq!(frame(&mut g, 12.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn startup_clamp_then_higher_mode_and_close_pending_preserve_preference() {
        let mut g = Geometry::default();
        g.output(WindowOutput::Available, 0.);
        let first = g.sample(0., LARGE, SMALL, LOW, false, false);
        assert_unchanged(first);
        assert_unchanged(g.sample(1., LARGE, SMALL, LOW, false, false));
        assert_eq!(g.finish(), None);
        // Monitor metadata can become usable without an extra reconnect event.
        assert_unchanged(frame(&mut g, 2., SMALL));
        assert_eq!(frame(&mut g, 2.5, SMALL).request, Some(LARGE));
        assert_eq!(g.finish(), None);
    }

    #[test]
    fn oversized_unchanged_window_then_native_resize_on_smaller_monitor() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        for now in [1.1, 1.5, 2., 3.] {
            assert_unchanged(g.sample(now, LARGE, LARGE, LOW, false, false));
        }
        let target = vec2(900., 620.);
        assert_unchanged(g.sample(4., LARGE, target, LOW, false, false));
        assert_eq!(
            g.sample(4.5, LARGE, target, LOW, false, false).save,
            Some(target)
        );
    }

    #[test]
    fn known_duplicate_clamp_after_refusal_is_not_a_new_native_resize() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        assert_eq!(frame(&mut g, 1.5, SMALL).request, Some(LARGE));
        let other_clamp = vec2(820., 550.);
        assert_unchanged(frame(&mut g, 2., other_clamp));
        assert_unchanged(frame(&mut g, 4., SMALL));
        // A delayed duplicate of a previously imposed size is still not
        // new user intent, even after the timeout and quiet interval.
        assert_unchanged(frame(&mut g, 5., other_clamp));
        assert_unchanged(frame(&mut g, 5.5, other_clamp));
        assert_unchanged(frame(&mut g, 6., OTHER));
        assert_eq!(frame(&mut g, 6.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn configure_before_detach_is_still_known_after_rebind_and_refusal() {
        let mut g = normal();
        assert_unchanged(frame(&mut g, 1., SMALL));
        g.output(WindowOutput::Unavailable, 1.1);
        g.output(WindowOutput::Reconnected, 2.);
        let other_clamp = vec2(820., 550.);
        assert_eq!(frame(&mut g, 2.5, other_clamp).request, Some(LARGE));
        assert_unchanged(frame(&mut g, 5., other_clamp));
        assert_unchanged(frame(&mut g, 6., SMALL));
        assert_unchanged(frame(&mut g, 6.5, SMALL));
        assert_unchanged(frame(&mut g, 7., OTHER));
        assert_eq!(frame(&mut g, 7.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn late_known_clamp_after_ack_is_not_saved_by_repeated_samples() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        assert_eq!(frame(&mut g, 1.5, SMALL).request, Some(LARGE));
        assert_unchanged(frame(&mut g, 2., LARGE));
        assert_unchanged(frame(&mut g, 2.5, LARGE));
        assert_eq!(g.phase, Phase::Normal);
        for now in [3., 3.5, 5., 8.] {
            assert_unchanged(frame(&mut g, now, SMALL));
        }
        assert_unchanged(frame(&mut g, 9., OTHER));
        assert_eq!(frame(&mut g, 9.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn lower_resolution_reconnect_stays_protected_until_fitting_output() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        for now in [1.1, 1.5, 2., 3.] {
            assert_unchanged(g.sample(now, LARGE, SMALL, LOW, false, false));
        }
        g.output(WindowOutput::Reconnected, 4.);
        assert_unchanged(frame(&mut g, 4.1, SMALL));
        assert_eq!(frame(&mut g, 4.5, SMALL).request, Some(LARGE));
    }

    #[test]
    fn tiled_startup_does_not_force_or_save_unchanged_tiled_geometry() {
        let mut g = Geometry::default();
        let tiled = vec2(1596., 973.);
        // Some integrations hide the initial window or withhold native mode
        // metadata until their first paint. Neither establishes a preference.
        g.hide(0.);
        assert_unchanged(g.sample(0.1, LARGE, tiled, DISPLAY, false, true));
        for now in [0.2, 0.3, 1., 5.] {
            assert_unchanged(frame(&mut g, now, tiled));
        }
        // A distinct native normal resize after leaving imposed geometry can
        // still establish a preference; initial tiled size never does.
        assert_unchanged(frame(&mut g, 6., OTHER));
        assert_eq!(frame(&mut g, 6.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn tiled_configure_after_initial_matching_startup_never_persists_tile() {
        let tiled = vec2(1596., 973.);
        let small_tile = vec2(996., 673.);
        let mut g = normal();
        // Sway initially reports the requested size before the first
        // xdg_toplevel tiled configure. Native tiled metadata, not size
        // heuristics, must protect later configure sizes and mode changes.
        assert_unchanged(g.sample(0.25, LARGE, tiled, DISPLAY, false, true));
        assert_unchanged(g.sample(1., LARGE, tiled, DISPLAY, false, true));
        g.output(WindowOutput::Reconnected, 2.);
        assert_unchanged(g.sample(2.5, LARGE, small_tile, LOW, false, true));
        g.output(WindowOutput::Reconnected, 3.);
        assert_unchanged(g.sample(3.5, LARGE, tiled, DISPLAY, false, true));
        assert_eq!(g.finish(), None);
        // Float restored to old preferred size by the WM, then genuine
        // external resize remains eligible for normal persistence.
        assert_unchanged(frame(&mut g, 4., LARGE));
        assert_unchanged(frame(&mut g, 4.5, LARGE));
        assert_unchanged(frame(&mut g, 5., OTHER));
        assert_eq!(frame(&mut g, 5.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn native_interactive_resize_on_exit_from_tile_has_priority() {
        let mut g = normal();
        let tiled = vec2(1596., 973.);
        assert_unchanged(g.sample(1., LARGE, tiled, DISPLAY, false, true));
        // A WM-owned drag may deliver the Resizing bit on the same configure
        // that leaves the tile, after the actual size has already changed.
        g.native_user_resize(LARGE, 2.);
        assert_unchanged(frame(&mut g, 2., OTHER));
        assert_eq!(frame(&mut g, 2.5, OTHER).save, Some(OTHER));
    }

    #[test]
    fn native_interactive_signal_does_not_reset_earlier_csd_intent() {
        let mut g = normal();
        g.user_resize(LARGE, 1.);
        assert_unchanged(frame(&mut g, 1., LARGE));
        // Winit may deliver the resizing bit after the output size changed;
        // the previously observed CSD intent should still authorize the
        // actual change rather than treating it as the initial size.
        g.native_user_resize(OTHER, 1.1);
        assert_unchanged(frame(&mut g, 1.1, OTHER));
        assert_eq!(g.finish(), Some(OTHER));
    }

    #[test]
    fn unknown_startup_metadata_is_not_a_reconnect() {
        let mut g = Geometry::default();
        let tiled = vec2(1596., 973.);
        assert_unchanged(g.sample(0., LARGE, tiled, None, false, false));
        g.output(WindowOutput::Available, 0.1);
        for now in [0.2, 0.5, 1., 3.] {
            assert_unchanged(frame(&mut g, now, tiled));
        }
    }

    #[test]
    fn no_recovery_request_while_non_normal_and_resume_on_mode_exit() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        for now in [1.1, 1.5, 2., 3.] {
            assert_unchanged(g.sample(now, LARGE, vec2(1596., 973.), DISPLAY, false, true));
        }
        assert_unchanged(frame(&mut g, 4., SMALL));
        assert_eq!(frame(&mut g, 4.5, SMALL).request, Some(LARGE));
        g.mode_return(5.);
        assert_unchanged(frame(&mut g, 5.1, SMALL));
        assert_eq!(g.finish(), None);
    }

    #[test]
    fn hidden_logic_and_unknown_output_do_not_promote_stale_geometry() {
        let mut g = normal();
        g.output(WindowOutput::Unknown, 1.);
        assert_unchanged(frame(&mut g, 2., SMALL));
        g.output(WindowOutput::Available, 3.);
        g.hide(3.1);
        assert_unchanged(g.sample(4., LARGE, SMALL, DISPLAY, true, false));
        assert_unchanged(frame(&mut g, 5., SMALL));
        assert_eq!(frame(&mut g, 5.5, SMALL).request, Some(LARGE));
    }

    #[test]
    fn explicit_resize_after_constrained_geometry_saves_and_flushes_on_close() {
        let mut g = Geometry::default();
        assert_unchanged(g.sample(0., LARGE, SMALL, LOW, false, false));
        g.user_resize(SMALL, 1.);
        // BeginResize does not immediately change the actual geometry.
        assert_unchanged(g.sample(1.1, LARGE, SMALL, LOW, false, false));
        assert_eq!(g.finish(), None);
        let target = vec2(950., 650.);
        // Later compositor configure from user drag.
        assert_unchanged(g.sample(1.3, LARGE, target, LOW, false, false));
        assert_eq!(g.finish(), Some(target));
    }

    #[test]
    fn ordinary_move_does_not_force_size_but_retains_explicit_drag_intent() {
        let mut g = normal();
        g.output(WindowOutput::Moved, 1.);
        assert_unchanged(frame(&mut g, 1.5, SMALL));
        assert_unchanged(frame(&mut g, 2., SMALL));
        let mut g = normal();
        g.user_resize(LARGE, 1.);
        assert_unchanged(frame(&mut g, 1., LARGE));
        g.output(WindowOutput::Moved, 1.1);
        assert_unchanged(frame(&mut g, 1.2, OTHER));
        assert_eq!(frame(&mut g, 1.7, OTHER).save, Some(OTHER));
    }

    #[test]
    fn true_topology_change_invalidates_unconfirmed_user_intent() {
        let mut g = normal();
        g.user_resize(LARGE, 1.);
        assert_unchanged(frame(&mut g, 1., LARGE));
        g.output(WindowOutput::Reconnected, 1.1);
        assert_unchanged(frame(&mut g, 1.2, SMALL));
        assert_eq!(frame(&mut g, 1.6, SMALL).request, Some(LARGE));
        assert_eq!(g.finish(), None);
    }

    #[test]
    fn fractional_ack_and_invalid_geometry_are_not_persisted() {
        let mut g = normal();
        g.output(WindowOutput::Reconnected, 1.);
        assert_eq!(frame(&mut g, 1.5, SMALL).request, Some(LARGE));
        for (now, size) in [
            (1.7, vec2(f32::NAN, 800.)),
            (1.8, vec2(1300., 0.)),
            (1.9, vec2(100., 50.)),
            (2., vec2(1299., 851.)),
            (2.5, vec2(1299., 851.)),
        ] {
            assert_unchanged(frame(&mut g, now, size));
        }
        assert_eq!(frame(&mut g, 3., LARGE).wake_at, None);
    }
}
