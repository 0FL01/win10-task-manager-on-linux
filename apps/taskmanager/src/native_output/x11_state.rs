/* SPDX-License-Identifier: GPL-3.0-or-later */

//! EWMH fullscreen/partial-maximize observation for X11 and XWayland.
//!
//! Winit 0.30.13's X11 fullscreen() exposes only its own requested fullscreen
//! state, not fullscreen requested by the compositor/WM. Observe the actual
//! _NET_WM_STATE of this window without calling X11 from the UI thread.
//! EWMH does not standardize tiling; i3's documented floating marker is used
//! only after verifying the active WM's EWMH supporting-window identity.

use std::{
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustix::event::{PollFd, PollFlags, poll};
use winit::window::Window;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, GetPropertyReply,
        },
    },
    rust_connection::RustConnection,
};

const PENDING: u8 = 0;
const NORMAL: u8 = 1;
const NON_NORMAL: u8 = 2;
const UNKNOWN: u8 = 3;

const MAX_PROPERTY_ATOMS: u32 = 64;
const EVENT_BATCH: usize = 64;
const INITIAL_STATE_BUDGET: Duration = Duration::from_secs(1);
type X11Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Default)]
pub(super) struct Tracker {
    worker: Option<Worker>,
    attempted_window: Option<u32>,
}

struct Worker {
    state: Arc<SharedState>,
    // Closing this fd wakes the worker's blocking poll on the paired socket.
    // The UI never joins a thread potentially waiting for an X11 round-trip.
    _stop: UnixStream,
}

impl Tracker {
    pub(super) fn observe(&mut self, window: &Window, ctx: &egui::Context) -> Snapshot {
        let Ok(handle) = window.window_handle() else {
            return Snapshot::default();
        };
        let id = match handle.as_raw() {
            RawWindowHandle::Xlib(handle) => {
                let Ok(id) = u32::try_from(handle.window) else {
                    return Snapshot::default();
                };
                id
            }
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            _ => return Snapshot::default(),
        };
        if self.attempted_window != Some(id) {
            self.worker = None;
            self.attempted_window = Some(id);
            match Worker::new(id, ctx.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    log::debug!(target:"TaskManager::Window", "X11 state observer unavailable: {error}");
                }
            }
        }
        let snapshot = self
            .worker
            .as_ref()
            .map_or_else(Snapshot::default, |worker| worker.state.snapshot());
        if let Some(after) = snapshot.fallback_after {
            // One bounded wake only for an unresolved, observed request.
            // A normal idle X11 session has no timer.
            ctx.request_repaint_after(after);
        }
        snapshot
    }
}

