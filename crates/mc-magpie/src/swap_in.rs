/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
//! Returns swapped memory of processes to RAM through a privileged helper. One helper serves
//! the whole run of Task Manager, so the password is asked once.
//!
//! The worker thread starts with the first request. It owns the helper and writes to it; a
//! reader thread per helper forwards what the helper prints.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write as _};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, OnceLock};

use crate::hardware_access::cancel_child;
use crate::{LatestSlot, Pid, Waker};

const HELPER: &str = include_str!("../../../support/taskmanager-swap-in");
const CAPACITY: usize = 16;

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
        ("ready", _) => return Some(Reply::Ready),
        ("progress", [done, total]) => SwapInStatus::Running {
            done: done.parse().ok()?,
            total: total.parse().ok()?,
        },
        ("finished", [outcome, before, after]) => SwapInStatus::Finished {
            outcome: match *outcome {
                "completed" => SwapInOutcome::Completed,
                "cancelled" => SwapInOutcome::Cancelled,
                "low-memory" => SwapInOutcome::LowMemory,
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

fn privileged_helper() -> Command {
    let mut command = Command::new("/usr/bin/pkexec");
    command
        .args(["/usr/bin/python3", "-I", "-c", HELPER])
        .arg(SWAP_IN_RESERVE.to_string());
    command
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
}

impl Handle {
    pub fn new(available: bool, waker: Waker) -> Self {
        Self {
            helper: available.then_some(privileged_helper as fn() -> Command),
            worker: OnceLock::new(),
            status: Default::default(),
            waker,
        }
    }

    /// Returns `false` if the request had to be dropped.
    pub fn load(&self, targets: Vec<SwapInTarget>) -> bool {
        let Some(helper) = self.helper else {
            self.status.publish(SwapInStatus::Unavailable);
            (self.waker)();
            return true;
        };
        self.worker
            .get_or_init(|| {
                let (sender, messages) = sync_channel(CAPACITY);
                let worker = Worker {
                    helper,
                    messages,
                    sender: sender.clone(),
                    status: self.status.clone(),
                    waker: self.waker.clone(),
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
            .is_ok()
    }

    pub fn cancel(&self) -> bool {
        self.worker
            .get()
            .is_some_and(|worker| worker.try_send(Message::Cancel).is_ok())
    }

    pub fn take_status(&self) -> Option<SwapInStatus> {
        self.status.take()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // Not joined: the helper also ends by itself when its input closes with this process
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
        while let Ok(message) = self.messages.recv() {
            match message {
                Message::Load(_) if self.active => {}
                Message::Load(targets) => self.load_or_fail(targets),
                Message::Cancel => self.cancel(),
                Message::Close => return self.retire(),
                Message::Helper(number, line) => self.helper_output(number, line),
            }
        }
    }

    fn publish(&mut self, status: SwapInStatus) {
        self.active = status.is_active();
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
                let _ = session.stdin.write_all(b"cancel\n");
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
            if line.is_none() {
                let _ = self.retired.swap_remove(at).1.wait();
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
            Some(Reply::Status(status)) => self.publish(status),
            None => {}
        }
    }

    fn helper_ended(&mut self) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        self.waiting = None;
        let status = session.child.wait();
        if self.active {
            // 126: the prompt was dismissed, 127: refused (pkexec(1))
            let refused =
                !session.ready && matches!(status.as_ref().map(|s| s.code()), Ok(Some(126 | 127)));
            self.publish(if refused {
                SwapInStatus::NotAuthorized
            } else {
                SwapInStatus::Failed(match status {
                    Ok(status) => status.to_string(),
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
    fn one_helper_serves_several_requests() {
        let handle = handle(unprivileged_helper);
        // A start time that no process has: nothing is read
        let target = SwapInTarget {
            pid: std::process::id(),
            start_time_ticks: u64::MAX,
        };
        for _ in 0..2 {
            assert!(handle.load(vec![target]));
            assert_eq!(
                result(&handle),
                SwapInStatus::Finished {
                    outcome: SwapInOutcome::Completed,
                    before: 0,
                    after: 0
                }
            );
        }
    }

    #[test]
    fn a_dismissed_prompt_can_be_repeated() {
        let handle = handle(|| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 126"]);
            command
        });
        for _ in 0..2 {
            assert!(handle.load(vec![]));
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
        assert!(handle.load(vec![]));
        assert!(handle.cancel());
        assert_eq!(result(&handle), SwapInStatus::NotAuthorized);
    }

    #[test]
    fn nothing_is_started_for_recorded_data() {
        let handle = Handle::new(false, Arc::new(|| {}));
        assert!(handle.load(vec![]));
        assert_eq!(handle.take_status(), Some(SwapInStatus::Unavailable));
        assert!(handle.worker.get().is_none());
    }
}
