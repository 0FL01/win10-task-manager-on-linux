/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! Returns private swapped memory to RAM through a one-operation privileged helper.
//!
//! The worker thread starts with the first request. It owns the helper and writes to it; a
//! reader thread per helper forwards what the helper prints.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write as _};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::hardware_access::cancel_child;
use crate::{LatestSlot, Pid, Waker};

const HELPER: &str = include_str!("../../../support/taskmanager-swap-in");
const CAPACITY: usize = 16;
const MAX_TARGETS: usize = 256;

/// RAM that must stay available, so that a return does not push other programs to swap.
pub const SWAP_IN_RESERVE: u64 = 2 << 30;

/// The start time guards against a PID that was reused while the password was typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapInTarget {
    pub pid: Pid,
    pub start_time_ticks: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapInOutcome {
    Completed,
    Cancelled,
    /// Stopped, or not started, because RAM or a control group limit would run out
    LowMemory,
    /// Swapped pages remain after the scan or the process changed.
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwapInStatus {
    Authorizing,
    /// Bytes
    Running {
        done: u64,
        total: u64,
    },
    /// Swapped bytes of the processes before and after
    Finished {
        outcome: SwapInOutcome,
        before: u64,
        after: u64,
    },
    /// The password prompt was dismissed or refused
    NotAuthorized,
    /// Recorded or synthetic data, or the Flatpak build
    Unavailable,
    Failed(String),
}

impl SwapInStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Authorizing | Self::Running { .. })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Ready,
    Status(SwapInStatus),
}

fn parse_reply(line: &str) -> Option<Reply> {
    let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
    let fields: Vec<&str> = rest.split(' ').collect();
    Some(Reply::Status(match (kind, fields.as_slice()) {
        ("ready", [""]) => return Some(Reply::Ready),
        ("progress", [done, total]) => SwapInStatus::Running {
            done: done.parse().ok()?,
            total: total.parse().ok()?,
        },
        ("finished", [outcome, before, after]) => SwapInStatus::Finished {
            outcome: match *outcome {
                "completed" => SwapInOutcome::Completed,
                "cancelled" => SwapInOutcome::Cancelled,
                "low-memory" => SwapInOutcome::LowMemory,
                "incomplete" => SwapInOutcome::Incomplete,
                _ => return None,
            },
            before: before.parse().ok()?,
            after: after.parse().ok()?,
        },
        ("failed", _) => SwapInStatus::Failed(rest.to_owned()),
        _ => return None,
    }))
}

fn load_line(targets: &[SwapInTarget]) -> String {
    let mut line = String::from("load");
    for target in targets {
        let _ = write!(line, " {}:{}", target.pid, target.start_time_ticks);
    }
    line.push('\n');
    line
}

fn pkexec_path() -> &'static str {
    if std::path::Path::new("/run/wrappers/bin/pkexec").is_file() {
        "/run/wrappers/bin/pkexec"
    } else {
        "/usr/bin/pkexec"
    }
}

fn python_path() -> &'static str {
    option_env!("MC_SWAP_PYTHON").unwrap_or("/usr/bin/python3")
}

fn privileged_helper() -> Command {
    let mut command = Command::new(pkexec_path());
    command
        .args([python_path(), "-I", "-c", HELPER])
        .arg(SWAP_IN_RESERVE.to_string());
    command
}

/// Read-only feature probe on our own pagemap. Version checks miss backports
/// and container restrictions. This is called once, outside the UI pass.
fn supports_pagemap_scan() -> bool {
    use std::fs::File;
    #[repr(C)]
    struct PageRegion {
        start: u64,
        end: u64,
        categories: u64,
    }
    #[repr(C)]
    struct Scan {
        size: u64,
        flags: u64,
        start: u64,
        end: u64,
        walk_end: u64,
        vec: u64,
        vec_len: u64,
        max_pages: u64,
        category_inverted: u64,
        category_mask: u64,
        category_anyof_mask: u64,
        return_mask: u64,
    }
    let Ok(file) = File::open("/proc/self/pagemap") else {
        return false;
    };
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page <= 0 {
        return false;
    }
    let mut region = PageRegion {
        start: 0,
        end: 0,
        categories: 0,
    };
    let addr = (&mut region as *mut PageRegion) as usize as u64;
    let start = addr / page as u64 * page as u64;
    let mut scan = Scan {
        size: std::mem::size_of::<Scan>() as u64,
        flags: 0,
        start,
        end: start + page as u64,
        walk_end: 0,
        vec: addr,
        vec_len: 1,
        max_pages: 1,
        category_inverted: 0,
        category_mask: 1 << 4,
        category_anyof_mask: 0,
        return_mask: 1 << 4,
    };
    let request =
        ((3_u64 << 30) | (scan.size << 16) | (u64::from(b'f') << 8) | 16) as libc::c_ulong;
    let result = unsafe { libc::ioctl(file.as_raw_fd(), request, &mut scan) };
    result >= 0 && scan.walk_end > start
}