impl Worker {
    fn new(window: u32, ctx: egui::Context) -> std::io::Result<Self> {
        let (stop, stop_reader) = UnixStream::pair()?;
        let state = Arc::new(SharedState::new());
        let result = state.clone();
        std::thread::Builder::new()
            .name("tm-x11-window-state".into())
            .spawn(move || {
                if let Err(error) = run(window, &stop_reader, &result, &ctx) {
                    log::debug!(
                        target:"TaskManager::Window",
                        "X11 state observer stopped: {error}"
                    );
                }
                result.complete(&ctx, UNKNOWN);
            })?;
        Ok(Self { state, _stop: stop })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub(super) non_normal: Option<bool>,
    pub(super) pending: bool,
    fallback_after: Option<Duration>,
}

fn guard(state: u8, elapsed: Duration) -> Snapshot {
    let pending = state == PENDING && elapsed < INITIAL_STATE_BUDGET;
    Snapshot {
        non_normal: match state {
            NORMAL => Some(false),
            NON_NORMAL => Some(true),
            _ => None,
        },
        // A pending query isn't evidence of fullscreen. Freeze the current
        // geometry sample, not the policy's user/window-mode state.
        pending,
        fallback_after: pending.then(|| INITIAL_STATE_BUDGET - elapsed),
    }
}

struct SharedState {
    value: AtomicU8,
    confirmed: AtomicU8,
    pending_since_ms: AtomicU64,
    pending_seen: AtomicBool,
    origin: Instant,
}

impl SharedState {
    fn new() -> Self {
        Self {
            value: AtomicU8::new(PENDING),
            confirmed: AtomicU8::new(UNKNOWN),
            pending_since_ms: AtomicU64::new(0),
            pending_seen: AtomicBool::new(false),
            origin: Instant::now(),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        // Monotonic elapsed time (the practical lifetime is far below u64).
        self.origin.elapsed().as_millis() as u64
    }

    fn begin(&self) {
        self.pending_since_ms
            .store(self.elapsed_ms(), Ordering::Release);
        self.pending_seen.store(false, Ordering::SeqCst);
        self.value.store(PENDING, Ordering::SeqCst);
    }

    fn finish(&self, new: u8) -> bool {
        let previous = self.confirmed.swap(new, Ordering::AcqRel);
        self.value.store(new, Ordering::SeqCst);
        // No frame for irrelevant property changes (e.g. _NET_WM_STATE_FOCUSED).
        // If a GUI frame observed the pending query, wake it when confirmed.
        self.pending_seen.swap(false, Ordering::SeqCst) || previous != new
    }

    fn complete(&self, ctx: &egui::Context, new: u8) {
        if self.finish(new) {
            ctx.request_repaint();
        }
    }

    fn snapshot(&self) -> Snapshot {
        let mut value = self.value.load(Ordering::SeqCst);
        if value == PENDING {
            self.pending_seen.store(true, Ordering::SeqCst);
            // Paired sequentially-consistent handshakes: do not return an
            // obsolete Pending if the worker has already completed and
            // checked pending_seen; if still pending, the worker sees the flag
            // when completing. These operations are on the input/query edge.
            value = self.value.load(Ordering::SeqCst);
        }
        let elapsed = self
            .elapsed_ms()
            .saturating_sub(self.pending_since_ms.load(Ordering::Acquire));
        guard(value, Duration::from_millis(elapsed))
    }
}

#[derive(Default)]
struct Atoms {
    state: Atom,
    non_normal: [Atom; 3],
    supporting_wm_check: Atom,
    wm_name: Atom,
    utf8_string: Atom,
    i3_floating: Atom,
}

fn single_u32(reply: &GetPropertyReply, expected: Atom) -> Option<u32> {
    if reply.type_ != expected
        || reply.format != 32
        || reply.bytes_after != 0
        || reply.value_len != 1
        || reply.value.len() != 4
    {
        return None;
    }
    let mut values = reply.value32()?;
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

fn i3_identity(support: u32, self_check: Option<u32>, name: Option<&[u8]>) -> bool {
    support != 0 && self_check == Some(support) && name == Some(b"i3".as_slice())
}

fn i3_constraint(reply: &GetPropertyReply) -> Option<bool> {
    if reply.type_ == u32::from(AtomEnum::NONE) {
        // i3 deletes the marker when a managed leaf is tiled.
        (reply.format == 0
            && reply.bytes_after == 0
            && reply.value_len == 0
            && reply.value.is_empty())
        .then_some(true)
    } else {
        // i3 sets exactly one CARDINAL value, 1, for a floating leaf.
        // Do not infer tiling from an invalid or unfamiliar property value.
        (single_u32(reply, u32::from(AtomEnum::CARDINAL)) == Some(1)).then_some(false)
    }
}

impl Atoms {
    fn find(connection: &RustConnection) -> Result<Self, X11Error> {
        // only_if_exists: don't create atoms on the user's display server.
        let find = |name| -> Result<Atom, X11Error> {
            Ok(connection.intern_atom(true, name)?.reply()?.atom)
        };
        Ok(Self {
            state: find(b"_NET_WM_STATE")?,
            non_normal: [
                find(b"_NET_WM_STATE_FULLSCREEN")?,
                find(b"_NET_WM_STATE_MAXIMIZED_VERT")?,
                find(b"_NET_WM_STATE_MAXIMIZED_HORZ")?,
            ],
            supporting_wm_check: find(b"_NET_SUPPORTING_WM_CHECK")?,
            wm_name: find(b"_NET_WM_NAME")?,
            utf8_string: find(b"UTF8_STRING")?,
            i3_floating: find(b"I3_FLOATING_WINDOW")?,
        })
    }

    fn classify(&self, values: impl Iterator<Item = Atom>, complete: bool) -> u8 {
        let mut flags = [false; 3];
        for value in values {
            if value != 0 {
                for (flag, atom) in flags.iter_mut().zip(self.non_normal) {
                    *flag |= atom == value;
                }
            }
        }
        let [fullscreen, max_vert, max_horz] = flags;
        // Both-axis maximize is already exposed by winit::is_maximized;
        // leave its ordinary user preference handling to the UI policy.
        if fullscreen || max_vert != max_horz {
            NON_NORMAL
        } else if complete {
            NORMAL
        } else {
            // A malformed/truncated property isn't proof of normal state.
            UNKNOWN
        }
    }

    fn active_i3(&self, connection: &RustConnection, root: u32) -> Result<Option<u32>, X11Error> {
        if self.supporting_wm_check == 0
            || self.wm_name == 0
            || self.utf8_string == 0
            || self.i3_floating == 0
        {
            return Ok(None);
        }
        let support_reply = connection
            .get_property(
                false,
                root,
                self.supporting_wm_check,
                AtomEnum::WINDOW,
                0,
                1,
            )?
            .reply()?;
        let Some(support) = single_u32(&support_reply, u32::from(AtomEnum::WINDOW))
            .filter(|&support| support != 0 && support != root)
        else {
            return Ok(None);
        };
        let self_reply = connection
            .get_property(
                false,
                support,
                self.supporting_wm_check,
                AtomEnum::WINDOW,
                0,
                1,
            )?
            .reply()?;
        let self_check = single_u32(&self_reply, u32::from(AtomEnum::WINDOW));
        let name_reply = connection
            .get_property(false, support, self.wm_name, self.utf8_string, 0, 8)?
            .reply()?;
        let name = (name_reply.type_ == self.utf8_string
            && name_reply.format == 8
            && name_reply.bytes_after == 0)
            .then_some(name_reply.value.as_slice());
        Ok(i3_identity(support, self_check, name).then_some(support))
    }

    fn detect_i3(&self, connection: &RustConnection, root: u32) -> Option<u32> {
        // A WM may disappear between the root and child property queries.
        // That ambiguity must disable the optional i3 policy, not the
        // generic EWMH observer. Watch the verified support window for
        // deletion or identity changes; subscribe before rechecking so a
        // race at WM replacement cannot silently preserve a stale identity.
        let detect = || -> Result<Option<u32>, X11Error> {
            let Some(support) = self.active_i3(connection, root)? else {
                return Ok(None);
            };
            connection
                .change_window_attributes(
                    support,
                    &ChangeWindowAttributesAux::new()
                        .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
                )?
                .check()?;
            Ok((self.active_i3(connection, root)? == Some(support)).then_some(support))
        };
        detect().unwrap_or_else(|error| {
            log::debug!(target:"TaskManager::Window", "X11 WM identity unavailable: {error}");
            None
        })
    }

    fn read(&self, connection: &RustConnection, window: u32, i3: bool) -> Result<u8, X11Error> {
        if i3 && self.i3_floating != 0 {
            let reply = connection
                .get_property(false, window, self.i3_floating, AtomEnum::CARDINAL, 0, 1)?
                .reply()?;
            match i3_constraint(&reply) {
                Some(true) => {
                    // In i3 even a quarter-tiled window can have no EWMH
                    // state bits. The verified WM marker is the actual mode.
                    return Ok(NON_NORMAL);
                }
                Some(false) => (),
                None => {
                    // Preserve positive EWMH evidence but don't claim normal
                    // when the known i3 marker has a malformed value.
                    return Ok(if self.read_ewmh(connection, window)? == NON_NORMAL {
                        NON_NORMAL
                    } else {
                        UNKNOWN
                    });
                }
            }
        }
        self.read_ewmh(connection, window)
    }

    fn read_ewmh(&self, connection: &RustConnection, window: u32) -> Result<u8, X11Error> {
        if self.state == 0 {
            return Ok(UNKNOWN);
        }
        let reply = connection
            .get_property(
                false,
                window,
                self.state,
                AtomEnum::ATOM,
                0,
                MAX_PROPERTY_ATOMS,
            )?
            .reply()?;
        // A missing property is ordinary on WMs not currently imposing an
        // EWMH constraint. A present property of the wrong type is ambiguous.
        if reply.type_ == u32::from(AtomEnum::NONE) {
            return Ok(NORMAL);
        }
        if reply.type_ != u32::from(AtomEnum::ATOM) {
            return Ok(UNKNOWN);
        }
        let Some(values) = reply.value32() else {
            return Ok(UNKNOWN);
        };
        Ok(self.classify(values, reply.bytes_after == 0))
    }
}

fn run(
    window: u32,
    stop: &UnixStream,
    state: &SharedState,
    ctx: &egui::Context,
) -> Result<(), X11Error> {
    let (connection, _) = x11rb::connect(None)?;
    let mut atoms = Atoms::find(&connection)?;
    if atoms.state == 0 {
        return Ok(());
    }
    let root = connection.get_geometry(window)?.reply()?.root;

    // Event selections are local to our separate X connection. Observe
    // this application's own window and root WM identity changes only; do
    // not modify WM state, winit's event selection or server-wide settings.
    connection
        .change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
    let root_observed = connection
        .change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?
        .check()
        .is_ok();
    let mut i3_support = if root_observed {
        atoms.detect_i3(&connection, root)
    } else {
        None
    };
    state.complete(ctx, atoms.read(&connection, window, i3_support.is_some())?);

    let mut fds = [
        PollFd::new(connection.stream(), PollFlags::IN),
        PollFd::new(stop, PollFlags::IN),
    ];
    loop {
        // Drain already-buffered events before blocking in poll. Coalesce
        // multiple notifications into one property read, bound the batch
        // and query only when relevant WM/window property changes.
        let mut dirty = false;
        let mut wm_dirty = false;
        let mut drained = true;
        for _ in 0..EVENT_BATCH {
            match connection.poll_for_event()? {
                Some(Event::PropertyNotify(event))
                    if event.window == window
                        && (event.atom == atoms.state
                            || (i3_support.is_some() && event.atom == atoms.i3_floating)) =>
                {
                    dirty = true;
                }
                Some(Event::PropertyNotify(event))
                    if root_observed
                        && ((event.window == root && event.atom == atoms.supporting_wm_check)
                            || (i3_support == Some(event.window)
                                && (event.atom == atoms.supporting_wm_check
                                    || event.atom == atoms.wm_name))) =>
                {
                    wm_dirty = true;
                }
                Some(Event::DestroyNotify(event)) if event.window == window => return Ok(()),
                Some(Event::DestroyNotify(event)) if i3_support == Some(event.window) => {
                    wm_dirty = true;
                    i3_support = None;
                }
                Some(_) => (),
                None => {
                    drained = false;
                    break;
                }
            }
        }
        if dirty || wm_dirty {
            state.begin();
            if wm_dirty {
                // On WM replacement, newly introduced marker atoms may
                // not have existed when this app first opened.
                atoms = Atoms::find(&connection)?;
                let next_support = atoms.detect_i3(&connection, root);
                if let Some(old) = i3_support.filter(|&old| Some(old) != next_support) {
                    // Clear only our client's selection on the old check
                    // window. It may already be destroyed.
                    if let Ok(cookie) = connection.change_window_attributes(
                        old,
                        &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
                    ) {
                        let _ = cookie.check();
                    }
                }
                i3_support = next_support;
            }
            state.complete(ctx, atoms.read(&connection, window, i3_support.is_some())?);
        }

        // If a capped batch left buffered events, poll without waiting so
        // the stop socket can still win even during a flood of X events.
        let immediate = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        match poll(&mut fds, drained.then_some(&immediate)) {
            Err(rustix::io::Errno::INTR) => continue,
            result => {
                result?;
            }
        }
        if !fds[1].revents().is_empty() {
            return Ok(());
        }
        if fds[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL)
        {
            return Err(std::io::Error::other("X11 state connection closed").into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(type_: Atom, format: u8, values: &[u32], bytes_after: u32) -> GetPropertyReply {
        GetPropertyReply {
            sequence: 0,
            length: values.len() as u32,
            format,
            type_,
            bytes_after,
            value_len: values.len() as u32,
            value: values
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect(),
        }
    }

    #[test]
    fn i3_marker_absence_is_tiled_and_only_exact_cardinal_one_is_floating() {
        let none = u32::from(AtomEnum::NONE);
        let cardinal = u32::from(AtomEnum::CARDINAL);
        assert_eq!(i3_constraint(&property(none, 0, &[], 0)), Some(true));
        assert_eq!(i3_constraint(&property(cardinal, 32, &[1], 0)), Some(false));
        for malformed in [
            property(none, 8, &[1], 0),
            property(none, 0, &[], 4),
            property(cardinal, 32, &[0], 0),
            property(cardinal, 32, &[1, 1], 0),
            property(cardinal, 32, &[1], 4),
            property(cardinal, 8, &[1], 0),
            property(u32::from(AtomEnum::ATOM), 32, &[1], 0),
        ] {
            assert_eq!(i3_constraint(&malformed), None);
        }
    }

    #[test]
    fn i3_mode_requires_live_self_checked_wm_identity() {
        assert!(i3_identity(42, Some(42), Some(b"i3")));
        assert!(!i3_identity(42, Some(42), Some(b"Openbox")));
        assert!(!i3_identity(42, Some(43), Some(b"i3")));
        assert!(!i3_identity(42, None, Some(b"i3")));
        assert!(!i3_identity(0, Some(0), Some(b"i3")));
        assert!(!i3_identity(42, Some(42), None));
    }

    #[test]
    fn unchanged_property_does_not_wake_unless_pending_was_observed() {
        let state = SharedState::new();
        assert!(state.finish(NORMAL));
        state.begin();
        assert!(!state.finish(NORMAL));
        state.begin();
        assert!(state.snapshot().pending);
        assert!(state.finish(NORMAL));
        state.begin();
        assert!(state.finish(NON_NORMAL));
        assert_eq!(state.snapshot().non_normal, Some(true));
    }

    #[test]
    fn initial_state_budget_does_not_permanently_freeze_geometry() {
        assert!(guard(PENDING, Duration::ZERO).pending);
        assert!(!guard(PENDING, INITIAL_STATE_BUDGET).pending);
        assert_eq!(guard(PENDING, Duration::ZERO).non_normal, None);
        assert_eq!(guard(UNKNOWN, Duration::ZERO), Snapshot::default());
        assert_eq!(guard(NORMAL, Duration::ZERO).non_normal, Some(false));
        assert_eq!(
            guard(NON_NORMAL, INITIAL_STATE_BUDGET).non_normal,
            Some(true)
        );
    }

    #[test]
    fn native_fullscreen_and_partial_maximize_are_non_normal() {
        let atoms = Atoms {
            state: 42,
            non_normal: [5, 6, 7],
            ..Default::default()
        };
        for imposed in atoms.non_normal {
            assert_eq!(
                atoms.classify([3, imposed, 4].into_iter(), true),
                NON_NORMAL
            );
        }
        assert_eq!(atoms.classify([3, 4].into_iter(), true), NORMAL);
        assert_eq!(atoms.classify([6, 7].into_iter(), true), NORMAL);
        assert_eq!(atoms.classify([5, 6, 7].into_iter(), true), NON_NORMAL);
        assert_eq!(atoms.classify([3, 4].into_iter(), false), UNKNOWN);
        assert_eq!(atoms.classify([5].into_iter(), false), NON_NORMAL);
        assert_eq!(
            Atoms {
                state: 42,
                non_normal: [0; 3],
                ..Default::default()
            }
            .classify([0].into_iter(), true),
            NORMAL
        );
    }
}
