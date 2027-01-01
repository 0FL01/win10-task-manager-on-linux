/* magpie_client/client.rs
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

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

use crate::log_compat::{g_critical, g_debug};
use arrayvec::ArrayString;

use magpie_types::about::{about_response, About};
use magpie_types::apps::apps_icon_response::AppsIconResponseValue;
use magpie_types::apps::apps_response::AppList;
use magpie_types::apps::icon::Icon;
pub use magpie_types::apps::App;
use magpie_types::apps::{apps_icon_response, apps_response};
use magpie_types::battery::battery_response;
use magpie_types::battery::battery_response::BatteryList;
pub use magpie_types::battery::Battery;
use magpie_types::common::Empty;
use magpie_types::cpu::cpu_response;
pub use magpie_types::cpu::Cpu;
use magpie_types::disks::disks_response;
use magpie_types::disks::disks_response::{DiskList, OptionalSmartData};
use magpie_types::disks::disks_response_error::Error;
pub use magpie_types::disks::{Disk, DiskKind, ErrorEjectFailed, SmartData};
use magpie_types::fan::fans_response;
use magpie_types::fan::fans_response::FanList;
pub use magpie_types::fan::{Fan, HwmonChip, TemperatureSensor};
use magpie_types::gpus::gpus_response;
use magpie_types::gpus::gpus_response::GpuMap;
pub use magpie_types::gpus::Gpu;
use magpie_types::ipc::{self, response};
use magpie_types::memory::memory_response::MemoryInfo;
use magpie_types::memory::{memory_request, memory_response};
pub use magpie_types::memory::{Memory, MemoryDevice};
use magpie_types::network::connections_response;
use magpie_types::network::connections_response::ConnectionList;
pub use magpie_types::network::Connection;
use magpie_types::processes::processes_response;
use magpie_types::processes::processes_response::ProcessMap;
pub use magpie_types::processes::Process;
use magpie_types::prost::Message;
use magpie_types::services::services_response;
use magpie_types::services::services_response::ServiceList;
pub use magpie_types::services::Service;

use crate::flatpak_app_path;
use crate::{fatal_error as show_error_dialog_and_exit, flatpak_data_dir, is_flatpak};

mod nng {
    pub use nng_c_sys::nng_errno_enum::*;
}

type ResponseBody = response::Body;
type AboutResponse = about_response::Response;
type AppsResponse = apps_response::Response;
type AppsIconResponse = apps_icon_response::Response;
type CpuResponse = cpu_response::Response;
type DisksResponse = disks_response::Response;
type FansResponse = fans_response::Response;
type BatteriesResponse = battery_response::Response;
type GpusResponse = gpus_response::Response;
type MemoryResponse = memory_response::Response;
type ConnectionsResponse = connections_response::Response;
type ProcessesResponse = processes_response::Response;
type ServicesResponse = services_response::Response;

const ENV_MC_DEBUG_MAGPIE_PROCESS_SOCK: &str = "MC_DEBUG_MAGPIE_PROCESS_SOCK";

macro_rules! parse_response {
    ($response: ident, $body_kind: path, $response_kind_ok: path, $response_kind_err: path, $do: expr) => {{
        let expected_type = stringify!($response_kind_ok);
        match $response {
            Some($body_kind(response)) => match response.response {
                Some($response_kind_ok(arg)) => $do(arg),
                Some($response_kind_err(e)) => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Error while getting {}: {:?}",
                        expected_type,
                        e
                    );
                    Default::default()
                }
                _ => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Unexpected response: {:?}",
                        response.response
                    );
                    Default::default()
                }
            },
            _ => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Unexpected response: {:?}",
                    $response
                );
                Default::default()
            }
        }
    }};
}

macro_rules! parse_response_with_err {
    ($response: ident, $body_kind: path, $response_kind_ok: path, $response_kind_err: path, $do: expr) => {{
        match $response {
            Some($body_kind(response)) => match response.response {
                Some($response_kind_ok(arg)) => Some(Ok($do(arg))),
                Some($response_kind_err(e)) => Some(Err(e)),
                _ => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Unexpected response: {:?}",
                        response.response
                    );
                    None
                }
            },
            _ => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Unexpected response: {:?}",
                    $response
                );
                None
            }
        }
    }};
}

fn parse_about_response(response: Option<ResponseBody>) -> Option<About> {
    parse_response!(
        response,
        ResponseBody::About,
        AboutResponse::AboutInfo,
        AboutResponse::Error,
        Some
    )
}

fn random_string<const CAP: usize>() -> ArrayString<CAP> {
    let mut result = ArrayString::new();
    for _ in 0..CAP {
        if rand::random::<bool>() {
            result.push(rand::random_range(b'a'..=b'z') as char);
        } else {
            result.push(rand::random_range(b'0'..=b'9') as char);
        }
    }

    result
}

fn magpie_command(socket_addr: &str) -> std::process::Command {
    let mut command = if is_flatpak() {
        let app_path = std::path::Path::new(flatpak_app_path());
        let app = if app_path.is_absolute() {
            app_path
        } else {
            // Guaranteed not to resolve a binary from the host PATH.
            std::path::Path::new("/dev/null")
        };
        let mut cmd = std::process::Command::new("/usr/bin/flatpak-spawn");
        cmd.args(["--host", "--watch-bus", "--env=LD_PRELOAD="])
            .arg(format!(
                "--env=MC_MAGPIE_HW_DB={}",
                app.join("share/missioncenter/hw.db").display()
            ))
            .arg(format!(
                "--env=RUST_LOG={}",
                std::env::var("RUST_LOG").unwrap_or_default()
            ))
            .arg(app.join("bin/missioncenter-magpie"));
        cmd
    } else {
        let name = "missioncenter-magpie";
        let executable = std::env::current_exe()
            .ok()
            .and_then(|current| {
                let directory = current.parent()?;
                let sibling = directory.join(name);
                let development_tree = directory
                    .file_name()
                    .is_some_and(|name| name == "debug" || name == "release");
                (sibling.is_file() || !development_tree).then_some(sibling)
            })
            .unwrap_or_else(|| name.into());
        std::process::Command::new(executable)
    };

    command
        .env_remove("LD_PRELOAD")
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .arg("--addr")
        .arg(socket_addr);

    command
}

fn connect_socket(socket: &mut nng_c::Socket, socket_addr: &str) -> bool {
    connect_socket_with_log(socket, socket_addr, false)
}

fn connect_socket_with_log(socket: &mut nng_c::Socket, socket_addr: &str, starting: bool) -> bool {
    let _ = socket.close();
    socket.id = 0;

    let new_socket = match nng_c::Socket::req0().map_err(|e| e.raw_code()) {
        Ok(s) => s,
        Err(error_code) => {
            let msg = match error_code {
                nng::NNG_ENOMEM => "Out of memory".to_string(),
                nng::NNG_ENOTSUP => "Protocol not supported".to_string(),
                _ => format!("Unknown error: {error_code}"),
            };
            g_critical!("TaskManager::Gatherer", "Failed to open socket: {msg}");
            return false;
        }
    };

    *socket = new_socket;

    match socket
        .connect(nng_c::str::String::new(socket_addr.as_bytes()))
        .map_err(|e| e.raw_code())
    {
        Ok(_) => true,
        Err(error_code) => {
            let msg = match error_code {
                nng::NNG_EADDRINVAL => "An invalid url was specified".to_string(),
                nng::NNG_ECLOSED => "The socket is not open".to_string(),
                nng::NNG_ECONNREFUSED => "The remote peer refused the connection".to_string(),
                nng::NNG_ECONNRESET => "The remote peer reset the connection".to_string(),
                nng::NNG_EINVAL => {
                    "An invalid set of flags or an invalid url was specified".to_string()
                }
                nng::NNG_ENOMEM => "Insufficient memory is available".to_string(),
                nng::NNG_EPEERAUTH => "Authentication or authorization failure".to_string(),
                nng::NNG_EPROTO => "A protocol error occurred".to_string(),
                nng::NNG_EUNREACHABLE => "The remote address is not reachable".to_string(),
                _ => format!("Unknown error: {error_code}"),
            };
            if starting && error_code == nng::NNG_ECONNREFUSED {
                log::debug!(target: "TaskManager::Gatherer", "Waiting for daemon socket: {msg}");
            } else {
                g_critical!("TaskManager::Gatherer", "Failed to dial socket: {msg}");
            }
            false
        }
    }
}

/// A one-shot REQ socket for destructive guarded service actions only.
/// nng 1.11.1 disables timer and disconnect retries with NNG_DURATION_INFINITE (-1).
fn guarded_action_socket(address: &str, recv_timeout: i32) -> Option<nng_c::Socket> {
    let socket = nng_c::Socket::req0().ok()?;
    // SAFETY: socket is owned for the duration of this call; all option names are
    // NUL-terminated constants from the matching nng-c-sys and values are durations.
    for (name, value) in [
        (nng_c_sys::NNG_OPT_REQ_RESENDTIME, -1),
        (nng_c_sys::NNG_OPT_SENDTIMEO, 1000),
        (nng_c_sys::NNG_OPT_RECVTIMEO, recv_timeout),
    ] {
        if unsafe { nng_c_sys::nng_socket_set_ms(*socket, name.as_ptr().cast(), value) } != 0 {
            return None;
        }
    }
    socket
        .connect_with(
            nng_c::str::String::new(address.as_bytes()),
            nng_c::socket::ConnectOptions::new().with_async(),
        )
        .ok()?;
    Some(socket)
}

fn guarded_action_exchange(
    address: &str,
    request: ipc::Request,
    recv_timeout: i32,
) -> Option<ipc::Response> {
    let socket = guarded_action_socket(address, recv_timeout)?;
    let encoded = request.encode_to_vec();
    socket
        .send(nng_c::socket::Buf::from(encoded.as_slice()))
        .ok()?;
    let message = socket.recv_msg().ok()?;
    ipc::Response::decode(message.body()).ok()
}

fn make_request(
    request: ipc::Request,
    socket: &mut nng_c::Socket,
    socket_addr: &str,
) -> Option<ipc::Response> {
    fn try_reconnect(socket: &mut nng_c::Socket, socket_addr: &str) {
        socket.close();

        for i in 0..=5 {
            if !connect_socket(socket, socket_addr) {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to reconnect to Magpie. Retrying in 100ms (try {}/5)",
                    i + 1
                );
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }

            return;
        }

        show_error_dialog_and_exit(
            "Lost connection to Magpie and failed to reconnect after 5 tries. Giving up.",
        );
    }

    use crate::profile::{Phase, Span};
    let encode = Span::new(Phase::IpcEncode);
    let mut req_buf = Vec::new();

    if let Err(e) = request.encode(&mut req_buf) {
        g_critical!(
            "TaskManager::Gatherer",
            "Failed to encode request {:?}: {}",
            req_buf,
            e
        );
        return None;
    }

    drop(encode);
    let send = Span::new(Phase::IpcSend);
    if let Err(error_code) = socket
        .send(nng_c::socket::Buf::from(req_buf.as_slice()))
        .map_err(|e| e.raw_code())
    {
        match error_code {
            nng::NNG_EAGAIN => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: The operation would block, but NNG_FLAG_NONBLOCK was specified"
                );
            }
            nng::NNG_ECLOSED => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: The socket is not open"
                );
                try_reconnect(socket, socket_addr);
            }
            nng::NNG_EINVAL => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: An invalid set of flags was specified"
                );
            }
            nng::NNG_EMSGSIZE => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: The value of size is too large"
                );
            }
            nng::NNG_ENOMEM => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: Insufficient memory is available"
                );
            }
            nng::NNG_ENOTSUP => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: The protocol for socket does not support sending"
                );
            }
            nng::NNG_ESTATE => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: The socket cannot send data in this state"
                );
            }
            nng::NNG_ETIMEDOUT => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: The operation timed out"
                );
            }
            _ => {
                g_critical!(
                    "TaskManager::Gatherer",
                    "Failed to send request: Unknown error: {error_code}",
                );
            }
        }
        return None;
    }

    drop(send);
    let wait = Span::new(Phase::IpcWait);
    let message = match socket.recv_msg().map_err(|e| e.raw_code()) {
        Ok(buffer) => buffer,
        Err(error_code) => {
            match error_code {
                nng::NNG_EAGAIN => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: The operation would block, but NNG_FLAG_NONBLOCK was specified"
                    );
                }
                nng::NNG_ECLOSED => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: The socket is not open"
                    );
                    try_reconnect(socket, socket_addr);
                }
                nng::NNG_EINVAL => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: An invalid set of flags was specified"
                    );
                }
                nng::NNG_EMSGSIZE => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: The received message did not fit in the size provided"
                    );
                }
                nng::NNG_ENOMEM => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: Insufficient memory is available"
                    );
                }
                nng::NNG_ENOTSUP => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: The protocol for socket does not support receiving"
                    );
                }
                nng::NNG_ESTATE => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: The socket cannot receive data in this state"
                    );
                }
                nng::NNG_ETIMEDOUT => {
                    g_debug!(
                        "TaskManager::Gatherer",
                        "No message received for 64ms, waiting and trying again..."
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Failed to read message: Unknown error: {error_code}",
                    );
                }
            };
            return None;
        }
    };

    drop(wait);
    if message.body().is_empty() {
        g_critical!(
            "TaskManager::Gatherer",
            "Failed to read response: Empty message"
        );
        return None;
    }

    let mut decode = Span::new(Phase::IpcDecode);
    decode.items(message.body().len());
    let response = match ipc::Response::decode(message.body()) {
        Ok(r) => r,
        Err(e) => {
            g_critical!(
                "TaskManager::Gatherer",
                "Error while decoding response: {:?}",
                e
            );
            return None;
        }
    };

    Some(response)
}

pub struct Client {
    socket: RefCell<nng_c::Socket>,

    socket_addr: Arc<str>,
    child_thread: RefCell<std::thread::JoinHandle<()>>,
    stop_requested: Arc<AtomicBool>,

    core_count: AtomicU32,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Client {
    pub fn new() -> Self {
        let socket_addr =
            if let Ok(mut existing_sock) = std::env::var(ENV_MC_DEBUG_MAGPIE_PROCESS_SOCK) {
                existing_sock.push('\0');
                Arc::from(existing_sock)
            } else {
                if is_flatpak() {
                    Arc::from(format!(
                        "ipc://{}/magpie-{}.ipc\0",
                        flatpak_data_dir().display(),
                        random_string::<8>()
                    ))
                } else {
                    Arc::from(format!("ipc:///tmp/magpie_{}.ipc\0", random_string::<8>()))
                }
            };

        let socket = nng_c::Socket::req0().expect("Could not create initial socket");

        Self {
            socket: RefCell::new(socket),

            socket_addr,
            child_thread: RefCell::new(std::thread::spawn(|| {})),
            stop_requested: Arc::new(AtomicBool::new(false)),

            core_count: AtomicU32::new(1),
        }
    }

    pub fn start(&self) {
        fn start_magpie_process_thread(
            socket_addr: Arc<str>,
            stop_requested: Arc<AtomicBool>,
        ) -> std::thread::JoinHandle<()> {
            std::thread::spawn(move || {
                fn spawn_child(socket_addr: &str) -> std::process::Child {
                    match magpie_command(socket_addr.trim_end_matches('\0')).spawn() {
                        Ok(child) => child,
                        Err(e) => {
                            g_critical!(
                                "TaskManager::Gatherer",
                                "Failed to spawn Magpie process: {}",
                                &e
                            );
                            show_error_dialog_and_exit(&format!(
                                "Failed to spawn Magpie process: {}",
                                e
                            ));
                        }
                    }
                }

                let mut child = spawn_child(&socket_addr);

                while !stop_requested.load(Ordering::Relaxed) {
                    match child.try_wait() {
                        Ok(Some(exit_status)) => {
                            let _ = std::fs::remove_file(&socket_addr[6..]);

                            if !stop_requested.load(Ordering::Relaxed) {
                                g_critical!(
                                    "TaskManager::Gatherer",
                                    "Magpie process exited unexpectedly: {}. Restarting...",
                                    exit_status
                                );
                                std::mem::swap(&mut child, &mut spawn_child(&socket_addr));
                            }
                        }
                        Ok(None) => {
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                        Err(e) => {
                            g_critical!(
                                "TaskManager::Gatherer",
                                "Failed to wait for Gatherer process to stop: {}",
                                &e
                            );
                            show_error_dialog_and_exit(&format!(
                                "Failed to wait for Gatherer process to stop: {}",
                                e
                            ));
                        }
                    }
                }

                // Native profiling needs the daemon's final aggregate. Give its
                // existing TERM handler a bounded grace period; ordinary shutdown
                // and the Flatpak spawner retain their previous behavior.
                #[cfg(unix)]
                if crate::profile::enabled() && !is_flatpak() {
                    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
                        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
                            let deadline = std::time::Instant::now() + Duration::from_secs(1);
                            while std::time::Instant::now() < deadline {
                                match child.try_wait() {
                                    Ok(Some(_)) => return,
                                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                                    Err(_) => break,
                                }
                            }
                            log::warn!(target: "TaskManager::Profile",
                                "daemon profile shutdown exceeded grace period; final report may be incomplete");
                        }
                    }
                }
                let _ = child.kill();
            })
        }

        if !std::env::var(ENV_MC_DEBUG_MAGPIE_PROCESS_SOCK).is_ok() {
            *self.child_thread.borrow_mut() =
                start_magpie_process_thread(self.socket_addr.clone(), self.stop_requested.clone());
        }

        // The socket can already be ready (especially an externally supplied daemon).
        // Keep the existing 15 s startup budget, but do not impose a successful-path sleep.
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut retry_delay = Duration::from_millis(5);
        loop {
            if connect_socket_with_log(&mut self.socket.borrow_mut(), &self.socket_addr, true) {
                return;
            }
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                break;
            };
            std::thread::sleep(remaining.min(retry_delay));
            retry_delay = (retry_delay * 2).min(Duration::from_millis(100));
        }

        show_error_dialog_and_exit("Failed to connect to Gatherer socket");
    }

    pub fn stop(&self) {
        self.stop_requested.store(true, Ordering::Relaxed);
        let child_thread = std::mem::replace(
            &mut *self.child_thread.borrow_mut(),
            std::thread::spawn(|| {}),
        );
        let _ = child_thread.join();
        // The persistent app data directory outlives the async host-spawn process.
        // This path is unique to this client; never unlink an external debug socket.
        if let (true, None, Some(path)) = (
            is_flatpak(),
            std::env::var_os(ENV_MC_DEBUG_MAGPIE_PROCESS_SOCK),
            self.socket_addr.strip_prefix("ipc://"),
        ) {
            let _ = std::fs::remove_file(path.trim_end_matches('\0'));
        }
    }
}

impl Client {
    pub fn try_about(&self) -> Option<About> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(ipc::req_get_about(), &mut socket, self.socket_addr.as_ref())
            .and_then(|response| response.body);

        parse_about_response(response)
    }

    pub fn cpu(&self) -> Cpu {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(ipc::req_get_cpu(), &mut socket, self.socket_addr.as_ref())
            .and_then(|response| response.body);

        let cpu = parse_response!(
            response,
            ResponseBody::Cpu,
            CpuResponse::Cpu,
            CpuResponse::Error,
            |cpu: Cpu| cpu
        );
        self.core_count.store(
            cpu.core_usage_percent.len().max(1) as u32,
            Ordering::Relaxed,
        );

        cpu
    }

    pub fn memory(&self) -> Memory {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_memory(memory_request::Kind::Memory),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Memory,
            MemoryResponse::MemoryInfo,
            MemoryResponse::Error,
            |memory: MemoryInfo| {
                let Some(memory_response::memory_info::Response::Memory(memory)) = memory.response
                else {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Unexpected response when getting memory",
                    );
                    return Default::default();
                };

                memory
            }
        )
    }

    pub fn memory_devices(&self) -> Vec<MemoryDevice> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_memory(memory_request::Kind::MemoryDevices),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Memory,
            MemoryResponse::MemoryInfo,
            MemoryResponse::Error,
            |memory: MemoryInfo| {
                let Some(memory_response::memory_info::Response::MemoryDevices(mut devices)) =
                    memory.response
                else {
                    g_critical!(
                        "TaskManager::Gatherer",
                        "Unexpected response when getting memory devices",
                    );
                    return vec![];
                };

                std::mem::take(&mut devices.devices)
            }
        )
    }

    /// Disk inventory and fresh backend SMART cache from the same response.
    /// Older daemons leave the cache empty; no legacy SMART request is made.
    pub fn disks_snapshot(&self) -> DiskList {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(ipc::req_get_disks(), &mut socket, self.socket_addr.as_ref())
            .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Disks,
            DisksResponse::Disks,
            DisksResponse::Error,
            |disks: DiskList| disks
        )
    }

    pub fn eject_disk(&self, disk_id: String) -> Result<(), ErrorEjectFailed> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_eject_disk(disk_id),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        let result = parse_response_with_err!(
            response,
            ResponseBody::Disks,
            DisksResponse::Eject,
            DisksResponse::Error,
            |_: Empty| { () }
        );

        let Some(result) = result else { return Ok(()) };
        match result {
            Ok(()) => Ok(()),
            Err(e) => match e.error {
                Some(Error::Eject(e)) => Err(e),
                _ => {
                    g_critical!("TaskManager::Gatherer", "Unexpected error response: {e:?}");
                    Ok(())
                }
            },
        }
    }

    pub fn smart_data(&self, disk_id: String) -> Option<SmartData> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_smart_data(disk_id),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Disks,
            DisksResponse::Smart,
            DisksResponse::Error,
            |mut smart_data: OptionalSmartData| { std::mem::take(&mut smart_data.smart) }
        )
    }

    /// Fans and temperature sensors as one snapshot. `None` is a failed request, which is not
    /// an empty inventory.
    pub fn fans_snapshot(&self) -> Option<FanList> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(ipc::req_get_fans(), &mut socket, self.socket_addr.as_ref())
            .and_then(|response| response.body);

        parse_response_with_err!(
            response,
            ResponseBody::Fans,
            FansResponse::Fans,
            FansResponse::Error,
            |fans: FanList| fans
        )
        .and_then(|result| {
            result
                .inspect_err(|e| {
                    g_critical!("TaskManager::Gatherer", "Error while getting fans: {e:?}")
                })
                .ok()
        })
    }

    pub fn batteries_info(&self) -> Vec<Battery> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_batteries(),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Batteries,
            BatteriesResponse::Batteries,
            BatteriesResponse::Error,
            |mut batteries: BatteryList| { std::mem::take(&mut batteries.batteries) }
        )
    }

    pub fn network_connections(&self) -> HashMap<String, Connection> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_connections(),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Connections,
            ConnectionsResponse::Connections,
            ConnectionsResponse::Error,
            |mut connections: ConnectionList| { std::mem::take(&mut connections.connections) }
        )
    }

    pub fn gpus_snapshot(&self) -> GpuMap {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(ipc::req_get_gpus(), &mut socket, self.socket_addr.as_ref())
            .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Gpus,
            GpusResponse::Gpus,
            GpusResponse::Error,
            |gpus: GpuMap| gpus
        )
    }

    pub fn processes(&self) -> HashMap<u32, Process> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_processes(),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        let mut processes = parse_response!(
            response,
            ResponseBody::Processes,
            ProcessesResponse::Processes,
            ProcessesResponse::Error,
            |mut processes: ProcessMap| std::mem::take(&mut processes.processes)
        );

        // Share of the whole machine, as in the Windows Task Manager
        let factor = self.core_count.load(Ordering::Relaxed) as f32;
        for process in processes.values_mut() {
            process.usage_stats.cpu_usage /= factor;
        }

        processes
    }

    pub fn apps(&self) -> HashMap<String, App> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(ipc::req_get_apps(), &mut socket, self.socket_addr.as_ref())
            .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Apps,
            AppsResponse::Apps,
            AppsResponse::Error,
            |mut app_list: AppList| {
                app_list
                    .apps
                    .drain(..)
                    .map(|app| (app.id.clone(), app))
                    .collect()
            }
        )
    }

    pub fn app_icons(&self, app_ids: Vec<String>) -> HashMap<String, Icon> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_app_icons(app_ids),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::AppIcons,
            AppsIconResponse::Values,
            AppsIconResponse::Error,
            |mut app_list: AppsIconResponseValue| {
                app_list
                    .pairs
                    .drain()
                    .map(|(k, v)| (k, v.icon.unwrap_or_default()))
                    .collect()
            }
        )
    }

    pub fn user_services(&self) -> HashMap<u64, Service> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_user_services(),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Services,
            ServicesResponse::Services,
            ServicesResponse::Error,
            |mut service_list: ServiceList| {
                service_list
                    .services
                    .drain(..)
                    .map(|service| (service.id, service))
                    .collect()
            }
        )
    }

    pub fn system_services(&self) -> HashMap<u64, Service> {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_system_services(),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Services,
            ServicesResponse::Services,
            ServicesResponse::Error,
            |mut service_list: ServiceList| {
                service_list
                    .services
                    .drain(..)
                    .map(|service| (service.id, service))
                    .collect()
            }
        )
    }

    pub fn service_logs(&self, service_id: u64, pid: Option<NonZeroU32>) -> String {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_get_logs(service_id, pid),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Services,
            ServicesResponse::Logs,
            ServicesResponse::Error,
            |logs| logs
        )
    }

    pub fn terminate_processes(&self, pids: Vec<u32>) {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_terminate_processes(pids),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Processes,
            ProcessesResponse::TermKill,
            ProcessesResponse::Error,
            |_| {}
        )
    }

    pub fn kill_processes(&self, pids: Vec<u32>) {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_kill_processes(pids),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Processes,
            ProcessesResponse::TermKill,
            ProcessesResponse::Error,
            |_| {}
        )
    }

    pub fn start_service(&self, service_id: u64) {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_start_service(service_id),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Services,
            ServicesResponse::Empty,
            ServicesResponse::Error,
            |_| {}
        )
    }

    pub fn confirmed_service_action(
        &self,
        target: &crate::ServiceTarget,
        action: crate::ServiceAction,
    ) -> bool {
        let request = ipc::req_guarded_service_action(
            target.id,
            target.guard(),
            action == crate::ServiceAction::Restart,
        );
        // A destructive service request must not be retransmitted after an
        // ambiguous reply or reconnect. Use a disposable REQ socket, independent
        // of the ordinary telemetry socket and its reconnection behavior.
        let response = guarded_action_exchange(self.socket_addr.as_ref(), request, 25_000)
            .and_then(|response| response.body);
        matches!(
            response,
            Some(ResponseBody::Services(response))
                if matches!(response.response, Some(ServicesResponse::Empty(_)))
        )
    }

    pub fn enable_service(&self, service_id: u64) {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_enable_service(service_id),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Services,
            ServicesResponse::Empty,
            ServicesResponse::Error,
            |_| {}
        )
    }

    pub fn disable_service(&self, service_id: u64) {
        let mut socket = self.socket.borrow_mut();

        let response = make_request(
            ipc::req_disable_service(service_id),
            &mut socket,
            self.socket_addr.as_ref(),
        )
        .and_then(|response| response.body);

        parse_response!(
            response,
            ResponseBody::Services,
            ServicesResponse::Empty,
            ServicesResponse::Error,
            |_| {}
        )
    }
}

#[cfg(test)]
mod about_response_tests {
    use super::*;

    #[test]
    fn successful_legacy_pending_and_ready_responses_stay_distinct() {
        // A real legacy protobuf response has no readiness field.
        let legacy = magpie_types::about::AboutResponse::decode(
            &[0x0a, 0x06, 0x0a, 0x00, 0x12, 0x00, 0x1a, 0x00][..],
        )
        .unwrap();
        let about = parse_about_response(Some(ResponseBody::About(legacy))).unwrap();
        assert_eq!(about.ready, None);

        for ready in [false, true] {
            let about = About {
                ready: Some(ready),
                ..Default::default()
            };
            let response = magpie_types::about::AboutResponse {
                response: Some(AboutResponse::AboutInfo(about.clone())),
            };
            assert_eq!(
                parse_about_response(Some(ResponseBody::About(response))),
                Some(about)
            );
        }
    }

    #[test]
    fn absent_malformed_and_daemon_error_responses_are_not_successes() {
        for response in [
            None,
            Some(ResponseBody::About(Default::default())),
            Some(ResponseBody::Cpu(Default::default())),
            Some(ResponseBody::About(magpie_types::about::AboutResponse {
                response: Some(AboutResponse::Error(Default::default())),
            })),
        ] {
            assert!(parse_about_response(response).is_none());
        }
    }
}

#[cfg(test)]
mod disk_snapshot_tests {
    use super::*;

    #[test]
    fn old_disk_fixture_defaults_to_an_empty_smart_cache() {
        let disk = Disk {
            id: "legacy".into(),
            ..Default::default()
        };
        let fixture = serde_json::json!({ "disks": [disk] });
        let snapshot: DiskList = serde_json::from_value(fixture).unwrap();
        assert_eq!(snapshot.disks[0].id, "legacy");
        assert!(snapshot.smart_data.is_empty());
    }

    #[test]
    fn legacy_protocol_snapshot_is_accepted_and_errors_default_to_empty() {
        let legacy = magpie_types::disks::DisksResponse::decode(&[0x12, 0x00][..]).unwrap();
        let response = Some(ResponseBody::Disks(legacy));
        let snapshot: DiskList = parse_response!(
            response,
            ResponseBody::Disks,
            DisksResponse::Disks,
            DisksResponse::Error,
            |disks: DiskList| disks
        );
        assert!(snapshot.smart_data.is_empty());
        let response = None;
        let empty: DiskList = parse_response!(
            response,
            ResponseBody::Disks,
            DisksResponse::Disks,
            DisksResponse::Error,
            |disks: DiskList| disks
        );
        assert_eq!(empty, DiskList::default());
    }
}

#[cfg(test)]
mod guarded_action_tests {
    use super::*;

    #[test]
    fn guarded_socket_disables_resend_with_finite_transport_deadlines() {
        let address = "inproc://tm-service-action-resend-fence";
        let server = nng_c::Socket::rep0().unwrap();
        server
            .listen(nng_c::str::String::new(address.as_bytes()))
            .unwrap();
        let socket = guarded_action_socket(address, 80).unwrap();
        for (name, expected) in [
            (nng_c_sys::NNG_OPT_REQ_RESENDTIME, -1),
            (nng_c_sys::NNG_OPT_SENDTIMEO, 1000),
            (nng_c_sys::NNG_OPT_RECVTIMEO, 80),
        ] {
            let mut observed = 0;
            // SAFETY: matching NNG socket, valid NUL-terminated options and output storage.
            assert_eq!(
                unsafe {
                    nng_c_sys::nng_socket_get_ms(*socket, name.as_ptr().cast(), &mut observed)
                },
                0
            );
            assert_eq!(observed, expected);
        }
        let receiver = std::thread::spawn(move || {
            // Receive exactly one request. Deliberately drop the connection and response.
            let request = server.recv_msg().expect("single request");
            let body = request.body().to_vec();
            drop(server);
            body
        });
        socket
            .send(nng_c::socket::Buf::from(&[0x01u8, 0x02][..]))
            .unwrap();
        assert!(socket.recv_msg().is_err());
        assert_eq!(receiver.join().unwrap(), [1, 2]);
        let replacement = nng_c::Socket::rep0().unwrap();
        replacement
            .listen(nng_c::str::String::new(address.as_bytes()))
            .unwrap();
        // SAFETY: valid socket and duration option.
        assert_eq!(
            unsafe {
                nng_c_sys::nng_socket_set_ms(
                    *replacement,
                    nng_c_sys::NNG_OPT_RECVTIMEO.as_ptr().cast(),
                    100,
                )
            },
            0
        );
        assert!(
            replacement.recv_msg().is_err(),
            "guarded request was retransmitted"
        );
    }
}
