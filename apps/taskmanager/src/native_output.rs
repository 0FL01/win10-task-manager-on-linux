/* SPDX-License-Identifier: GPL-3.0-or-later */

//! Native output observations, kept separate from the UI's geometry policy.
//! This consumes existing eframe input wakes, never starts a timer or drives a redraw.

use egui::Vec2;
use mc_ui::app::WindowOutput;
use raw_window_handle::RawDisplayHandle;

#[cfg(target_os = "linux")]
use winit::platform::wayland::WindowExtWayland;

#[cfg(target_os = "linux")]
mod x11_state;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use winit::{
        monitor::MonitorHandle,
        platform::{wayland::MonitorHandleExtWayland, x11::MonitorHandleExtX11},
        window::Window,
    };

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Backend {
        Wayland,
        X11,
    }

    /// Store the mode's values, not just MonitorHandle: its equality compares only
    /// the Wayland registry id / X11 CRTC, ignoring all geometry changes.
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Mode {
        id: u32,
        size: [u32; 2],
        position: [i32; 2],
        scale: f64,
    }

    impl Mode {
        fn from_monitor(monitor: MonitorHandle, backend: Backend) -> Self {
            let size = monitor.size();
            let position = monitor.position();
            Self {
                id: monitor_id(&monitor, backend),
                size: [size.width, size.height],
                position: [position.x, position.y],
                scale: monitor.scale_factor(),
            }
        }

        fn valid(&self) -> bool {
            self.size.iter().all(|&dimension| dimension > 0)
                && self.scale.is_finite()
                && self.scale > 0.0
        }

        fn logical_size(&self, pixels_per_point: f32) -> Option<Vec2> {
            (pixels_per_point.is_finite() && pixels_per_point > 0.0)
                .then(|| egui::vec2(self.size[0] as f32, self.size[1] as f32) / pixels_per_point)
                .filter(|size| size.is_finite() && size.x > 0.0 && size.y > 0.0)
        }
    }

    fn monitor_id(monitor: &MonitorHandle, backend: Backend) -> u32 {
        match backend {
            Backend::Wayland => MonitorHandleExtWayland::native_id(monitor),
            Backend::X11 => MonitorHandleExtX11::native_id(monitor),
        }
    }

    #[derive(Debug)]
    struct Topology {
        current: u32,
        outputs: Vec<Mode>,
        window_scale: Option<f32>,
    }

    #[derive(Default)]
    pub(super) struct Tracker {
        previous: Option<Topology>,
        interrupted: bool,
        // Reuse our side of the cached list conversion. Stable native wakes
        // need only winit's cached-handle clone, not another allocation.
        scratch: Vec<Mode>,
    }

    impl Tracker {
        pub(super) fn missing_window(&mut self) -> Observation {
            self.interrupted |= self.previous.is_some();
            Observation::new(
                if self.interrupted {
                    WindowOutput::Unavailable
                } else {
                    WindowOutput::Unknown
                },
                None,
            )
        }

        pub(super) fn observe(
            &mut self,
            window: &Window,
            backend: Backend,
            input: Input,
        ) -> Observation {
            let current = window.current_monitor().map(|m| monitor_id(&m, backend));

            // Locked winit 0.30.13 returns a clone of its cached monitor list:
            // Wayland stores wl_output state; X11 invalidates and repopulates
            // the RandR cache in process_dpi_change. No additional steady-state
            // server round-trip. Observe on existing input wakes because an
            // output can be re-advertised without a WindowEvent::Resized.
            let mut outputs = std::mem::take(&mut self.scratch);
            outputs.clear();
            outputs.extend(
                window
                    .available_monitors()
                    .map(|monitor| Mode::from_monitor(monitor, backend)),
            );
            self.classify(current, outputs, input)
        }

        fn classify(
            &mut self,
            current: Option<u32>,
            mut outputs: Vec<Mode>,
            input: Input,
        ) -> Observation {
            let result = self.classify_snapshot(current, &mut outputs, input);
            self.scratch = outputs;
            result
        }

        fn classify_snapshot(
            &mut self,
            current: Option<u32>,
            outputs: &mut [Mode],
            input: Input,
        ) -> Observation {
            outputs.sort_unstable_by_key(|monitor| monitor.id);
            let changed = self
                .previous
                .as_ref()
                .is_some_and(|previous| previous.outputs.as_slice() != outputs);

            if outputs.is_empty() || outputs.iter().any(|monitor| !monitor.valid()) {
                // Incomplete mode announcement isn't a stable destination.
                // Keep the old snapshot so the eventual complete output arms
                // recovery even if its native id has been reused.
                self.interrupted |= self.previous.is_some();
                return Observation::new(WindowOutput::Unavailable, None);
            }

            let Some(current) = current else {
                // A minimized/hidden surface may simply leave every output.
                // That's not by itself a monitor power/hotplug transition.
                if self.previous.is_some() && (!input.hidden || changed) {
                    self.interrupted = true;
                }
                return Observation::new(
                    if self.interrupted {
                        WindowOutput::Unavailable
                    } else {
                        WindowOutput::Unknown
                    },
                    None,
                );
            };

            let Some(mode) = outputs.iter().find(|monitor| monitor.id == current) else {
                // X11 current_monitor can still hold a cached, removed CRTC.
                // Do not infer the destination from the largest remaining output.
                self.interrupted |= self.previous.is_some();
                return Observation::new(WindowOutput::Unavailable, None);
            };
            let monitor_size = mode.logical_size(input.pixels_per_point);
            if monitor_size.is_none() {
                // A previously known native output with incomplete size/scale
                // is a temporary observation gap, not an ordinary resize.
                return self.missing_window();
            }

            let status = if self.interrupted || changed {
                WindowOutput::Reconnected
            } else if let Some(previous) = &self.previous {
                if previous.current != current {
                    // Moving an ordinary window to another already-present
                    // output isn't a reconnect. The policy still checks fit.
                    WindowOutput::Moved
                } else if previous.window_scale != input.window_scale {
                    // Fractional Wayland scaling is per surface; wl_output's
                    // integer scale may not change when the window's does.
                    WindowOutput::Reconnected
                } else {
                    WindowOutput::Available
                }
            } else {
                WindowOutput::Available
            };

            if status != WindowOutput::Available {
                log::debug!(
                    target: "TaskManager::Window",
                    "Output transition {status:?}: current={current}, mode={mode:?}, actual_scale={:?}, live={:?}",
                    input.window_scale,
                    input.live_size
                );
            }
            self.interrupted = false;
            let previous = self.previous.get_or_insert_with(|| Topology {
                current,
                outputs: Vec::new(),
                window_scale: input.window_scale,
            });
            previous.current = current;
            previous.window_scale = input.window_scale;
            if changed || previous.outputs.is_empty() {
                previous.outputs.clear();
                previous.outputs.extend_from_slice(outputs);
            }
            Observation::new(status, monitor_size)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn mode(id: u32, width: u32, height: u32, scale: f64) -> Mode {
            Mode {
                id,
                size: [width, height],
                position: [id as i32 * 100, 0],
                scale,
            }
        }
        fn input(scale: f32, hidden: bool) -> Input {
            Input {
                hidden,
                window_scale: Some(scale),
                pixels_per_point: scale,
                monitor_size: None,
                live_size: None,
            }
        }

        #[test]
        fn detachment_and_same_id_return_are_detected() {
            let mut tracker = Tracker::default();
            let normal = input(1.0, false);
            let observe = |tracker: &mut Tracker, current| {
                tracker.classify(current, vec![mode(3, 1920, 1080, 1.0)], normal)
            };
            assert_eq!(observe(&mut tracker, None).status, WindowOutput::Unknown);
            assert_eq!(
                observe(&mut tracker, Some(3)).status,
                WindowOutput::Available
            );
            assert_eq!(
                observe(&mut tracker, None).status,
                WindowOutput::Unavailable
            );
            assert_eq!(
                observe(&mut tracker, Some(3)).status,
                WindowOutput::Reconnected
            );
            assert_eq!(
                observe(&mut tracker, Some(3)).status,
                WindowOutput::Available
            );
        }

        #[test]
        fn id_rebind_and_same_id_mode_or_fractional_scale_change() {
            let mut tracker = Tracker::default();
            let mut observe = |id, size, scale| {
                let [width, height] = size;
                tracker.classify(
                    Some(id),
                    vec![mode(id, width, height, 1.0)],
                    input(scale, false),
                )
            };
            assert_eq!(
                observe(3, [1920, 1080], 1.0).status,
                WindowOutput::Available
            );
            assert_eq!(
                observe(9, [1920, 1080], 1.0).status,
                WindowOutput::Reconnected
            );
            assert_eq!(
                observe(9, [1280, 720], 1.0).status,
                WindowOutput::Reconnected
            );
            let fractional = observe(9, [1280, 720], 1.25);
            assert_eq!(fractional.status, WindowOutput::Reconnected);
            assert_eq!(fractional.monitor_size, Some(egui::vec2(1024.0, 576.0)));
        }

        #[test]
        fn ordinary_move_and_hidden_surface_are_not_reconnects() {
            let mut tracker = Tracker::default();
            let outputs = || vec![mode(2, 1920, 1080, 1.0), mode(3, 1920, 1080, 2.0)];
            let normal = input(1.0, false);
            assert_eq!(
                tracker.classify(Some(2), outputs(), normal).status,
                WindowOutput::Available
            );
            assert_eq!(
                tracker.classify(None, outputs(), input(1.0, true)).status,
                WindowOutput::Unknown
            );
            assert_eq!(
                tracker.classify(Some(2), outputs(), normal).status,
                WindowOutput::Available
            );
            let moved = tracker.classify(Some(3), outputs(), input(2.0, false));
            assert_eq!(moved.status, WindowOutput::Moved);
            assert_eq!(moved.monitor_size, Some(egui::vec2(960.0, 540.0)));
        }

        #[test]
        fn topology_add_while_current_remains_small_and_mode_announced_late() {
            let mut tracker = Tracker::default();
            let input = input(2.0, false);
            let small = || mode(3, 1600, 1000, 2.0);
            assert_eq!(
                tracker.classify(Some(3), vec![small()], input).status,
                WindowOutput::Available
            );
            let incomplete = tracker.classify(Some(3), vec![small(), mode(4, 0, 0, 1.0)], input);
            assert_eq!(incomplete.status, WindowOutput::Unavailable);
            assert_eq!(incomplete.monitor_size, None);
            let added = tracker.classify(Some(3), vec![small(), mode(4, 1920, 1080, 1.0)], input);
            assert_eq!(added.status, WindowOutput::Reconnected);
            // Never replace the current small output's logical fit bound
            // with an unrelated, larger output's size.
            assert_eq!(added.monitor_size, Some(egui::vec2(800.0, 500.0)));
        }

        #[test]
        fn incomplete_native_scale_does_not_invent_available_geometry() {
            let mut tracker = Tracker::default();
            let normal = input(1.0, false);
            let outputs = || vec![mode(3, 1920, 1080, 1.0)];
            let invalid = input(f32::NAN, false);
            assert_eq!(
                tracker.classify(Some(3), outputs(), invalid).status,
                WindowOutput::Unknown
            );
            assert_eq!(
                tracker.classify(Some(3), outputs(), normal).status,
                WindowOutput::Available
            );
            assert_eq!(
                tracker.classify(Some(3), outputs(), invalid).status,
                WindowOutput::Unavailable
            );
            let returned = tracker.classify(Some(3), outputs(), normal);
            assert_eq!(returned.status, WindowOutput::Reconnected);
            assert_eq!(returned.monitor_size, Some(egui::vec2(1920.0, 1080.0)));
        }

        #[test]
        fn stale_x11_current_monitor_and_empty_cached_topology() {
            let mut tracker = Tracker::default();
            let normal = input(1.0, false);
            assert_eq!(
                tracker
                    .classify(Some(1), vec![mode(1, 1920, 1080, 1.0)], normal)
                    .status,
                WindowOutput::Available
            );
            assert_eq!(
                tracker.classify(Some(1), vec![], normal).status,
                WindowOutput::Unavailable
            );
            assert_eq!(
                tracker
                    .classify(Some(1), vec![mode(2, 1280, 720, 1.0)], normal)
                    .status,
                WindowOutput::Unavailable
            );
            let returned = tracker.classify(Some(2), vec![mode(2, 1280, 720, 1.0)], normal);
            assert_eq!(returned.status, WindowOutput::Reconnected);
            assert_eq!(returned.monitor_size, Some(egui::vec2(1280.0, 720.0)));
        }
    }
}