fn native_supported() -> bool {
    (unsafe { libc::geteuid() } != 0)
        && [
            pkexec_path(),
            python_path(),
            "/sys/fs/cgroup/cgroup.controllers",
        ]
        .iter()
        .all(|p| std::path::Path::new(p).is_file())
        && supports_pagemap_scan()
}

enum Message {
    Load(Vec<SwapInTarget>),
    Cancel,
    Close,
    /// A line of the helper with this number, or its end
    Helper(u64, Option<String>),
}

pub(crate) struct Handle {
    /// `None` where there is nothing to act on
    helper: Option<fn() -> Command>,
    worker: OnceLock<SyncSender<Message>>,
    status: Arc<LatestSlot<SwapInStatus>>,
    waker: Waker,
    closed: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
}

impl Handle {
    pub fn new(available: bool, waker: Waker) -> Self {
        Self {
            helper: (available && native_supported())
                .then_some(privileged_helper as fn() -> Command),
            worker: OnceLock::new(),
            status: Default::default(),
            waker,
            closed: Default::default(),
            cancelled: Default::default(),
            busy: Default::default(),
        }
    }

    /// Returns `false` if the request had to be dropped.
    pub fn load(&self, targets: Vec<SwapInTarget>) -> bool {
        let Some(helper) = self.helper else {
            self.status.publish(SwapInStatus::Unavailable);
            (self.waker)();
            return true;
        };
        if self.busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        if targets.is_empty()
            || targets.len() > MAX_TARGETS
            || targets
                .iter()
                .any(|t| t.pid <= 1 || t.start_time_ticks == 0)
        {
            self.status.publish(SwapInStatus::Failed(
                "Invalid or oversized process selection".into(),
            ));
            self.busy.store(false, Ordering::Release);
            (self.waker)();
            return true;
        }
        self.cancelled.store(false, Ordering::Release);
        let sent = self
            .worker
            .get_or_init(|| {
                let (sender, messages) = sync_channel(CAPACITY);
                let worker = Worker {
                    helper,
                    messages,
                    sender: sender.clone(),
                    status: self.status.clone(),
                    waker: self.waker.clone(),
                    closed: self.closed.clone(),
                    cancelled: self.cancelled.clone(),
                    busy: self.busy.clone(),
                    session: None,
                    retired: vec![],
                    started: 0,
                    waiting: None,
                    active: false,
                };
                std::thread::Builder::new()
                    .name("mc-swap-in".into())
                    .spawn(move || worker.run())
                    .expect("Failed to spawn the swap-in thread");
                sender
            })
            .try_send(Message::Load(targets))
            .is_ok();
        if !sent {
            self.busy.store(false, Ordering::Release);
        }
        sent
    }

    pub fn cancel(&self) -> bool {
        self.cancelled.store(true, Ordering::Release);
        self.worker.get().is_some_and(|worker| {
            let _ = worker.try_send(Message::Cancel);
            true
        })
    }

    pub fn available(&self) -> bool {
        self.helper.is_some()
    }

    pub fn take_status(&self) -> Option<SwapInStatus> {
        self.status.take()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // Not joined: the helper also ends by itself when its input closes with this process
        self.closed.store(true, Ordering::Release);
        if let Some(worker) = self.worker.get() {
            let _ = worker.try_send(Message::Close);
        }
    }
}

struct Session {
    number: u64,
    child: Child,
    stdin: ChildStdin,
    /// Authorized and waiting for commands
    ready: bool,
}

struct Worker {
    helper: fn() -> Command,
    messages: Receiver<Message>,
    sender: SyncSender<Message>,
    status: Arc<LatestSlot<SwapInStatus>>,
    waker: Waker,
    closed: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    session: Option<Session>,
    /// Helpers told to end, waited for once their output closes
    retired: Vec<(u64, Child)>,
    started: u64,
    /// Request to send once the helper is ready
    waiting: Option<Vec<SwapInTarget>>,
    active: bool,
}

