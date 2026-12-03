/* SPDX-License-Identifier: GPL-3.0-or-later */

use mc_ui::app::WindowOutput;
use winit::{monitor::MonitorHandle, platform::wayland::MonitorHandleExtWayland};

#[derive(Default)]
pub(super) struct WaylandOutput {
    previous: Option<(u32, Option<String>)>,
}

impl WaylandOutput {
    pub(super) fn observe(&mut self, monitor: Option<MonitorHandle>) -> WindowOutput {
        let Some(monitor) = monitor else {
            // KWin's placeholder isn't advertised as a wl_output. Keep the last real output.
            return WindowOutput::Unavailable;
        };
        self.attached(monitor.native_id(), || monitor.name())
    }

    fn attached(&mut self, id: u32, name: impl FnOnce() -> Option<String>) -> WindowOutput {
        if self.previous.as_ref().is_some_and(|(old, _)| *old == id) {
            return WindowOutput::Available;
        }
        // Even if no frame ran while disconnected, a re-advertised wl_output has a new
        // registry id. A move onto a different connector is not a wake-up.
        let name = name();
        let reconnected =
            name.is_some() && self.previous.as_ref().is_some_and(|(_, old)| *old == name);
        self.previous = Some((id, name));
        if reconnected {
            WindowOutput::Reconnected
        } else {
            WindowOutput::Available
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebind_of_same_connector_is_detected_even_between_frames() {
        let mut output = WaylandOutput::default();
        let dp = || Some("DP-2".into());
        assert_eq!(output.attached(3, dp), WindowOutput::Available);
        assert_eq!(output.observe(None), WindowOutput::Unavailable);
        assert_eq!(output.attached(8, dp), WindowOutput::Reconnected);
        assert_eq!(output.attached(8, dp), WindowOutput::Available);
        assert_eq!(output.attached(9, dp), WindowOutput::Reconnected);
        assert_eq!(
            output.attached(4, || Some("HDMI-1".into())),
            WindowOutput::Available
        );
    }
}
