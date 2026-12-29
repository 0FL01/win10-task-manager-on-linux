/* crates/mc-magpie/src/gatherer.rs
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

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::atomic::{self, AtomicBool, AtomicU64};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::client::{
    App, Battery, Client, Connection, Cpu, Disk, ErrorEjectFailed, Fan, Gpu, Memory, MemoryDevice,
    Process, Service, SmartData, TemperatureSensor,
};
use crate::log_compat::{g_critical, g_debug, g_warning};
use crate::profile::{self, Counter, Phase, Span};
use crate::{About, Icon, Pid, BASE_INTERVAL, INTERVAL_STEP};

/// Callback used to wake the consumer (typically `egui::Context::request_repaint`).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Capacity of the gatherer to UI event channel.
const EVENT_CAPACITY: usize = 64;
/// Capacity of the UI to gatherer request channel.
const REQUEST_CAPACITY: usize = 64;

/// Memory in use that is in no process's resident memory. `None`: not reported by the kernel.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OutsideMemory {
    /// RAM of GPU buffers, in bytes
    pub gpu: Option<u64>,
    /// RAM the GPU driver has freed but keeps for its next buffers, in bytes. The kernel can take
    /// it back when memory runs low, but does not count it as available.
    pub gpu_pool: Option<u64>,
    /// RAM holding compressed swap (zram), in bytes
    pub zram: Option<u64>,
}

impl OutsideMemory {
    fn read() -> Self {
        let zram: Vec<u64> = std::fs::read_dir("/sys/block")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|disk| disk.file_name().to_string_lossy().starts_with("zram"))
            .filter_map(|disk| std::fs::read_to_string(disk.path().join("mm_stat")).ok())
            .filter_map(|text| zram_memory(&text))
            .collect();
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        Self {
            gpu: meminfo_bytes(&meminfo, "GPUActive:"),
            gpu_pool: meminfo_bytes(&meminfo, "GPUReclaim:"),
            zram: (!zram.is_empty()).then(|| zram.iter().sum()),
        }
    }
}

/// A line of `/proc/meminfo`, in bytes
fn meminfo_bytes(meminfo: &str, name: &str) -> Option<u64> {
    let value = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
    let kib: u64 = value.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kib * 1024)
}

/// `mem_used_total`, the third field of `mm_stat`: what the compressed data takes in RAM
fn zram_memory(mm_stat: &str) -> Option<u64> {
    mm_stat.split_whitespace().nth(2)?.parse().ok()
}

/// One complete snapshot of the system state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Readings {
    /// Old daemons/fixtures have completed inventories. Pending is not hot-unplug.
    #[serde(default)]
    pub inventories_pending: bool,
    #[serde(default)]
    pub hardware: Option<crate::HardwareTelemetry>,
    /// Access validity generation; zero preserves legacy recorded fixtures.
    #[serde(default)]
    pub hardware_epoch: u64,
    pub cpu: Cpu,
    pub mem_info: Memory,
    pub mem_devices: Vec<MemoryDevice>,
    pub disks_info: Vec<Disk>,
    /// Cached, noninteractive SMART snapshots supplied by the host daemon.
    #[serde(default)]
    pub smart_data: HashMap<String, SmartData>,
    pub network_connections: HashMap<String, Connection>,
    pub gpus: HashMap<String, Gpu>,
    pub fans: Vec<Fan>,
    /// hwmon temperature channels, independent of fans
    #[serde(default)]
    pub temperatures: Vec<TemperatureSensor>,
    /// Indices into this snapshot's temperatures, only for hwmon-derived readings.
    #[serde(default)]
    pub cpu_temperature_sensor: Option<usize>,
    #[serde(default)]
    pub gpu_temperature_sensors: HashMap<String, usize>,
    pub batteries: Vec<Battery>,

    #[serde(default)]
    pub outside_memory: Option<OutsideMemory>,

    pub running_apps: HashMap<String, App>,
    pub running_processes: HashMap<u32, Process>,
    /// The machine all values here come from
    #[serde(default)]
    pub host: crate::host::Host,
    /// Owner of each process (`pid → user name`), read from `/proc` by the gatherer
    #[serde(default)]
    pub process_users: HashMap<u32, String>,
    /// Control group of each process (`pid → cgroup v2 path`), read from `/proc` by the
    /// gatherer; empty without the unified hierarchy and in Flatpak
    #[serde(default)]
    pub process_cgroups: HashMap<u32, String>,
    /// Per-process network usage could not be measured (netlink `sock_diag` unavailable). When
    /// available it counts TCP traffic of the user's own processes only (see `sockets`).
    #[serde(default)]
    pub network_unavailable: bool,

    pub user_services: HashMap<u64, Service>,
    pub system_services: HashMap<u64, Service>,
    pub includes_app_data: bool,
}

impl Default for Readings {
    fn default() -> Self {
        Self::new()
    }
}

impl Readings {
    pub fn new() -> Self {
        Self {
            inventories_pending: false,
            hardware: None,
            hardware_epoch: 0,
            cpu: Default::default(),
            mem_info: Memory::default(),
            mem_devices: vec![],
            disks_info: vec![],
            smart_data: HashMap::new(),
            network_connections: Default::default(),
            gpus: HashMap::new(),
            fans: vec![],
            temperatures: vec![],
            cpu_temperature_sensor: None,
            gpu_temperature_sensors: HashMap::new(),
            batteries: vec![],

            outside_memory: None,
            running_apps: HashMap::new(),
            running_processes: HashMap::new(),
            host: Default::default(),
            process_users: HashMap::new(),
            process_cgroups: HashMap::new(),
            network_unavailable: false,

            user_services: HashMap::new(),
            system_services: HashMap::new(),
            includes_app_data: true,
        }
    }
}

/// Requests from the UI. None of them block the caller; results arrive as [`Event`]s.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    TerminateProcesses(Vec<Pid>),
    KillProcesses(Vec<Pid>),
    ServiceLogs(u64, Option<NonZeroU32>),
    StartService(u64),
    StopService(u64),
    RestartService(u64),
    /// What else ends with a service; asked before `action` stops or restarts it
    ServiceImpact {
        action: Box<Request>,
        unit: String,
        user: bool,
    },
    EnableService(u64),
    DisableService(u64),
    EjectDisk(String),
    SmartData(String),
    AboutSystem,
    /// Return swapped memory to RAM; progress arrives through [`MagpieClient::take_swap_in`]
    SwapIn(Vec<crate::SwapInTarget>),
    CancelSwapIn,
    /// Return the RAM the GPU driver keeps for reuse; progress arrives like that of `SwapIn`
    ReleaseGpuPool,
    /// Owners of the RAM used by GPU buffers, read as root; the answer arrives through
    /// [`MagpieClient::take_gpu_memory_owners`]
    ReadGpuMemoryOwners,
    ReadSpd {
        id: u64,
    },
    InstallHardwareService {
        id: u64,
    },
    SetHardwareAccess {
        id: u64,
        enabled: bool,
        interactive: bool,
    },
    CancelHardware {
        id: u64,
    },
    /// Ends the current wait: the next snapshot is gathered immediately
    RefreshNow,
}

/// Results and notifications from the gatherer thread.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    IconsReady(HashMap<String, Icon>),
    ServiceLogs {
        service_id: u64,
        logs: String,
    },
    /// Answer to [`Request::ServiceImpact`]
    ServiceImpact {
        action: Request,
        unit: String,
        impact: Result<crate::ServiceImpact, String>,
    },
    EjectResult {
        disk_id: String,
        result: Result<(), ErrorEjectFailed>,
    },
    SmartData {
        disk_id: String,
        data: Option<SmartData>,
    },
    About(About),
    HardwareAccess {
        /// None is an unsolicited sampling/status notification, not an acknowledgement.
        id: Option<u64>,
        status: crate::HardwareStatus,
        result: Result<(), String>,
    },
    Spd {
        id: u64,
        epoch: u64,
        privileged: bool,
        result: Result<Vec<crate::SpdEeprom>, String>,
    },
    /// The gatherer hit an unrecoverable error; the application should show it and exit.
    Fatal(String),
}

struct Outbox {
    readings: Arc<crate::LatestSlot<Readings>>,
    events: SyncSender<Event>,
    waker: Waker,
}

impl Outbox {
    fn publish(&self, readings: Readings) {
        let before = profile::enabled().then(|| self.readings.dropped());
        self.readings.publish(readings);
        profile::count(Counter::Published);
        if before.is_some_and(|before| self.readings.dropped() > before) {
            profile::count(Counter::Overwritten);
        }
        (self.waker)();
    }

    /// Preserves the event and whether delivery failed because the receiver is full or gone.
    #[allow(clippy::result_large_err)]
    fn send(&self, event: Event) -> Result<(), TrySendError<Event>> {
        let result = self.events.try_send(event);
        if let Err(TrySendError::Full(event)) = &result {
            if profile::enabled() {
                profile::count(Counter::EventFull);
            } else if matches!(event, Event::About(_)) {
                // Live About delivery owns retries; this is not a dropped response.
                g_debug!("TaskManager::Gatherer", "UI About event channel is full");
            } else {
                g_warning!(
                    "TaskManager::Gatherer",
                    "UI is not draining events, dropping {:?}",
                    std::mem::discriminant(event)
                );
            }
        }
        (self.waker)();
        result
    }
}

const ABOUT_RETRY: Duration = Duration::from_millis(100);

// There is one retained response per gatherer, so keep it inline rather than allocating a box
// solely to shrink this single state value.
#[allow(clippy::large_enum_variant)]
#[derive(Default)]
enum AboutDelivery {
    #[default]
    Idle,
    Polling {
        next: Instant,
    },
    Ready {
        about: About,
        next: Instant,
    },
}

impl AboutDelivery {
    fn request(&mut self, now: Instant) {
        if matches!(self, Self::Idle) {
            *self = Self::Polling { next: now };
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Idle => None,
            Self::Polling { next } | Self::Ready { next, .. } => Some(*next),
        }
    }

    /// At most one fetch and one delivery. A completed response is never fetched again while
    /// delivery is blocked, and each retry delay starts after the attempt finishes.
    fn service(
        &mut self,
        outbox: &Outbox,
        mut fetch: impl FnMut() -> Option<About>,
        mut now: impl FnMut() -> Instant,
    ) -> bool {
        let Some(next) = self.deadline() else {
            return true;
        };
        if now() < next {
            return true;
        }

        let about = match std::mem::take(self) {
            Self::Polling { .. } => {
                let _profile = Span::new(Phase::Action);
                match fetch() {
                    Some(about) if about.ready != Some(false) => about,
                    _ => {
                        *self = Self::Polling {
                            next: now() + ABOUT_RETRY,
                        };
                        return true;
                    }
                }
            }
            Self::Ready { about, .. } => about,
            Self::Idle => unreachable!("idle About delivery has no deadline"),
        };

        match outbox.send(Event::About(about)) {
            Ok(()) => true,
            Err(TrySendError::Full(Event::About(about))) => {
                *self = Self::Ready {
                    about,
                    next: now() + ABOUT_RETRY,
                };
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(_)) => unreachable!("only an About event was sent"),
        }
    }
}

pub struct MagpieClient {
    speed: Arc<AtomicU64>,
    reduced_activity: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,

    requests: SyncSender<Request>,
    events: Receiver<Event>,
    readings: Arc<crate::LatestSlot<Readings>>,
    hardware: crate::hardware_worker::Handle,
    swap_in: crate::swap_in::Handle,
}

impl Drop for MagpieClient {
    fn drop(&mut self) {
        self.running.store(false, atomic::Ordering::Release);
        // Wake a sleeping gatherer without waiting for the next sample.
        // A full queue is already a wake-up.
        let _ = self.requests.try_send(Request::RefreshNow);

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl MagpieClient {
    /// Starts the Magpie daemon and the gatherer thread.
    pub fn new(waker: Waker) -> Self {
        Self::spawn(waker, !crate::is_flatpak(), gather_from_magpie)
    }

    /// Generates the demo on demand, without retaining a full cycle of process trees.
    pub fn from_synthetic(processes: usize, waker: Waker) -> Self {
        Self::spawn(waker, false, move |ctx| {
            replay(ctx, synthetic_replay(processes))
        })
    }

    /// Replays recorded readings instead of talking to Magpie; useful for tests and benchmarks.
    pub fn from_fixtures(
        readings: Vec<Readings>,
        icons: HashMap<String, Icon>,
        waker: Waker,
    ) -> Self {
        Self::spawn(waker, false, move |ctx| {
            replay_fixtures(ctx, readings, icons)
        })
    }

    fn spawn(
        waker: Waker,
        host_available: bool,
        body: impl FnOnce(ThreadCtx) + Send + 'static,
    ) -> Self {
        let speed = Arc::new(AtomicU64::new(
            (BASE_INTERVAL / INTERVAL_STEP).round() as u64
        ));
        let reduced_activity = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(true));
        let readings = Arc::new(crate::LatestSlot::new());

        let (req_tx, req_rx) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (ev_tx, ev_rx) = mpsc::sync_channel(EVENT_CAPACITY);
        let hardware = crate::hardware_worker::Handle::spawn(
            host_available,
            running.clone(),
            speed.clone(),
            ev_tx.clone(),
            waker.clone(),
        );

        {
            let ev_tx = ev_tx.clone();
            let waker = waker.clone();
            crate::set_fatal_hook(Box::new(move |message| {
                let _ = ev_tx.try_send(Event::Fatal(message));
                waker();
            }));
        }

        let swap_in = crate::swap_in::Handle::new(host_available, waker.clone());
        let ctx = ThreadCtx {
            requests: req_rx,
            outbox: Outbox {
                readings: readings.clone(),
                events: ev_tx,
                waker,
            },
            running: running.clone(),
            speed: speed.clone(),
            reduced_activity: reduced_activity.clone(),
            hardware_control: hardware.control.clone(),
            hardware_samples: hardware.samples.clone(),
        };

        let thread = std::thread::Builder::new()
            .name("mc-gatherer".into())
            .spawn(move || body(ctx))
            .expect("Failed to spawn the gatherer thread");

        Self {
            speed,
            reduced_activity,
            running,
            thread: Some(thread),
            requests: req_tx,
            events: ev_rx,
            readings,
            hardware,
            swap_in,
        }
    }

    /// Refresh interval in multiples of [`INTERVAL_STEP`].
    pub fn set_update_speed(&self, speed: u64) {
        self.speed.store(speed.max(1), atomic::Ordering::Release);
    }

    /// Omit process, application and service scans while hidden, but continue
    /// sampling hardware and network counters at the configured cadence: the
    /// performance graphs represent elapsed time, not just visible frames.
    pub fn set_reduced_activity(&self, reduced: bool) {
        self.reduced_activity
            .store(reduced, atomic::Ordering::Release);
    }

    /// Queues a request without blocking. Returns `false` if it had to be dropped.
    pub fn send(&self, request: Request) -> bool {
        use crate::HardwareOperation as Op;
        match request {
            Request::ReadSpd { id } => return self.hardware.submit(id, Op::Spd),
            Request::InstallHardwareService { id } => return self.hardware.submit(id, Op::Install),
            Request::SetHardwareAccess {
                id,
                enabled,
                interactive,
            } => {
                return self.hardware.submit(
                    id,
                    if enabled {
                        Op::Enable { interactive }
                    } else {
                        Op::Disable
                    },
                )
            }
            Request::CancelHardware { id } => return self.hardware.cancel(id),
            Request::SwapIn(targets) => return self.swap_in.load(targets),
            Request::CancelSwapIn => return self.swap_in.cancel(),
            Request::ReleaseGpuPool => return self.swap_in.release_gpu_pool(),
            Request::ReadGpuMemoryOwners => return self.swap_in.read_owners(),
            _ => {}
        }
        match self.requests.try_send(request) {
            Ok(()) => true,
            Err(TrySendError::Full(request)) => {
                if profile::enabled() {
                    profile::count(Counter::RequestFull);
                } else {
                    g_critical!(
                        "TaskManager::SysInfo",
                        "Gatherer request queue is full, dropping {request:?}"
                    );
                }
                false
            }
            Err(TrySendError::Disconnected(request)) => {
                g_critical!(
                    "TaskManager::SysInfo",
                    "Gatherer is gone, dropping {request:?}"
                );
                false
            }
        }
    }

    /// Most recent snapshot published since the last call.
    pub fn take_readings(&self) -> Option<Readings> {
        self.readings.take()
    }

    pub fn try_event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Latest progress or result of [`Request::SwapIn`] since the last call.
    pub fn take_swap_in(&self) -> Option<crate::SwapInStatus> {
        self.swap_in.take_status()
    }

    pub fn take_gpu_memory_owners(&self) -> Option<crate::GpuMemoryOwners> {
        self.swap_in.take_owners()
    }

    /// Nonblocking invalidation even when critical events are waiting behind UI backpressure.
    pub fn hardware_epoch(&self) -> u64 {
        self.hardware.control.epoch.load(atomic::Ordering::Acquire)
    }

    /// `(published, overwritten before being consumed)` snapshot counters.
    pub fn readings_stats(&self) -> (u64, u64) {
        (self.readings.published(), self.readings.dropped())
    }
}

struct ThreadCtx {
    requests: Receiver<Request>,
    outbox: Outbox,
    running: Arc<AtomicBool>,
    speed: Arc<AtomicU64>,
    reduced_activity: Arc<AtomicBool>,
    hardware_control: Arc<crate::hardware_access::Control>,
    hardware_samples: Arc<crate::LatestSlot<crate::hardware_worker::Sample>>,
}

impl ThreadCtx {
    fn running(&self) -> bool {
        self.running.load(atomic::Ordering::Acquire)
    }

    fn interval(&self) -> Duration {
        Duration::from_millis(
            ((self.speed.load(atomic::Ordering::Relaxed) as f64 * INTERVAL_STEP) * 1000.) as u64,
        )
    }

    /// Services requests until `deadline` (or [`Request::RefreshNow`]), in slices so `running`
    /// is checked regularly.
    fn serve_until(&self, deadline: Instant, mut handle: impl FnMut(Request)) -> bool {
        const SLICE: Duration = Duration::from_millis(100);

        loop {
            if !self.running() {
                return false;
            }

            let now = Instant::now();
            if now >= deadline {
                return true;
            }

            match self.requests.recv_timeout((deadline - now).min(SLICE)) {
                Ok(Request::RefreshNow) => return true,
                Ok(request) => handle(request),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    /// Live-only wait: About retries stay inside this wait, independent of the metrics cadence.
    /// The private fetch/clock closures allow testing this loop without starting the daemon.
    fn serve_magpie_until(
        &self,
        deadline: Instant,
        about: &mut AboutDelivery,
        mut fetch_about: impl FnMut() -> Option<About>,
        mut handle: impl FnMut(Request),
        mut now: impl FnMut() -> Instant,
    ) -> bool {
        const SLICE: Duration = Duration::from_millis(100);

        loop {
            if !self.running() {
                return false;
            }
            // Service admitted About work even if the metrics deadline has already expired.
            if !about.service(&self.outbox, &mut fetch_about, &mut now) || !self.running() {
                return false;
            }

            let current = now();
            // Never stop advancing graph history just because the window
            // is hidden. Reduced activity changes the work in a sample, not
            // its timing or the counter baselines.
            if current >= deadline {
                return true;
            }
            let wake_at = about.deadline().map_or(deadline, |next| next.min(deadline));
            let timeout = wake_at.saturating_duration_since(current).min(SLICE);
            match self.requests.recv_timeout(timeout) {
                Ok(Request::RefreshNow) => return true,
                Ok(Request::AboutSystem) => about.request(now()),
                Ok(request) => handle(request),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}

fn handle_request(magpie: &Client, outbox: &Outbox, request: Request) {
    let _profile = Span::new(Phase::Action);
    match request {
        // Handled by the live wait loop.
        Request::RefreshNow | Request::AboutSystem => {}
        Request::TerminateProcesses(pids) => magpie.terminate_processes(pids),
        Request::KillProcesses(pids) => magpie.kill_processes(pids),
        Request::StartService(id) => magpie.start_service(id),
        Request::StopService(id) => magpie.stop_service(id),
        Request::RestartService(id) => magpie.restart_service(id),
        Request::ServiceImpact { action, unit, user } => {
            let impact = crate::ServiceImpact::read(&unit, user);
            let _ = outbox.send(Event::ServiceImpact {
                action: *action,
                unit,
                impact,
            });
        }
        Request::EnableService(id) => magpie.enable_service(id),
        Request::DisableService(id) => magpie.disable_service(id),
        Request::ServiceLogs(service_id, pid) => {
            let logs = magpie.service_logs(service_id, pid);
            let _ = outbox.send(Event::ServiceLogs { service_id, logs });
        }
        Request::EjectDisk(disk_id) => {
            let result = magpie.eject_disk(disk_id.clone());
            let _ = outbox.send(Event::EjectResult { disk_id, result });
        }
        Request::SmartData(disk_id) => {
            let data = magpie.smart_data(disk_id.clone());
            let _ = outbox.send(Event::SmartData { disk_id, data });
        }
        Request::SetHardwareAccess { .. }
        | Request::InstallHardwareService { .. }
        | Request::ReadSpd { .. }
        | Request::SwapIn(_)
        | Request::CancelSwapIn
        | Request::ReadGpuMemoryOwners
        | Request::ReleaseGpuPool
        | Request::CancelHardware { .. } => {}
    }
}

macro_rules! timed {
    ($what: literal, $phase: ident, $e: expr) => {{
        let _profile = Span::new(Phase::$phase);
        let timer = Instant::now();
        let result = $e;
        g_debug!(
            "TaskManager::Perf",
            concat!($what, " load took: {:?}"),
            timer.elapsed()
        );
        result
    }};
}

fn gather_from_magpie(ctx: ThreadCtx) {
    let startup = Span::new(Phase::GatherStartup);
    let magpie = Client::new();
    magpie.start();

    // Memory devices do not change while running, read them only once
    let mem_devices = magpie.memory_devices();
    let mut known_icons = HashSet::<String>::new();
    let mut users = crate::users::UserResolver::default();
    let cgroups = crate::cgroups::CgroupReader::default();
    let mut sockets = crate::sockets::SocketTraffic::default();
    let mut hardware_sample: Option<crate::hardware_worker::Sample> = None;
    let mut trimmer = crate::footprint::Trimmer::new();
    let ready_at = Instant::now();
    let mut startup_refresh = 0;
    let mut about = AboutDelivery::default();
    drop(startup);

    while ctx.running() {
        trimmer.tick();
        let cycle_start = Instant::now();
        let mut cycle = Span::new(Phase::GatherCycle);
        let reduced = ctx.reduced_activity.load(atomic::Ordering::Acquire);

        let mut readings = Readings::new();
        readings.mem_devices = mem_devices.clone();
        readings.includes_app_data = !reduced;
        readings.host = crate::host::Host::local();
        // Sets Client's processor-count normalization before reading process percentages.
        readings.cpu = timed!("CPU info", Cpu, magpie.cpu());

        if !reduced {
            readings.running_processes = timed!("Process", Processes, magpie.processes());
            if crate::is_flatpak() {
                // These collectors access sandbox-local /proc and cannot match host PIDs safely.
                readings.network_unavailable = true;
            } else {
                readings.process_users = timed!(
                    "Process users",
                    Users,
                    users.resolve(&readings.running_processes)
                );
                // Per-process network traffic from TCP socket counters, no privileges needed
                readings.network_unavailable = !timed!(
                    "Socket traffic",
                    Sockets,
                    sockets.sample(&mut readings.running_processes)
                );
            }
            readings.running_apps = timed!("Running apps", Apps, magpie.apps());
            if !crate::is_flatpak() {
                // After the apps: their scopes exist by now
                readings.process_cgroups = timed!(
                    "Process cgroups",
                    Cgroups,
                    cgroups.read(&readings.running_processes)
                );
            }
            readings.outside_memory = Some(OutsideMemory::read());
        }

        let disks = timed!("Disks info", Disks, magpie.disks_snapshot());
        readings.inventories_pending = disks.ready == Some(false);
        readings.disks_info = disks.disks;
        readings.smart_data = disks.smart_data;
        let gpus = timed!("GPU info", Gpus, magpie.gpus_snapshot());
        readings.inventories_pending |= gpus.ready == Some(false);
        readings.gpus = gpus.gpus;
        readings.mem_info = timed!("Memory info", Memory, magpie.memory());
        if let Some(sample) = ctx.hardware_samples.take() {
            hardware_sample = Some(sample);
        }
        readings.hardware_epoch = ctx.hardware_control.epoch.load(atomic::Ordering::Acquire);
        if ctx
            .hardware_control
            .sampling
            .load(atomic::Ordering::Acquire)
        {
            if let Some(sample) = &hardware_sample {
                if sample.epoch == readings.hardware_epoch
                    && sample.at.elapsed() <= ctx.interval() * 3
                {
                    readings.hardware.clone_from(&sample.data);
                }
            }
        }
        readings.network_connections = timed!(
            "Network devices info",
            Network,
            magpie.network_connections()
        );
        match timed!("Fans info", Fans, magpie.fans_snapshot()) {
            Some(cooling) => {
                readings.inventories_pending |= cooling.ready == Some(false);
                readings.fans = cooling.fans;
                readings.temperatures = cooling.temperatures;
                apply_apple_temperatures(&mut readings, cooling.sample_age_ms, ctx.interval() * 3);
            }
            // A failed request keeps the inventory, but its values are no longer current
            None => mark_cooling_unknown(&mut readings),
        }
        readings.batteries = timed!("Batteries info", Batteries, magpie.batteries_info());

        if !reduced {
            readings.user_services = timed!("User services", UserServices, magpie.user_services());
            readings.system_services =
                timed!("System services", SystemServices, magpie.system_services());

            let _profile = Span::new(Phase::GatherIcons);
            let missing = readings
                .running_apps
                .keys()
                .filter(|id| !known_icons.contains(*id))
                .cloned()
                .collect::<Vec<_>>();

            if !missing.is_empty() {
                let icons = magpie.app_icons(missing.clone());
                // Early app matching can finish before its icon batch. Remember only returned
                // entries so a later snapshot retries icons still being resolved.
                known_icons.extend(icons.keys().cloned());

                if !icons.is_empty() {
                    if let Err(
                        TrySendError::Full(Event::IconsReady(icons))
                        | TrySendError::Disconnected(Event::IconsReady(icons)),
                    ) = ctx.outbox.send(Event::IconsReady(icons))
                    {
                        // Ask again during the next cycle
                        for id in icons.keys() {
                            known_icons.remove(id);
                        }
                    }
                }
            }
        }

        let sort = Span::new(Phase::DiskSort);
        readings
            .disks_info
            .sort_unstable_by(|d1, d2| d1.id.cmp(&d2.id));
        drop(sort);

        if !ctx.running() {
            break;
        }

        cycle.items(readings.running_processes.len());
        if ready_at.elapsed() < Duration::from_secs(1) {
            g_debug!("TaskManager::Startup", "sample processes={} apps={} cpu_threads={} memory_bytes={} disks={} gpus={} pending={}",
                readings.running_processes.len(), readings.running_apps.len(),
                readings.cpu.core_usage_percent.len(), readings.mem_info.mem_total,
                readings.disks_info.len(), readings.gpus.len(), readings.inventories_pending);
        }
        ctx.outbox.publish(readings);
        drop(cycle);

        g_debug!(
            "TaskManager::Perf",
            "Read cycle took {:?}",
            cycle_start.elapsed()
        );

        let deadline = startup_deadline(ready_at, &mut startup_refresh)
            .unwrap_or_else(|| cycle_start + ctx.interval());
        if Instant::now() > deadline {
            profile::count(Counter::Overrun);
        }
        if !ctx.serve_magpie_until(
            deadline,
            &mut about,
            || magpie.try_about(),
            |request| handle_request(&magpie, &ctx.outbox, request),
            Instant::now,
        ) {
            break;
        }
    }
}

/// Apple Silicon exposes cluster and GPU sensors on the SMC, not on the
/// cpufreq/DRM devices. The cooling snapshot is asynchronous; use a recent
/// observation (same freshness bound as hardware samples), never a stale or
/// unversioned cache. Native device readings take priority.
fn apply_apple_temperatures(
    readings: &mut Readings,
    sample_age_ms: Option<u64>,
    max_age: Duration,
) {
    readings.cpu_temperature_sensor = None;
    readings.gpu_temperature_sensors.clear();
    if sample_age_ms.is_none_or(|age| Duration::from_millis(age) > max_age) {
        return;
    }
    let mut cpu = None;
    let mut gpu = None;
    for (position, sensor) in readings.temperatures.iter().enumerate() {
        if sensor.chip.as_ref().and_then(|chip| chip.name.as_deref()) != Some("macsmc_hwmon") {
            continue;
        }
        let (Some(label), Some(value)) = (&sensor.label, sensor.input_millicelsius) else {
            continue;
        };
        let Some((group, index)) = label.rsplit_once(' ') else {
            continue;
        };
        if index.parse::<u32>().is_err() {
            continue;
        }
        let hottest = match group {
            "CPU E-cluster Temperature" | "CPU P-cluster Temperature" => &mut cpu,
            "GPU Temperature" => &mut gpu,
            _ => continue,
        };
        // Keep the first channel on ties, before rounding to whole degrees.
        if hottest.is_none_or(|(previous, _)| value > previous) {
            *hottest = Some((value, position));
        }
    }
    let celsius = |value: i32| value as f32 / 1000.;
    if let (None, Some((value, position))) = (readings.cpu.temperature_celsius, cpu) {
        readings.cpu.temperature_celsius = Some(celsius(value));
        readings.cpu_temperature_sensor = Some(position);
    }
    if let Some((value, position)) = gpu {
        for device in readings.gpus.values_mut() {
            let driver = device.telemetry.as_ref().and_then(|t| t.driver.as_ref());
            if device.temperature_c.is_none()
                && matches!(
                    driver.and_then(|d| d.kernel_driver.as_deref()),
                    Some("drm_aurora" | "aurora" | "asahi")
                )
            {
                device.temperature_c = Some(celsius(value));
                readings
                    .gpu_temperature_sensors
                    .insert(device.id.clone(), position);
            }
        }
    }
}

/// Three bounded startup follow-ups fill independently collected device/icon caches and collect
/// short-interval counter deltas. There is no startup polling after the half-second warmup.
fn mark_cooling_unknown(readings: &mut Readings) {
    for fan in &mut readings.fans {
        fan.rpm = 0;
        fan.rpm_valid = Some(false);
        fan.pwm_percent = None;
    }
    for sensor in &mut readings.temperatures {
        sensor.input_millicelsius = None;
    }
}

fn startup_deadline(ready_at: Instant, next: &mut usize) -> Option<Instant> {
    let offset = [100, 250, 500].get(*next)?;
    *next += 1;
    Some(ready_at + Duration::from_millis(*offset))
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    #[test]
    fn warmup_is_bounded_and_does_not_replace_normal_refresh_interval() {
        let start = Instant::now();
        let mut next = 0;
        for offset in [100, 250, 500] {
            assert_eq!(
                startup_deadline(start, &mut next),
                Some(start + Duration::from_millis(offset))
            );
        }
        for _ in 0..10 {
            assert_eq!(startup_deadline(start, &mut next), None);
        }
    }
}

#[cfg(test)]
mod about_delivery_tests {
    use super::*;
    use std::cell::Cell;

    const WATCHDOG: Duration = Duration::from_secs(3);

    fn outbox(capacity: usize, waker: Waker) -> (Outbox, Receiver<Event>) {
        let (events, receiver) = mpsc::sync_channel(capacity);
        (
            Outbox {
                readings: Arc::new(crate::LatestSlot::new()),
                events,
                waker,
            },
            receiver,
        )
    }

    fn context() -> (ThreadCtx, SyncSender<Request>, Receiver<Event>) {
        let running = Arc::new(AtomicBool::new(true));
        let (requests, receiver) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (outbox, events) = outbox(EVENT_CAPACITY, Arc::new(|| {}));
        (
            ThreadCtx {
                requests: receiver,
                outbox,
                running: running.clone(),
                speed: Arc::new(AtomicU64::new(200)),
                reduced_activity: Arc::new(AtomicBool::new(false)),
                hardware_control: Arc::new(crate::hardware_access::Control::new(running)),
                hardware_samples: Arc::new(crate::LatestSlot::new()),
            },
            requests,
            events,
        )
    }

    #[test]
    fn pending_and_error_retry_from_fetch_completion_without_postponement() {
        let (outbox, events) = outbox(1, Arc::new(|| {}));
        let start = Instant::now();
        let current = Cell::new(start);
        let mut about = AboutDelivery::default();
        assert_eq!(about.deadline(), None);
        about.request(start);

        for ready in [Some(false), None] {
            let completed_at = current.get() + Duration::from_secs(2);
            assert!(about.service(
                &outbox,
                || {
                    current.set(completed_at);
                    ready.map(|ready| About {
                        ready: Some(ready),
                        ..Default::default()
                    })
                },
                || current.get(),
            ));
            let next = completed_at + ABOUT_RETRY;
            assert_eq!(about.deadline(), Some(next));
            assert!(events.try_recv().is_err());

            about.request(completed_at + Duration::from_millis(50));
            assert_eq!(about.deadline(), Some(next));
            current.set(next - Duration::from_nanos(1));
            assert!(about.service(&outbox, || panic!("not due"), || current.get()));
            current.set(next);
        }

        // A successful legacy response is complete, not an error-shaped default.
        assert!(about.service(&outbox, || Some(About::default()), || current.get()));
        let Event::About(delivered) = events.try_recv().unwrap() else {
            panic!("expected About");
        };
        assert_eq!(delivered, About::default());
        assert_eq!(about.deadline(), None);
        assert!(about.service(
            &outbox,
            || panic!("completed discovery has no timer"),
            || start + Duration::from_secs(60),
        ));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn bounded_backpressure_retains_the_exact_response_and_only_retries_delivery() {
        let start = Instant::now();
        let elapsed_ms = Arc::new(AtomicU64::new(0));
        let waker_time = elapsed_ms.clone();
        let (outbox, events) = outbox(
            1,
            Arc::new(move || {
                // Delivery completion, including the waker, happens after the fetch finishes.
                waker_time.fetch_add(40, atomic::Ordering::Relaxed);
            }),
        );
        outbox
            .events
            .try_send(Event::IconsReady(HashMap::new()))
            .unwrap();
        let mut completed = About {
            ready: Some(true),
            ..Default::default()
        };
        completed.os_info.name = Some("retained response allocation".into());
        let expected = completed.clone();
        let name_pointer = completed.os_info.name.as_ref().unwrap().as_ptr();
        let mut fetched = Some(completed);
        let now = || start + Duration::from_millis(elapsed_ms.load(atomic::Ordering::Relaxed));
        let mut about = AboutDelivery::default();
        about.request(start);
        assert!(about.service(
            &outbox,
            || {
                elapsed_ms.store(500, atomic::Ordering::Relaxed);
                fetched.take()
            },
            now,
        ));
        let AboutDelivery::Ready {
            about: retained, ..
        } = &about
        else {
            panic!("full channel must retain completed About");
        };
        assert_eq!(retained, &expected);
        assert_eq!(
            retained.os_info.name.as_ref().unwrap().as_ptr(),
            name_pointer
        );
        assert_eq!(about.deadline(), Some(start + Duration::from_millis(640)));
        about.request(start + Duration::from_millis(600));
        assert_eq!(about.deadline(), Some(start + Duration::from_millis(640)));

        elapsed_ms.store(639, atomic::Ordering::Relaxed);
        assert!(about.service(&outbox, || panic!("must not refetch"), now));
        elapsed_ms.store(640, atomic::Ordering::Relaxed);
        assert!(about.service(&outbox, || panic!("must not refetch"), now));
        assert_eq!(about.deadline(), Some(start + Duration::from_millis(780)));

        assert!(matches!(events.try_recv(), Ok(Event::IconsReady(_))));
        elapsed_ms.store(780, atomic::Ordering::Relaxed);
        assert!(about.service(&outbox, || panic!("must not refetch"), now));
        let Event::About(delivered) = events.try_recv().unwrap() else {
            panic!("expected retained About");
        };
        assert_eq!(delivered, expected);
        assert_eq!(
            delivered.os_info.name.as_ref().unwrap().as_ptr(),
            name_pointer
        );
        assert_eq!(elapsed_ms.load(atomic::Ordering::Relaxed), 820);
        assert_eq!(about.deadline(), None);
    }

    #[test]
    fn disconnected_delivery_stops_without_refetching() {
        let (outbox, events) = outbox(1, Arc::new(|| {}));
        outbox
            .events
            .try_send(Event::IconsReady(HashMap::new()))
            .unwrap();
        let start = Instant::now();
        let mut about = AboutDelivery::default();
        about.request(start);
        assert!(about.service(&outbox, || Some(About::default()), || start));
        drop(events);
        assert!(!about.service(
            &outbox,
            || panic!("must not refetch"),
            || start + ABOUT_RETRY,
        ));
        assert_eq!(about.deadline(), None);
    }

    #[test]
    fn live_about_retries_stay_in_the_same_long_metrics_wait() {
        let (ctx, requests, events) = context();
        ctx.outbox.publish(Readings::new());
        let readings = ctx.outbox.readings.clone();
        let (waiting, waiting_rx) = mpsc::sync_channel(1);
        let (attempts, attempts_rx) = mpsc::sync_channel(3);
        let (actions, actions_rx) = mpsc::sync_channel(1);
        let (returned, returned_rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let mut about = AboutDelivery::default();
            let mut fetches = 0;
            let mut first_clock = true;
            let result = ctx.serve_magpie_until(
                Instant::now() + Duration::from_secs(10),
                &mut about,
                || {
                    fetches += 1;
                    attempts.try_send(fetches).unwrap();
                    match fetches {
                        1 => Some(About {
                            ready: Some(false),
                            ..Default::default()
                        }),
                        2 => None,
                        3 => Some(About {
                            ready: Some(true),
                            ..Default::default()
                        }),
                        _ => panic!("completed About must not be polled"),
                    }
                },
                |request| {
                    assert_eq!(request, Request::SmartData("probe".into()));
                    actions.try_send(()).unwrap();
                },
                || {
                    if first_clock {
                        first_clock = false;
                        waiting.try_send(()).unwrap();
                    }
                    Instant::now()
                },
            );
            returned.send((result, fetches, about.deadline())).unwrap();
        });

        waiting_rx.recv_timeout(WATCHDOG).unwrap();
        requests.send(Request::AboutSystem).unwrap();
        for attempt in 1..=3 {
            assert_eq!(attempts_rx.recv_timeout(WATCHDOG).unwrap(), attempt);
            assert!(matches!(
                returned_rx.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
        }
        assert!(matches!(
            events.recv_timeout(WATCHDOG),
            Ok(Event::About(About {
                ready: Some(true),
                ..
            }))
        ));
        assert_eq!(
            readings.published(),
            1,
            "About timers must not publish metrics"
        );
        requests.send(Request::SmartData("probe".into())).unwrap();
        actions_rx.recv_timeout(WATCHDOG).unwrap();
        requests.send(Request::RefreshNow).unwrap();
        assert_eq!(returned_rx.recv_timeout(WATCHDOG).unwrap(), (true, 3, None));
        thread.join().unwrap();
        assert_eq!(readings.published(), 1);
    }

    #[test]
    fn hidden_live_wait_handles_actions_then_preserves_metrics_deadline() {
        let (ctx, requests, _events) = context();
        ctx.reduced_activity.store(true, atomic::Ordering::Release);
        requests
            .try_send(Request::SmartData("probe".into()))
            .unwrap();
        // Queue a sentinel to make the failing implementation return rather
        // than wait indefinitely after ignoring the metrics deadline.
        requests.try_send(Request::RefreshNow).unwrap();
        let handled = Cell::new(false);
        let start = Instant::now();
        let deadline = start + Duration::from_millis(100);
        assert!(ctx.serve_magpie_until(
            deadline,
            &mut AboutDelivery::default(),
            || panic!("no About request"),
            |request| {
                assert_eq!(request, Request::SmartData("probe".into()));
                handled.set(true);
            },
            || if handled.get() { deadline } else { start },
        ));
        assert!(handled.get());
        assert_eq!(ctx.requests.try_recv().unwrap(), Request::RefreshNow);
    }

    #[test]
    fn live_wait_observes_stop_without_waiting_for_metrics() {
        let (ctx, _requests, _events) = context();
        let running = ctx.running.clone();
        let (waiting, waiting_rx) = mpsc::sync_channel(1);
        let (returned, returned_rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let mut first_clock = true;
            let result = ctx.serve_magpie_until(
                Instant::now() + Duration::from_secs(10),
                &mut AboutDelivery::default(),
                || panic!("no About request"),
                |_| panic!("no action request"),
                || {
                    if first_clock {
                        first_clock = false;
                        waiting.try_send(()).unwrap();
                    }
                    Instant::now()
                },
            );
            returned.send(result).unwrap();
        });
        waiting_rx.recv_timeout(WATCHDOG).unwrap();
        running.store(false, atomic::Ordering::Release);
        assert!(!returned_rx.recv_timeout(WATCHDOG).unwrap());
        thread.join().unwrap();
    }

    #[test]
    fn expired_metrics_deadline_still_services_due_about_once_and_rechecks_stop() {
        let (ctx, _requests, events) = context();
        let start = Instant::now();
        let mut about = AboutDelivery::default();
        about.request(start);
        let mut fetches = 0;
        assert!(ctx.serve_magpie_until(
            start,
            &mut about,
            || {
                fetches += 1;
                Some(About {
                    ready: Some(false),
                    ..Default::default()
                })
            },
            |_| panic!("expired metrics deadline must not receive actions"),
            || start,
        ));
        assert_eq!(fetches, 1);
        assert_eq!(about.deadline(), Some(start + ABOUT_RETRY));
        assert!(events.try_recv().is_err());
        assert_eq!(ctx.outbox.readings.published(), 0);

        assert!(!ctx.serve_magpie_until(
            start,
            &mut about,
            || {
                ctx.running.store(false, atomic::Ordering::Release);
                None
            },
            |_| panic!("stopped wait must not receive actions"),
            || start + ABOUT_RETRY,
        ));
    }
}

fn synthetic_replay(processes: usize) -> impl Iterator<Item = Readings> {
    (0..60)
        .cycle()
        .map(move |step| crate::synthetic_readings(step, processes))
}

fn replay_fixtures(ctx: ThreadCtx, readings: Vec<Readings>, icons: HashMap<String, Icon>) {
    if !icons.is_empty() {
        let _ = ctx.outbox.send(Event::IconsReady(icons));
    }

    if readings.is_empty() {
        g_warning!("TaskManager::Gatherer", "Fixture contains no readings");
        return;
    }

    replay(ctx, readings.iter().cycle().cloned());
}

fn replay(ctx: ThreadCtx, mut snapshots: impl Iterator<Item = Readings>) {
    while ctx.running() {
        let cycle_start = Instant::now();
        let reduced = ctx.reduced_activity.load(atomic::Ordering::Acquire);

        let Some(mut snapshot) = snapshots.next() else {
            break;
        };
        if reduced {
            snapshot.running_processes.clear();
            snapshot.running_apps.clear();
            snapshot.user_services.clear();
            snapshot.system_services.clear();
            snapshot.includes_app_data = false;
        }
        ctx.outbox.publish(snapshot);

        let deadline = cycle_start + ctx.interval();
        let outbox = &ctx.outbox;
        if !ctx.serve_until(deadline, |request| {
            g_debug!(
                "TaskManager::Gatherer",
                "Fixture source ignoring {request:?}"
            );
            let _ = match request {
                Request::ServiceLogs(service_id, _) => outbox.send(Event::ServiceLogs {
                    service_id,
                    logs: String::new(),
                }),
                Request::EjectDisk(disk_id) => outbox.send(Event::EjectResult {
                    disk_id,
                    result: Ok(()),
                }),
                Request::SmartData(disk_id) => outbox.send(Event::SmartData {
                    disk_id,
                    data: None,
                }),
                Request::AboutSystem => outbox.send(Event::About(About::default())),
                // Hardware admission/completion is independent of gatherer request queues.
                Request::ReadSpd { .. }
                | Request::SetHardwareAccess { .. }
                | Request::InstallHardwareService { .. }
                | Request::CancelHardware { .. } => Ok(()),
                _ => Ok(()),
            };
        }) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_memory_sources_are_parsed() {
        let meminfo = "Percpu: 1 kB\nGPUActive:      10942864 kB\nGPUReclaim: 5 kB\n";
        assert_eq!(meminfo_bytes(meminfo, "GPUActive:"), Some(10942864 * 1024));
        assert_eq!(meminfo_bytes(meminfo, "GPUReclaim:"), Some(5 * 1024));
        assert_eq!(meminfo_bytes("Percpu: 1 kB\n", "GPUActive:"), None);
        assert_eq!(
            zram_memory("3139248128 1045030582 1071460352        0 1463644160 8553 1 2 3\n"),
            Some(1071460352)
        );
        assert_eq!(zram_memory(""), None);
    }

    #[test]
    fn ordinary_snapshots_and_refresh_continue_during_held_authorization() {
        let speed = Arc::new(AtomicU64::new(1));
        let reduced_activity = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(true));
        let readings = Arc::new(crate::LatestSlot::new());
        let (requests, receiver) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (events, event_receiver) = mpsc::sync_channel(EVENT_CAPACITY);
        let hardware = crate::hardware_worker::Handle::pending_authorization_for_test(
            running.clone(),
            speed.clone(),
            events.clone(),
            Arc::new(|| {}),
        );
        let ctx = ThreadCtx {
            requests: receiver,
            outbox: Outbox {
                readings: readings.clone(),
                events,
                waker: Arc::new(|| {}),
            },
            running: running.clone(),
            speed: speed.clone(),
            reduced_activity: reduced_activity.clone(),
            hardware_control: hardware.control.clone(),
            hardware_samples: hardware.samples.clone(),
        };
        let thread = std::thread::spawn(move || {
            replay_fixtures(ctx, crate::synthetic_series(2, 1), HashMap::new())
        });
        let swap_in = crate::swap_in::Handle::new(false, Arc::new(|| {}));
        let client = MagpieClient {
            speed,
            reduced_activity,
            running,
            thread: Some(thread),
            requests,
            events: event_receiver,
            readings,
            hardware,
            swap_in,
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while client.readings_stats().0 < 2 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            client
                .hardware
                .control
                .active
                .load(atomic::Ordering::Acquire),
            1
        );
        let before = client.readings_stats().0;
        assert!(client.send(Request::RefreshNow));
        while client.readings_stats().0 == before {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(client.send(Request::CancelHardware { id: 1 }));
        loop {
            if let Some(Event::HardwareAccess {
                id: Some(1),
                result: Err(_),
                ..
            }) = client.try_event()
            {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = Instant::now();
        drop(client);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
    use std::sync::atomic::AtomicUsize;

    fn counting_waker() -> (Waker, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        (
            Arc::new(move || {
                c.fetch_add(1, atomic::Ordering::Relaxed);
            }),
            count,
        )
    }

    #[test]
    fn smc_temperatures_keep_cpu_gpu_and_other_devices_separate() {
        let mut r = crate::synthetic_readings(0, 0);
        r.cpu.temperature_celsius = None;
        for gpu in r.gpus.values_mut() {
            gpu.temperature_c = None;
        }
        let apple = "0000:03:00.0";
        let gpu = r.gpus.get_mut(apple).unwrap();
        let driver = gpu.telemetry.as_mut().unwrap().driver.as_mut().unwrap();
        driver.kernel_driver = Some("drm_aurora".into());
        let sensor = |label: &str, value| TemperatureSensor {
            label: Some(label.into()),
            chip: Some(crate::HwmonChip {
                name: Some("macsmc_hwmon".into()),
                ..Default::default()
            }),
            input_millicelsius: value,
            ..Default::default()
        };
        r.temperatures = vec![
            sensor("CPU E-cluster Temperature 1", Some(41500)),
            sensor("CPU P-cluster Temperature 10", Some(40250)),
            sensor("GPU Temperature 1", Some(32000)),
            sensor("GPU Temperature 2", Some(33750)),
            sensor("GPU Temperature 3", None),
            sensor("Battery Hotspot", Some(55000)),
        ];
        let max_age = Duration::from_secs(3);
        // Missing age from legacy daemons and over-age asynchronous samples
        // must never become current CPU/GPU temperatures.
        for age in [None, Some(3001), Some(120_000)] {
            apply_apple_temperatures(&mut r, age, max_age);
            assert_eq!(r.cpu.temperature_celsius, None);
            assert_eq!(r.gpus[apple].temperature_c, None);
            assert!(r.cpu_temperature_sensor.is_none());
            assert!(r.gpu_temperature_sensors.is_empty());
        }
        apply_apple_temperatures(&mut r, Some(3000), max_age);
        assert_eq!(r.cpu.temperature_celsius, Some(41.5));
        assert_eq!(r.gpus[apple].temperature_c, Some(33.75));
        assert_eq!(r.cpu_temperature_sensor, Some(0));
        assert_eq!(r.gpu_temperature_sensors[apple], 3);
        assert_eq!(r.gpu_temperature_sensors.len(), 1);
        assert_eq!(r.gpus["0000:01:00.0"].temperature_c, None);
        r.cpu.temperature_celsius = Some(30.);
        r.gpus.get_mut(apple).unwrap().temperature_c = Some(40.);
        for age in [None, Some(0), Some(3001)] {
            apply_apple_temperatures(&mut r, age, max_age);
            assert_eq!(r.cpu.temperature_celsius, Some(30.));
            assert_eq!(r.gpus[apple].temperature_c, Some(40.));
            assert_eq!(r.cpu_temperature_sensor, None);
            assert!(r.gpu_temperature_sensors.is_empty());
        }
    }

    fn reading(total: f32) -> Readings {
        let mut r = Readings::new();
        r.cpu.total_usage_percent = total;
        r.running_processes.insert(
            1,
            Process {
                name: "init".into(),
                pid: 1,
                ..Default::default()
            },
        );
        r
    }

    fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn synthetic_replay_wraps_like_the_recorded_demo() {
        let expected = crate::synthetic_series(60, 6);
        let mut replay = synthetic_replay(6);
        for frame in expected.iter().cycle().take(62) {
            let actual = replay.next().unwrap();
            assert_eq!(actual.cpu, frame.cpu);
            assert_eq!(actual.batteries, frame.batteries);
            assert_eq!(actual.running_processes, frame.running_processes);
            for (id, gpu) in &frame.gpus {
                assert_eq!(
                    actual.gpus[id].telemetry.as_ref().unwrap().sequence,
                    gpu.telemetry.as_ref().unwrap().sequence
                );
            }
        }
    }

    #[test]
    fn fixture_source_publishes_and_wakes() {
        let (waker, wakes) = counting_waker();
        let client =
            MagpieClient::from_fixtures(vec![reading(10.), reading(20.)], HashMap::new(), waker);
        client.set_update_speed(1);

        let first = wait_for(|| client.take_readings());
        assert!(first.cpu.total_usage_percent == 10. || first.cpu.total_usage_percent == 20.);
        assert!(wakes.load(atomic::Ordering::Relaxed) >= 1);
    }

    #[test]
    fn refresh_now_ends_the_wait() {
        let (waker, _) = counting_waker();
        let client =
            MagpieClient::from_fixtures(vec![reading(10.), reading(20.)], HashMap::new(), waker);
        // 10 s interval: without RefreshNow the second snapshot would not arrive in time
        client.set_update_speed(200);
        let first = wait_for(|| client.take_readings());
        let started = Instant::now();
        client.send(Request::RefreshNow);
        let second = wait_for(|| client.take_readings());
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_ne!(
            first.cpu.total_usage_percent,
            second.cpu.total_usage_percent
        );
    }

    #[test]
    fn reduced_activity_keeps_performance_samples_and_resumes_app_data() {
        let (waker, _) = counting_waker();
        let client =
            MagpieClient::from_fixtures(vec![reading(10.), reading(20.)], HashMap::new(), waker);
        client.set_update_speed(1);
        client.set_reduced_activity(true);

        let first = wait_for(|| client.take_readings().filter(|r| !r.includes_app_data));
        let second = wait_for(|| {
            client.take_readings().filter(|r| {
                !r.includes_app_data && r.cpu.total_usage_percent != first.cpu.total_usage_percent
            })
        });
        assert!(first.running_processes.is_empty());
        assert!(second.running_processes.is_empty());
        assert_eq!(
            first.cpu.total_usage_percent + second.cpu.total_usage_percent,
            30.
        );

        client.set_reduced_activity(false);
        let resumed = wait_for(|| client.take_readings().filter(|r| r.includes_app_data));
        assert!(resumed.running_processes.contains_key(&1));
    }

    #[test]
    fn queries_are_answered_with_events() {
        let (waker, _) = counting_waker();
        let client = MagpieClient::from_fixtures(vec![reading(10.)], HashMap::new(), waker);
        client.set_update_speed(1);
        assert!(client.send(Request::ServiceLogs(42, None)));

        let event = wait_for(|| client.try_event());
        match event {
            Event::ServiceLogs { service_id, .. } => assert_eq!(service_id, 42),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn slow_consumer_does_not_grow_memory() {
        let (waker, _) = counting_waker();
        let client = MagpieClient::from_fixtures(vec![reading(10.)], HashMap::new(), waker);
        client.set_update_speed(1);

        wait_for(|| {
            let (published, _) = client.readings_stats();
            (published >= 5).then_some(())
        });
        let (published, dropped) = client.readings_stats();
        assert!(dropped >= published - 1);
        assert!(client.take_readings().is_some());
        drop(client);
    }

    #[test]
    fn readings_roundtrip_through_json() {
        let r = reading(42.);
        let json = serde_json::to_string(&r).unwrap();
        let back: Readings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cpu.total_usage_percent, 42.);
        assert_eq!(back.running_processes[&1].name, "init");
    }
}