impl Worker {
    fn run(mut self) {
        while !self.closed.load(Ordering::Acquire) {
            self.retired
                .retain_mut(|(_, child)| child.try_wait().ok().flatten().is_none());
            if self.active && self.cancelled.swap(false, Ordering::AcqRel) {
                self.cancel();
            }
            let received = if self.active || !self.retired.is_empty() {
                self.messages.recv_timeout(Duration::from_millis(100))
            } else {
                self.messages
                    .recv()
                    .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected)
            };
            match received {
                Ok(Message::Load(_)) if self.active => {}
                Ok(Message::Load(_)) if self.cancelled.swap(false, Ordering::AcqRel) => {
                    self.publish(SwapInStatus::NotAuthorized);
                }
                Ok(Message::Load(_)) if !self.retired.is_empty() => {
                    self.publish(SwapInStatus::Failed(
                        "Previous authorization is still closing".into(),
                    ));
                }
                Ok(Message::Load(targets)) => self.load_or_fail(targets),
                Ok(Message::Cancel) => self.cancel(),
                Ok(Message::Close) => break,
                Ok(Message::Helper(number, line)) => self.helper_output(number, line),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        self.retire();
        // Reap children off the UI thread. Elevated helpers observe the closed pipe.
        for (_, mut child) in self.retired {
            let _ = child.wait();
        }
    }

    fn publish(&mut self, status: SwapInStatus) {
        self.active = status.is_active();
        self.busy.store(self.active, Ordering::Release);
        self.status.publish(status);
        (self.waker)();
    }

    fn load_or_fail(&mut self, targets: Vec<SwapInTarget>) {
        if let Err(error) = self.load(targets) {
            self.retire();
            self.publish(SwapInStatus::Failed(error.to_string()));
        }
    }

    fn load(&mut self, targets: Vec<SwapInTarget>) -> std::io::Result<()> {
        match &mut self.session {
            Some(session) if session.ready => {
                session.stdin.write_all(load_line(&targets).as_bytes())?;
                self.publish(SwapInStatus::Running { done: 0, total: 0 });
            }
            _ => {
                self.start_helper()?;
                self.waiting = Some(targets);
                self.publish(SwapInStatus::Authorizing);
            }
        }
        Ok(())
    }

    fn start_helper(&mut self) -> std::io::Result<()> {
        let mut child = (self.helper)()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        self.started += 1;
        let number = self.started;
        let stdin = child.stdin.take().expect("stdin is piped");
        let fd = stdin.as_raw_fd();
        // An unresponsive helper must not block cancellation on a full pipe.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            let error = std::io::Error::last_os_error();
            drop(stdin);
            cancel_child(&mut child);
            let _ = child.wait();
            return Err(error);
        }
        let stdout = child.stdout.take().expect("stdout is piped");
        self.session = Some(Session {
            number,
            child,
            stdin,
            ready: false,
        });
        let sender = self.sender.clone();
        std::thread::Builder::new()
            .name("mc-swap-in-out".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if sender.send(Message::Helper(number, Some(line))).is_err() {
                        return;
                    }
                }
                let _ = sender.send(Message::Helper(number, None));
            })?;
        Ok(())
    }

    fn cancel(&mut self) {
        if !self.active {
            return;
        }
        match &mut self.session {
            // The helper answers with `finished cancelled`
            Some(session) if session.ready => {
                if let Err(error) = session.stdin.write_all(b"cancel\n") {
                    self.retire();
                    self.publish(SwapInStatus::Failed(error.to_string()));
                }
            }
            _ => {
                self.retire();
                self.publish(SwapInStatus::NotAuthorized);
            }
        }
    }

    /// Ends the helper, or the password prompt that would start it.
    fn retire(&mut self) {
        self.waiting = None;
        if let Some(session) = self.session.take() {
            let mut child = session.child;
            drop(session.stdin);
            cancel_child(&mut child);
            self.retired.push((session.number, child));
        }
    }

    fn helper_output(&mut self, number: u64, line: Option<String>) {
        if let Some(at) = self.retired.iter().position(|(n, _)| *n == number) {
            if line.is_none() && self.retired[at].1.try_wait().ok().flatten().is_some() {
                self.retired.swap_remove(at);
            }
            return;
        }
        let Some(session) = self.session.as_mut().filter(|s| s.number == number) else {
            return;
        };
        let Some(line) = line else {
            return self.helper_ended();
        };
        match parse_reply(&line) {
            Some(Reply::Ready) => {
                session.ready = true;
                if let Some(targets) = self.waiting.take() {
                    self.load_or_fail(targets);
                }
            }
            Some(Reply::Status(status)) => {
                if !status.is_active() {
                    self.retire();
                }
                self.publish(status);
            }
            None => {}
        }
    }

    fn helper_ended(&mut self) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        self.waiting = None;
        drop(session.stdin);
        // EOF may precede exit or an authorization agent may close stdout
        // while still alive. Do not indefinitely wait on the worker thread.
        let mut status = session.child.try_wait();
        for _ in 0..10 {
            if !matches!(status, Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            status = session.child.try_wait();
        }
        if matches!(status, Ok(None)) {
            cancel_child(&mut session.child);
            self.retired.push((session.number, session.child));
        }
        if self.active {
            let refused = !session.ready
                && matches!(
                    status.as_ref().map(|s| s.and_then(|s| s.code())),
                    Ok(Some(126 | 127))
                );
            self.publish(if refused {
                SwapInStatus::NotAuthorized
            } else {
                SwapInStatus::Failed(match status {
                    Ok(Some(status)) => status.to_string(),
                    Ok(None) => "Helper closed output before exiting".into(),
                    Err(error) => error.to_string(),
                })
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn handle(helper: fn() -> Command) -> Handle {
        let mut handle = Handle::new(false, Arc::new(|| {}));
        handle.helper = Some(helper);
        handle
    }

    fn unprivileged_helper() -> Command {
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-I", "-c", HELPER, "0"]);
        if unsafe { libc::geteuid() } == 0 {
            command.env("PKEXEC_UID", "65534");
        }
        command
    }

    /// The first status that ends a request.
    fn result(handle: &Handle) -> SwapInStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match handle.take_status() {
                Some(status) if !status.is_active() => return status,
                _ => {}
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn replies_are_parsed() {
        for (line, status) in [
            (
                "progress 5 10",
                SwapInStatus::Running { done: 5, total: 10 },
            ),
            (
                "finished low-memory 9 3",
                SwapInStatus::Finished {
                    outcome: SwapInOutcome::LowMemory,
                    before: 9,
                    after: 3,
                },
            ),
            (
                "failed no such file",
                SwapInStatus::Failed("no such file".into()),
            ),
        ] {
            assert_eq!(parse_reply(line), Some(Reply::Status(status)));
        }
        assert_eq!(parse_reply("ready"), Some(Reply::Ready));
        assert_eq!(parse_reply("finished soon 1 2"), None);
        assert_eq!(parse_reply("progress 1"), None);
    }

    #[test]
    fn invalid_generation_is_not_reported_as_success() {
        let handle = handle(unprivileged_helper);
        // A start time that no process has: nothing is read
        let target = SwapInTarget {
            pid: std::process::id(),
            start_time_ticks: u64::MAX,
        };
        assert!(handle.load(vec![target]));
        assert!(matches!(result(&handle), SwapInStatus::Failed(_)));
    }

    #[test]
    fn a_dismissed_prompt_can_be_repeated() {
        let handle = handle(|| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 126"]);
            command
        });
        for _ in 0..2 {
            assert!(handle.load(vec![SwapInTarget {
                pid: 12345,
                start_time_ticks: 1
            }]));
            assert_eq!(result(&handle), SwapInStatus::NotAuthorized);
        }
    }

    #[test]
    fn a_waiting_prompt_can_be_cancelled() {
        let handle = handle(|| {
            let mut command = Command::new("/bin/sleep");
            command.arg("30");
            command
        });
        assert!(handle.load(vec![SwapInTarget {
            pid: 12345,
            start_time_ticks: 1
        }]));
        assert!(handle.cancel());
        assert_eq!(result(&handle), SwapInStatus::NotAuthorized);
    }

    #[test]
    fn closed_output_does_not_hold_worker_forever() {
        let handle = handle(|| {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", "exec 1>&-; exec /bin/sleep 30"]);
            c
        });
        assert!(handle.load(vec![SwapInTarget {
            pid: 12345,
            start_time_ticks: 1
        }]));
        let started = Instant::now();
        assert!(matches!(result(&handle), SwapInStatus::Failed(_)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn concurrent_load_does_not_clear_cancel_or_replace_status() {
        let handle = handle(|| {
            let mut c = Command::new("/bin/sleep");
            c.arg("30");
            c
        });
        let t = SwapInTarget {
            pid: 12345,
            start_time_ticks: 1,
        };
        assert!(handle.load(vec![t]));
        assert!(!handle.load(vec![t]));
        assert!(handle.cancel());
        assert_eq!(result(&handle), SwapInStatus::NotAuthorized);
    }

    #[test]
    fn protected_and_oversized_targets_never_start_worker() {
        let handle = handle(unprivileged_helper);
        for targets in [
            vec![SwapInTarget {
                pid: 1,
                start_time_ticks: 1,
            }],
            vec![
                SwapInTarget {
                    pid: 2,
                    start_time_ticks: 1
                };
                MAX_TARGETS + 1
            ],
        ] {
            assert!(handle.load(targets));
            assert!(matches!(
                handle.take_status(),
                Some(SwapInStatus::Failed(_))
            ));
            assert!(handle.worker.get().is_none());
        }
    }

    #[test]
    fn nothing_is_started_for_recorded_data() {
        let handle = Handle::new(false, Arc::new(|| {}));
        assert!(handle.load(vec![]));
        assert_eq!(handle.take_status(), Some(SwapInStatus::Unavailable));
        assert!(handle.worker.get().is_none());
    }
}