#[derive(Clone, Copy)]
struct Input {
    hidden: bool,
    window_scale: Option<f32>,
    #[cfg(target_os = "linux")]
    pixels_per_point: f32,
    monitor_size: Option<Vec2>,
    #[cfg(target_os = "linux")]
    live_size: Option<Vec2>,
}

impl Input {
    fn from_raw(_ctx: &egui::Context, raw: &egui::RawInput) -> Self {
        let viewport = raw.viewport();
        let scale = viewport.native_pixels_per_point;
        Self {
            hidden: viewport.visible() == Some(false) || viewport.minimized == Some(true),
            window_scale: scale,
            #[cfg(target_os = "linux")]
            pixels_per_point: scale.unwrap_or(f32::NAN) * _ctx.zoom_factor(),
            monitor_size: viewport.monitor_size,
            #[cfg(target_os = "linux")]
            live_size: raw.screen_rect.map(|rect| rect.size()),
        }
    }

    fn reliable_monitor(&self) -> Option<Vec2> {
        self.monitor_size
            .filter(|size| size.is_finite() && size.x > 0.0 && size.y > 0.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Observation {
    pub(super) status: WindowOutput,
    pub(super) monitor_size: Option<Vec2>,
    pub(super) native_non_normal: Option<bool>,
    pub(super) native_state_pending: bool,
    pub(super) native_user_resizing: bool,
}

impl Observation {
    fn new(status: WindowOutput, monitor_size: Option<Vec2>) -> Self {
        Self {
            status,
            monitor_size,
            native_non_normal: None,
            native_state_pending: false,
            native_user_resizing: false,
        }
    }

    fn subsequent_pass(self) -> Self {
        Self {
            status: match self.status {
                WindowOutput::Moved | WindowOutput::Reconnected => WindowOutput::Available,
                status => status,
            },
            ..self
        }
    }
}

/// Fallback for non-Linux backends: use eframe's already-collected viewport
/// data. In particular, do not introduce runtime macOS max/min queries
/// (egui-winit deliberately avoids those because of deadlock risk).
#[derive(Default)]
struct ViewportTracker {
    previous: Option<(Vec2, Option<f32>)>,
    ambiguous_gap: bool,
}

impl ViewportTracker {
    fn observe(&mut self, input: Input) -> Observation {
        let Some(monitor) = input.reliable_monitor() else {
            // Unknown platform metadata isn't conclusive evidence of a
            // disconnect, but a gap after a known output must freeze geometry.
            self.ambiguous_gap |= self.previous.is_some() && !input.hidden;
            return Observation::new(
                if self.ambiguous_gap {
                    WindowOutput::Unavailable
                } else {
                    WindowOutput::Unknown
                },
                None,
            );
        };
        let latest = (monitor, input.window_scale);
        let status = if self.ambiguous_gap || self.previous.is_some_and(|old| old != latest) {
            WindowOutput::Reconnected
        } else {
            WindowOutput::Available
        };
        self.ambiguous_gap = false;
        self.previous = Some(latest);
        Observation::new(status, Some(monitor))
    }
}

pub(super) struct NativeOutput {
    pending: Option<Input>,
    last: Observation,
    fallback: ViewportTracker,
    #[cfg(target_os = "linux")]
    linux: Option<(linux::Backend, linux::Tracker)>,
    #[cfg(target_os = "linux")]
    x11: x11_state::Tracker,
}

impl NativeOutput {
    pub(super) fn new(_display: Option<RawDisplayHandle>) -> Self {
        #[cfg(target_os = "linux")]
        let linux = match _display {
            Some(RawDisplayHandle::Wayland(_)) => Some(linux::Backend::Wayland),
            Some(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => Some(linux::Backend::X11),
            _ => None,
        }
        .map(|backend| (backend, linux::Tracker::default()));
        Self {
            pending: None,
            last: Observation::new(WindowOutput::Unknown, None),
            fallback: ViewportTracker::default(),
            #[cfg(target_os = "linux")]
            linux,
            #[cfg(target_os = "linux")]
            x11: x11_state::Tracker::default(),
        }
    }

    pub(super) fn raw_input(&mut self, ctx: &egui::Context, raw: &egui::RawInput) {
        self.pending = Some(Input::from_raw(ctx, raw));
    }

    pub(super) fn observe(&mut self, _frame: &eframe::Frame, _ctx: &egui::Context) -> Observation {
        let Some(input) = self.pending.take() else {
            // Multipass layout is one native observation, not another event.
            return self.last.subsequent_pass();
        };
        #[cfg(target_os = "linux")]
        if let Some((backend, tracker)) = &mut self.linux {
            self.last = match _frame.winit_window() {
                Some(window) => {
                    let mut observation = tracker.observe(window, *backend, input);
                    match backend {
                        linux::Backend::X11 => {
                            let state = self.x11.observe(window, _ctx);
                            observation.native_non_normal = state.non_normal;
                            observation.native_state_pending = state.pending;
                        }
                        linux::Backend::Wayland => {
                            if let Some(state) = window.configure_state() {
                                // Cached xdg configure state is authoritative
                                // for the compositor-imposed tile/fullscreen.
                                // Ordinary maximize is still handled by the
                                // viewport's independent preference.
                                observation.native_non_normal =
                                    Some(state.fullscreen || (state.tiled && !state.maximized));
                                observation.native_user_resizing = state.resizing
                                    && !state.tiled
                                    && !state.maximized
                                    && !state.fullscreen;
                            }
                        }
                    }
                    observation
                }
                None => tracker.missing_window(),
            };
            return self.last;
        }
        self.last = self.fallback.observe(input);
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_monitor_bound_changes_and_unknown_metadata() {
        let mut tracker = ViewportTracker::default();
        let mut input = Input {
            hidden: false,
            window_scale: Some(1.0),
            #[cfg(target_os = "linux")]
            pixels_per_point: 1.0,
            monitor_size: Some(egui::vec2(1920.0, 1080.0)),
            #[cfg(target_os = "linux")]
            live_size: None,
        };
        assert_eq!(tracker.observe(input).status, WindowOutput::Available);
        input.hidden = true;
        input.monitor_size = None;
        assert_eq!(tracker.observe(input).status, WindowOutput::Unknown);
        input.hidden = false;
        input.monitor_size = Some(egui::vec2(1920.0, 1080.0));
        assert_eq!(tracker.observe(input).status, WindowOutput::Available);
        input.monitor_size = Some(egui::vec2(960.0, 540.0));
        input.window_scale = Some(2.0);
        assert_eq!(tracker.observe(input).status, WindowOutput::Reconnected);
        assert_eq!(tracker.observe(input).status, WindowOutput::Available);
        input.monitor_size = None;
        assert_eq!(tracker.observe(input).status, WindowOutput::Unavailable);
        input.monitor_size = Some(egui::vec2(960.0, 540.0));
        assert_eq!(tracker.observe(input).status, WindowOutput::Reconnected);
    }

    #[test]
    fn repeated_ui_pass_does_not_repeat_transition_or_invent_availability() {
        for status in [
            WindowOutput::Unknown,
            WindowOutput::Available,
            WindowOutput::Unavailable,
        ] {
            assert_eq!(
                Observation::new(status, None).subsequent_pass().status,
                status
            );
        }
        for status in [WindowOutput::Reconnected, WindowOutput::Moved] {
            let observation = Observation::new(status, Some(egui::vec2(1920.0, 1080.0)));
            let subsequent = observation.subsequent_pass();
            assert_eq!(subsequent.status, WindowOutput::Available);
            assert_eq!(subsequent.monitor_size, observation.monitor_size);
        }
    }
}
