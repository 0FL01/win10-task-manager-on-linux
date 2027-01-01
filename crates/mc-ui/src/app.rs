/* crates/mc-ui/src/app.rs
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

//! Application shell: state, data intake, layout and command execution.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align, Context, Key, KeyboardShortcut, Layout, Modifiers, RichText, Ui};
use mc_core::config::{Config, ConfigWriter};
use mc_core::i18n::n_;
use mc_core::i18n::{LoadedLanguage, LocaleChoice, LocaleLoader, StatusText, i18n};
use mc_magpie::profile::{self, Counter, Phase, Span};
use mc_magpie::{
    Event, HardwareOperation, HardwareStatus, INTERVAL_STEP, Icon, MagpieClient, Readings, Request,
};

use crate::always_on_top::AlwaysOnTopState;
use crate::cx::{Command, Cx, Dialog, MainPage};
use crate::dialogs::Dialogs;
use crate::icons::IconCache;
use crate::perf::PerformancePage;
use crate::service_impact::ServiceImpactDialog;
use crate::table::{TableKind, TableView};
use crate::win10::details::DetailsPage;
use crate::win10::performance::PerformanceView;
use crate::win10::processes::ProcessesPage;
use crate::win10::services::ServicesView;
use crate::win10::{chrome, dialog, menu, metrics, paint};
use crate::window_geometry::Geometry;
pub use crate::window_geometry::WindowOutput;
use crate::{AlwaysOnTopError, AlwaysOnTopMode, AlwaysOnTopRequest, AlwaysOnTopResult};

pub enum DataSource {
    Magpie,
    Synthetic(usize),
    Fixture(Vec<Readings>, HashMap<String, Icon>),
}

pub struct AppOptions {
    pub source: DataSource,
    /// `None` keeps settings in memory only (tests, benchmarks).
    pub config_path: Option<PathBuf>,
    pub perf_overlay: bool,
    /// Fonts discovered before startup; the default uses egui's bundled fonts only.
    pub fonts: crate::win10::fonts::Fonts,
    /// Settings to start with when `config_path` is `None`.
    pub initial_config: Option<Config>,
    /// Native shell capability; external window control is acknowledged asynchronously.
    pub always_on_top_mode: AlwaysOnTopMode,
}

#[derive(Default)]
pub struct PerfStats {
    pub ui_pass_ms: VecDeque<f32>,
    /// `ui()` invocations (egui may run several passes per frame)
    pub passes: u64,
    /// Frames actually rendered
    pub frames: u64,
    pub readings_applied: u64,
    /// Why egui asked for another frame, by source location
    pub repaint_causes: HashMap<String, u64>,
}

impl PerfStats {
    fn record(&mut self, ms: f32) {
        if self.ui_pass_ms.len() >= 240 {
            self.ui_pass_ms.pop_front();
        }
        self.ui_pass_ms.push_back(ms);
        self.passes += 1;
    }

    pub fn percentiles(&self) -> (f32, f32) {
        if self.ui_pass_ms.is_empty() {
            return (0., 0.);
        }
        let mut v: Vec<f32> = self.ui_pass_ms.iter().copied().collect();
        v.sort_by(|a, b| a.total_cmp(b));
        let p = |q: f32| v[((v.len() - 1) as f32 * q).round() as usize];
        (p(0.5), p(0.95))
    }
}

/// Font definitions and immutable catalog are prepared for the same worker token.
type LocaleResources = (crate::win10::fonts::Fonts, egui::FontDefinitions);

struct StagedLanguage {
    id: u64,
    catalog: LoadedLanguage,
    fonts: crate::win10::fonts::Fonts,
    // FontDefinitions are installed at the start of the next actual egui pass.
    // The Arc identity survives egui's clones of FontDefinitions.
    witness: Arc<egui::FontData>,
}

/// The one input owner for a modal pass. Priority is explicit, rather than a side
/// effect of whichever egui Area was last dragged to the foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalOwner {
    Fatal,
    Service,
    Hardware,
    Language,
    Dialogs,
    Memory,
}

pub struct App {
    config: Config,
    saved_config: Config,
    writer: Option<ConfigWriter>,
    always_on_top: AlwaysOnTopState,
    launch_request: Option<[bool; 2]>,
    launch_pending: bool,
    launch_status: StatusText,
    hardware_pending: Option<(u64, HardwareOperation)>,
    hardware_state: HardwareStatus,
    next_hardware_id: u64,
    disable_requested: bool,
    hardware_status: StatusText,
    hardware_notice: bool,
    service_impact: ServiceImpactDialog,
    magpie: MagpieClient,
    icons: IconCache,

    page: MainPage,
    perf: PerformancePage,
    gpu_indices: mc_core::gpu::GpuIndices,
    apps: TableView,
    processes: ProcessesPage,
    performance: PerformanceView,
    details: DetailsPage,
    services_view: ServicesView,
    services: TableView,
    table_filter: Option<String>,
    focus_table_filter: bool,
    dialogs: Dialogs,
    modal_fence_frame: Option<u64>,
    last_modal_owner: Option<ModalOwner>,

    geometry: Geometry,
    geometry_monitor: Option<egui::Vec2>,
    native_non_normal: Option<bool>,
    native_state_pending: bool,
    native_user_resizing: bool,
    native_resize_active: bool,
    native_resize_disarmed: bool,
    last_normal_geometry: Option<egui::Vec2>,
    maximize_intent: Option<(bool, f64)>,

    grid_offset: u32,
    stashed: Option<Readings>,
    have_readings: bool,
    /// Apply the next snapshot even while paused (Refresh now)
    apply_next: bool,
    /// Saved Paused startup may finish inventory discovery after its first partial snapshot.
    startup_completion_pending: bool,
    /// `TableView::expanded_version` last written to the settings
    saved_expanded_version: u64,
    /// Text of the open "Create new task" dialog
    run_task: Option<String>,
    focus_run_task: bool,
    language_loader: Option<LocaleLoader<LocaleResources>>,
    language_fonts: crate::win10::fonts::Fonts,
    language_stage: Option<StagedLanguage>,
    language_font_missing: bool,
    language_search: Option<String>,
    language_pending: Option<(u64, LocaleChoice)>,
    language_unavailable: bool,
    // Move the latest device snapshot into this cache without cloning its data.
    // Drop the bulky application/process maps: existing table rows own their
    // raw identities and can reformat without reconstructing the process tree.
    last_displayed: Option<Readings>,
    awaiting_ui: bool,
    reduced: bool,
    /// Page shown before a switch made in this pass, and when (debug latency log)
    page_switch: Option<(MainPage, Instant)>,

    pub stats: PerfStats,
    show_overlay: bool,
    fatal: Option<String>,
    quit: bool,
}

impl App {
    pub fn new(ctx: &Context, options: AppOptions) -> Self {
        let definitions = options.fonts.definitions();
        Self::new_with_fonts(ctx, options, definitions)
    }

    /// The native entry point supplies definitions prepared before the GUI event loop.
    pub fn new_with_fonts(
        ctx: &Context,
        options: AppOptions,
        definitions: egui::FontDefinitions,
    ) -> Self {
        let mut config = options
            .initial_config
            .or_else(|| options.config_path.as_deref().and_then(Config::load))
            .unwrap_or_default();
        config.sanitize();
        // Settings from older versions get the Win10 layout defaults once; keeping the
        // pre-migration copy as "saved" makes the first `persist_config` write them
        let loaded = config.clone();
        let migrated = config.migrate_layout(metrics::min_window_size_i32());

        let waker_ctx = ctx.clone();
        // A non-zero delay makes egui render exactly one frame per wake-up; a zero delay
        // (`request_repaint()`) always schedules a second "settling" frame.
        let waker: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || waker_ctx.request_repaint_after(Duration::from_millis(1)));
        let magpie = match options.source {
            DataSource::Magpie => MagpieClient::new(waker.clone()),
            DataSource::Synthetic(processes) => {
                MagpieClient::from_synthetic(processes, waker.clone())
            }
            DataSource::Fixture(readings, icons) => {
                MagpieClient::from_fixtures(readings, icons, waker.clone())
            }
        };
        magpie.set_update_speed(config.app_update_interval);
        let hardware_pending = if config.extended_hardware_monitoring
            && magpie.send(mc_magpie::Request::SetHardwareAccess {
                id: 1,
                enabled: true,
                interactive: false,
            }) {
            Some((1, HardwareOperation::Enable { interactive: false }))
        } else {
            None
        };

        ctx.set_fonts(definitions);
        crate::win10::style::install(ctx);

        let perf = PerformancePage::new(&config);
        let apps = TableView::new(TableKind::Apps, &mut config);
        let services = TableView::new(TableKind::Services, &mut config);
        let page = MainPage::from_settings_name(&config.window_selected_page);
        let mut details = DetailsPage::default();
        details.restore(&config);
        let mut services_view = ServicesView::default();
        services_view.restore(&config);
        let always_on_top =
            AlwaysOnTopState::new(options.always_on_top_mode, config.window_always_on_top);
        if options.always_on_top_mode == AlwaysOnTopMode::Viewport && config.window_always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
        }
        // Paused at startup still shows the first snapshot
        let apply_next = config.app_update_paused;
        let startup_completion_pending = config.app_update_paused;
        let expanded_version = apps.expanded_version;

        Self {
            saved_config: if migrated { loaded } else { config.clone() },
            writer: options.config_path.map(ConfigWriter::new),
            always_on_top,
            launch_request: None,
            launch_pending: false,
            launch_status: StatusText::default(),
            hardware_pending,
            hardware_state: HardwareStatus::default(),
            next_hardware_id: 2,
            disable_requested: false,
            hardware_status: StatusText::default(),
            hardware_notice: false,
            service_impact: ServiceImpactDialog::default(),
            config,
            magpie,
            icons: IconCache::new(waker),
            page,
            perf,
            gpu_indices: Default::default(),
            apps,
            processes: ProcessesPage::default(),
            performance: PerformanceView::default(),
            details,
            services_view,
            saved_expanded_version: expanded_version,
            services,
            table_filter: None,
            focus_table_filter: false,
            dialogs: Dialogs::default(),
            modal_fence_frame: None,
            last_modal_owner: None,
            geometry: Geometry::default(),
            geometry_monitor: None,
            native_non_normal: None,
            native_state_pending: false,
            native_user_resizing: false,
            native_resize_active: false,
            native_resize_disarmed: false,
            last_normal_geometry: None,
            maximize_intent: None,
            grid_offset: 0,
            stashed: None,
            have_readings: false,
            apply_next,
            startup_completion_pending,
            run_task: None,
            focus_run_task: false,
            language_loader: None,
            language_fonts: options.fonts,
            language_stage: None,
            language_font_missing: false,
            language_search: None,
            language_pending: None,
            language_unavailable: false,
            last_displayed: None,
            awaiting_ui: false,
            reduced: false,
            page_switch: None,
            stats: PerfStats::default(),
            show_overlay: options.perf_overlay,
            fatal: None,
            quit: false,
        }
    }

    pub fn enable_language_selection(
        &mut self,
        ctx: &Context,
        dir: PathBuf,
        unavailable: bool,
        resolved_locale: &str,
    ) {
        let waker = ctx.clone();
        let wake = Arc::new(move || waker.request_repaint_after(Duration::from_millis(1)));
        let base_fonts = self.language_fonts.clone();
        match LocaleLoader::new_with(dir, wake, move |catalog| {
            let fonts = base_fonts.for_locale(catalog.resolved_id());
            let definitions = fonts.definitions();
            (fonts, definitions)
        }) {
            Ok(loader) => self.language_loader = Some(loader),
            Err(error) => log::warn!("Could not start language loader: {error}"),
        }
        self.language_unavailable = unavailable;
        self.language_font_missing = !self.language_fonts.has_locale_font(resolved_locale);
    }

    fn request_language(&mut self, choice: LocaleChoice) {
        // An accepted catalog may be waiting one real visual pass for the
        // new script fonts. Do not schedule a competing installation while
        // that already-accepted pair is being installed.
        if self.language_stage.is_some() {
            return;
        }
        if let Some(loader) = &self.language_loader {
            let id = loader.request(choice);
            self.language_pending = Some((id, choice));
        }
    }

    fn poll_language(&mut self, ctx: &Context) {
        if let Some(stage) = &self.language_stage {
            // set_fonts queues definitions; they are not current until the
            // next actual egui pass, and a hidden logic-only tick is not a
            // pass. An Arc witness of the new font definitions distinguishes
            // these cases without scanning font bytes or repaint polling.
            let installed = ctx.fonts(|view| {
                view.definitions()
                    .font_data
                    .get("open-sans-regular")
                    .is_some_and(|font| Arc::ptr_eq(font, &stage.witness))
            });
            if installed {
                let staged = self.language_stage.take().unwrap();
                self.finish_language(staged.id, staged.catalog, staged.fonts);
            }
            return;
        }
        if self.language_pending.is_none() {
            return;
        }
        let Some((id, result, (fonts, definitions))) = self
            .language_loader
            .as_ref()
            .and_then(LocaleLoader::try_result)
        else {
            return;
        };
        if self.language_pending != Some((id, result.choice)) {
            return;
        }
        // No font upload/reflow for EN -> FR/DE etc, or two languages sharing
        // exactly the same discovered fallback face.
        if self.language_fonts.same_script(&fonts) {
            self.finish_language(id, result, fonts);
            return;
        }
        // FontData equality may also hold for two distinct file paths with
        // identical bytes. In that case egui would ignore set_fonts; accept
        // the already-installed definitions instead of waiting forever.
        let already_installed = ctx.fonts(|view| {
            let previous = view.definitions().font_data.get("locale-sans");
            let next = definitions.font_data.get("locale-sans");
            match (previous, next) {
                (Some(a), Some(b)) => {
                    Arc::ptr_eq(a, b)
                        || (a.index == b.index
                            && a.tweak == b.tweak
                            && a.font.as_ref() == b.font.as_ref())
                }
                (None, None) => true,
                _ => false,
            }
        });
        if already_installed {
            self.finish_language(id, result, fonts);
            return;
        }
        let witness = definitions.font_data["open-sans-regular"].clone();
        ctx.set_fonts(definitions);
        self.language_stage = Some(StagedLanguage {
            id,
            catalog: result,
            fonts,
            witness,
        });
        // Exactly one event-triggered wake, to allow egui to apply its queued
        // definitions on a visual frame. No timer or loop while hidden.
        ctx.request_repaint_after(Duration::from_millis(1));
    }

    fn finish_language(
        &mut self,
        id: u64,
        result: LoadedLanguage,
        fonts: crate::win10::fonts::Fonts,
    ) {
        if self.language_pending != Some((id, result.choice)) {
            return;
        }
        self.language_pending = None;
        self.config.language = result.choice.id().into();
        self.language_unavailable = result.unavailable();
        self.language_font_missing = !fonts.has_locale_font(result.resolved_id());
        self.language_fonts = fonts;
        result.activate();
        self.relocalize();
    }

    /// The language result is an event, never a new sensor sample: do not
    /// advance grid offsets, counters or graph history, and do not unpause.
    fn relocalize(&mut self) {
        if let Some(readings) = &self.last_displayed {
            self.perf.relocalize(readings, &self.config);
        }
        self.apps.relocalize();
        self.services.relocalize();
        self.details.relocalize();
        self.services_view.update(&self.services);
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn take_launch_request(&mut self) -> Option<[bool; 2]> {
        self.launch_request.take()
    }

    pub fn finish_launch_shortcuts(&mut self, result: Result<[bool; 2], String>) {
        self.launch_pending = false;
        match result {
            Ok(settings) => {
                self.config.launch_ctrl_shift_escape = settings[0];
                self.config.launch_ctrl_alt_delete = settings[1];
                self.launch_status =
                    StatusText::Message(n_("Launch shortcuts saved in the desktop settings."));
                self.persist_config();
            }
            Err(error) => self.launch_status = StatusText::Raw(error),
        }
    }

    /// Takes the next native-shell request once, retaining its pending state until acknowledgement.
    pub fn take_always_on_top_request(&mut self) -> Option<AlwaysOnTopRequest> {
        self.always_on_top.take_request()
    }

    /// Applies a native-shell acknowledgement; stale results never change state or preferences.
    pub fn finish_always_on_top(&mut self, result: AlwaysOnTopResult) {
        if let Some(enabled) = self.always_on_top.finish(result) {
            self.config.window_always_on_top = enabled;
            self.persist_config();
        }
    }

    /// Selected row of the Processes tab while it is open, and whether the row is expanded (tests).
    pub fn selected_process_row_for_test(&self) -> Option<(String, bool)> {
        let key = self.apps.selected.clone()?;
        let expanded = self.apps.expanded.contains(&key);
        (self.page == MainPage::Processes).then_some((key, expanded))
    }

    /// Selected row of the Services tab while it is open (tests).
    pub fn selected_service_for_test(&self) -> Option<String> {
        (self.page == MainPage::Services)
            .then(|| self.services_view.selected_key())
            .flatten()
    }

    /// Adjusts the in-memory settings (tests and benchmarks).
    pub fn configure_for_test(&mut self, f: impl FnOnce(&mut Config)) {
        f(&mut self.config);
        self.page = MainPage::from_settings_name(&self.config.window_selected_page);
        self.perf.selected = self.config.performance_selected_page.clone();
    }

    /// Opens a dialog (tests); `None` opens File → Run new task.
    pub fn open_dialog_for_test(&mut self, dialog: Option<Dialog>) {
        match dialog {
            Some(dialog) => self.dialogs.open(dialog, &self.magpie),
            None => {
                self.run_task = Some("htop".into());
                self.focus_run_task = true;
            }
        }
    }

    /// Opens the state of the hardware monitoring after a failure, with a permanent grant (tests).
    pub fn open_hardware_dialog_for_test(&mut self) {
        self.hardware_notice = true;
        self.hardware_state.grant = mc_magpie::HardwareGrant::Present;
        self.hardware_status = StatusText::Raw("Authorization was denied.".into());
    }

    /// Opens Options → Language (tests).
    pub fn open_language_dialog_for_test(&mut self) {
        self.language_search = Some(String::new());
    }

    /// Handles an event of the backend (tests).
    pub fn handle_event_for_test(&mut self, event: Event) {
        self.handle_event(event);
    }

    /// Shows the compact "Fewer details" view without resizing the window (tests).
    pub fn set_fewer_details_for_test(&mut self, on: bool) {
        self.config.window_fewer_details = on;
    }

    pub fn have_readings(&self) -> bool {
        self.have_readings
    }

    /// Whether the last pass moved a visible fan rotor (and so requested the next frame).
    pub fn fans_animating(&self) -> bool {
        self.performance.fans_animating()
    }

    fn refresh_interval(&self) -> Duration {
        Duration::from_secs_f64(self.config.app_update_interval as f64 * INTERVAL_STEP)
    }

    fn sanitize_hardware(&self, readings: &mut Readings) {
        if !self.config.extended_hardware_monitoring
            || readings.hardware_epoch != self.hardware_state.epoch
        {
            readings.hardware = None;
        }
    }

    fn clear_hardware(&mut self) {
        self.hardware_state.sampling = false;
        self.perf.clear_privileged_hardware();
        for readings in [&mut self.stashed, &mut self.last_displayed]
            .into_iter()
            .flatten()
        {
            readings.hardware = None;
        }
    }

    fn ingest_readings(&mut self, incoming: Option<Readings>, held: bool) {
        if !self.config.app_update_paused {
            self.startup_completion_pending = false;
        }
        let Some(mut readings) = incoming.or_else(|| self.stashed.take()) else {
            return;
        };
        self.sanitize_hardware(&mut readings);
        let startup_completion = self.startup_completion_pending && !readings.inventories_pending;
        if held || (self.config.app_update_paused && !self.apply_next && !startup_completion) {
            self.stashed = Some(readings);
            return;
        }
        self.stashed = None;
        self.apply_next = false;
        self.startup_completion_pending &= readings.inventories_pending;
        self.apply_readings(readings);
    }

    fn apply_readings(&mut self, mut readings: Readings) {
        self.sanitize_hardware(&mut readings);
        let mut apply = Span::new(Phase::Apply);
        apply.items(readings.running_processes.len());
        let interval_ms = self.refresh_interval().as_millis() as u64;
        let stage = Span::new(Phase::GpuSnapshot);
        let gpu =
            mc_core::gpu::GpuSnapshot::from_readings(&readings, &mut self.gpu_indices, interval_ms);
        drop(stage);
        let stage = Span::new(Phase::PerformanceUpdate);
        self.perf.update(&readings, &gpu, &mut self.config);
        drop(stage);
        if !self.have_readings {
            self.magpie.send(mc_magpie::Request::AboutSystem);
        }
        if readings.includes_app_data {
            let stage = Span::new(Phase::AppsUpdate);
            self.apps.update(&readings, &gpu);
            drop(stage);
            let stage = Span::new(Phase::ServicesUpdate);
            self.services.update(&readings, &gpu);
            drop(stage);
            let stage = Span::new(Phase::DetailsUpdate);
            self.details.update(&readings, &gpu);
            drop(stage);
            let _stage = Span::new(Phase::ServicesViewUpdate);
            self.services_view.set_groups(self.apps.service_groups());
            self.services_view.update(&self.services);
        }
        self.grid_offset = self.grid_offset.wrapping_add(1);
        self.perf.set_grid_offset(self.grid_offset);
        self.have_readings = true;
        if self.stats.readings_applied == 0 {
            log::debug!(target: "TaskManager::Startup", "first snapshot applied; processes={} cpu_threads={} inventories_pending={}", readings.running_processes.len(), readings.cpu.core_usage_percent.len(), readings.inventories_pending);
        }
        self.stats.readings_applied += 1;
        profile::count(Counter::Applied);
        readings.running_apps = HashMap::new();
        readings.running_processes = HashMap::new();
        readings.process_users = HashMap::new();
        readings.process_cgroups = HashMap::new();
        readings.user_services = HashMap::new();
        readings.system_services = HashMap::new();
        // These GPU allocations scale with the number of process owners;
        // normalized device state and raw engine names already live in the
        // pages and table rows. Retain only fields used to format GPU labels.
        for gpu in readings.gpus.values_mut() {
            gpu.telemetry = None;
        }
        // Historical series already live in their graph models.
        for battery in &mut readings.batteries {
            battery.history = Vec::new();
        }
        readings.smart_data = HashMap::new();
        self.last_displayed = Some(readings);
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::IconsReady(icons) => self.icons.merge_app_icons(icons),
            Event::Fatal(message) => self.fatal = Some(message),
            Event::ServiceImpact {
                token,
                target,
                impact,
            } => self.service_impact.receive(token, &target, impact),
            Event::ServiceActionResult { token, accepted } => {
                self.service_impact.action_result(token, accepted)
            }
            Event::Spd {
                id,
                epoch,
                privileged,
                result,
            } => {
                if self.hardware_pending != Some((id, HardwareOperation::Spd)) {
                    return;
                }
                self.hardware_pending = None;
                self.perf.set_spd_pending(false);
                if epoch == self.hardware_state.epoch
                    && (!privileged || self.config.extended_hardware_monitoring)
                {
                    self.perf.update_spd(privileged, &result);
                } else {
                    self.perf.clear_privileged_spd();
                }
                self.finish_deferred_disable();
            }
            Event::HardwareAccess { id, status, result } => {
                let operation = if let Some(id) = id {
                    if self
                        .hardware_pending
                        .is_none_or(|(pending, _)| pending != id)
                    {
                        return;
                    }
                    self.hardware_pending.take().map(|(_, op)| op)
                } else {
                    None
                };
                if status.epoch >= self.hardware_state.epoch {
                    if status.epoch != self.hardware_state.epoch || !status.sampling {
                        self.clear_hardware();
                    }
                    self.hardware_state = status;
                    self.hardware_status = match &result {
                        Ok(()) if status.sampling => {
                            StatusText::Message(n_("Hardware access enabled."))
                        }
                        Ok(()) => StatusText::Message(n_(
                            "Local monitoring stopped; permanent access revoked.",
                        )),
                        Err(error) => {
                            self.hardware_notice = true;
                            StatusText::Raw(error.clone())
                        }
                    };
                }
                if result.is_ok() && !self.disable_requested {
                    match operation {
                        Some(HardwareOperation::Enable { .. } | HardwareOperation::Install) => {
                            self.config.extended_hardware_monitoring = true
                        }
                        Some(HardwareOperation::Disable) => {
                            self.config.extended_hardware_monitoring = false
                        }
                        _ => {}
                    }
                }
                self.apply_next = true;
                self.magpie.send(mc_magpie::Request::RefreshNow);
                if operation.is_some() {
                    self.finish_deferred_disable();
                }
            }
            Event::About(about) => {
                self.perf.update_about(&about);
                self.dialogs
                    .handle_event(Event::About(about), &self.apps, &self.magpie);
            }
            other => self.dialogs.handle_event(other, &self.apps, &self.magpie),
        }
    }

    /// Runs per-frame logic without native output tracking (e.g. offscreen).
    pub fn logic(&mut self, ctx: &Context) {
        self.logic_on_output(ctx, WindowOutput::Unknown);
    }

    /// Non-visual per-frame work; runs even when the window is hidden.
    pub fn logic_on_output(&mut self, ctx: &Context, output: WindowOutput) {
        self.logic_on_output_with_monitor(
            ctx,
            output,
            ctx.input(|i| i.viewport().monitor_size),
            None,
            false,
            false,
        );
    }

    /// The native adapter can provide a fresh matched output bound even if
    /// Winit's current monitor handle still refers to the previous mode.
    pub fn logic_on_output_with_monitor(
        &mut self,
        ctx: &Context,
        output: WindowOutput,
        monitor: Option<egui::Vec2>,
        native_non_normal: Option<bool>,
        native_state_pending: bool,
        native_user_resizing: bool,
    ) {
        self.geometry_monitor = monitor;
        self.native_non_normal = native_non_normal;
        self.native_state_pending = native_state_pending;
        // A still-active compositor Resizing flag can straddle a real output
        // interruption. Its next configure may be an imposed display clamp,
        // not part of the old user gesture. Wait for a confirmed non-resizing
        // observation on an attached output before accepting another gesture.
        // A mere move within the connected topology does not disarm it.
        if matches!(
            output,
            WindowOutput::Reconnected | WindowOutput::Unavailable | WindowOutput::Unknown
        ) {
            self.native_resize_disarmed = true;
            self.native_resize_active = false;
        }
        if !native_state_pending
            && native_non_normal.is_some()
            && !native_user_resizing
            && matches!(
                output,
                WindowOutput::Available | WindowOutput::Moved | WindowOutput::Reconnected
            )
        {
            self.native_resize_disarmed = false;
        }
        self.native_user_resizing = native_user_resizing && !self.native_resize_disarmed;
        let now = ctx.input(|i| i.time);
        self.geometry.output(output, now);
        ctx.set_theme(match self.config.theme {
            mc_core::config::Theme::Light => egui::ThemePreference::Light,
            mc_core::config::Theme::Dark => egui::ThemePreference::Dark,
            mc_core::config::Theme::System => egui::ThemePreference::System,
        });
        let _profile = Span::new(Phase::Logic);
        self.poll_language(ctx);
        let epoch = self.magpie.hardware_epoch();
        if epoch > self.hardware_state.epoch {
            self.clear_hardware();
            self.hardware_state.epoch = epoch;
        }
        while let Some(event) = self.magpie.try_event() {
            self.handle_event(event);
        }

        let held = ctx.input(|i| i.modifiers.command_only() && i.keys_down.is_empty())
            && ctx.input(|i| i.viewport().focused.unwrap_or(false));
        self.ingest_readings(self.magpie.take_readings(), held);

        self.icons.poll(ctx);

        // Wayland does not report minimization. When the compositor stops
        // delivering frames, eframe runs logic without a following UI pass.
        // A visible but unfocused window still paints and keeps live graphs.
        if self.awaiting_ui || Self::explicitly_hidden(ctx) {
            self.set_reduced(true);
            self.geometry.hide(now);
        }
        self.awaiting_ui = true;

        if self.apps.expanded_version != self.saved_expanded_version {
            self.saved_expanded_version = self.apps.expanded_version;
            self.config.apps_page_expanded = self.apps.persistent_expanded();
        }
        self.persist_config();

        if self.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn explicitly_hidden(ctx: &Context) -> bool {
        ctx.input(|i| {
            let viewport = i.viewport();
            viewport.visible() == Some(false) || viewport.minimized == Some(true)
        })
    }

    fn set_reduced(&mut self, reduced: bool) {
        if reduced != self.reduced {
            self.reduced = reduced;
            self.magpie.set_reduced_activity(reduced);
            log::debug!(target: "TaskManager::Window", "Reduced activity: {reduced}");
        }
    }

    fn preferred_window_size(&self) -> egui::Vec2 {
        egui::vec2(
            (self.config.window_width as f32).max(metrics::MIN_WINDOW_SIZE[0]),
            (self.config.window_height as f32).max(metrics::MIN_WINDOW_SIZE[1]),
        )
    }

    fn set_preferred_window_size(&mut self, size: egui::Vec2) {
        self.config.window_width = size.x.round() as i32;
        self.config.window_height = size.y.round() as i32;
        self.persist_config();
    }

    /// Geometry is sampled only after a real UI pass. Logic-only frames have
    /// fresh viewport metadata but can retain a previous content rectangle.
    fn update_window_geometry(&mut self, ctx: &Context) {
        // An asynchronous native mode query (X11 _NET_WM_STATE) is not
        // evidence of entering/leaving a mode. Await its bounded response.
        if ctx.current_pass_index() != 0 || self.native_state_pending {
            return;
        }
        let (now, maximized, fullscreen, size) = ctx.input(|i| {
            let v = i.viewport();
            (
                i.time,
                v.maximized,
                v.fullscreen == Some(true),
                i.content_rect().size(),
            )
        });
        let hidden = Self::explicitly_hidden(ctx);
        let alternate_mode =
            fullscreen || self.config.window_fewer_details || self.perf.summary_mode;
        let mode = alternate_mode || self.native_non_normal == Some(true);
        let save_max = !hidden && !mode && self.geometry.can_save_maximized();
        let preferred = self.preferred_window_size();
        let normal = !hidden && !mode && maximized != Some(true);
        if normal && size.x.is_finite() && size.y.is_finite() && size.x > 0. && size.y > 0. {
            let previous = self.last_normal_geometry.unwrap_or(preferred);
            let current = size.round();
            if self.native_user_resizing && (!self.native_resize_active || previous != current) {
                self.geometry.native_user_resize(previous, now);
            }
            self.native_resize_active = self.native_user_resizing;
            self.last_normal_geometry = Some(current);
        } else {
            self.native_resize_active = false;
        }
        let change = self.geometry.sample(
            now,
            preferred,
            size,
            self.geometry_monitor,
            hidden,
            mode || maximized == Some(true),
        );
        let confirmed_mode = if let Some((target, until)) = self.maximize_intent {
            if !hidden && !mode && maximized == Some(target) {
                self.maximize_intent = None;
                Some(target)
            } else {
                if now >= until {
                    self.maximize_intent = None;
                }
                None
            }
        } else if save_max || (!hidden && !mode && self.geometry.can_save_maximized()) {
            maximized
        } else {
            None
        };
        if let Some(maximized) = confirmed_mode
            && self.config.is_maximized != maximized
        {
            self.config.is_maximized = maximized;
            self.persist_config();
        }
        if let Some(size) = change.save {
            self.set_preferred_window_size(size);
        }
        if let Some(size) = change.request {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        if let Some(at) = change.wake_at {
            ctx.request_repaint_after(Duration::from_secs_f64((at - now).max(0.001)));
        }
    }

    /// Called by the native shell before exit. Only an observed explicit
    /// user gesture may flush a not-yet-settled normal resize.
    pub fn finish_window_geometry(&mut self) {
        if !self.native_state_pending
            && let Some(size) = self.geometry.finish()
        {
            self.set_preferred_window_size(size);
        }
    }

    /// Return from compact/summary mode without accidentally making a
    /// temporary small-display geometry the preferred normal size.
    fn return_to_normal_size(&mut self, ctx: &Context) -> egui::Vec2 {
        self.geometry.mode_return(ctx.input(|i| i.time));
        let preferred = self.preferred_window_size();
        if let Some(monitor) = self.geometry_monitor
            && monitor.x.is_finite()
            && monitor.y.is_finite()
            && monitor.x > 0.
            && monitor.y > 0.
        {
            preferred.min(monitor).max(metrics::MIN_WINDOW_SIZE.into())
        } else {
            preferred
        }
    }

    fn persist_config(&mut self) {
        if self.config == self.saved_config {
            return;
        }
        if self.config.app_update_interval != self.saved_config.app_update_interval {
            self.magpie
                .set_update_speed(self.config.app_update_interval);
        }
        if let Some(writer) = &self.writer {
            writer.save(&self.config);
        }
        self.saved_config = self.config.clone();
    }

    fn execute(&mut self, ctx: &Context, command: Command) {
        if self.service_impact.is_open() {
            return;
        }
        match command {
            Command::Magpie(request) => {
                match request {
                    Request::StopService(id) | Request::RestartService(id) => {
                        let action = if matches!(request, Request::RestartService(_)) {
                            mc_magpie::ServiceAction::Restart
                        } else {
                            mc_magpie::ServiceAction::Stop
                        };
                        if let Some(target) = self.services.service_target(id) {
                            if let Some(query) = self.service_impact.ask(target, action) {
                                if !self.magpie.send(query) {
                                    self.service_impact.unavailable();
                                }
                                self.dialogs.close_service_details();
                            }
                        } else {
                            // Missing or ambiguous target: do not fall back to the raw ID.
                            self.service_impact.rejected();
                        }
                        ctx.request_repaint();
                    }
                    // Only the explicit modal confirmation can submit this request.
                    Request::ConfirmedServiceAction { .. }
                    | Request::InspectServiceImpact { .. } => {}
                    other => {
                        self.magpie.send(other);
                    }
                }
            }
            Command::CopyText(text) => ctx.copy_text(text),
            Command::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            Command::OpenDialog(dialog) => {
                if !matches!(&dialog, Dialog::ProcessDetails(key) if self.apps.node(key).is_some_and(|node| {
                    node.kind == mc_core::table::RowKind::OutsideMemory
                        || node.key == mc_core::table::SYSTEM_SECTION_KEY
                })) {
                    self.dialogs.open(dialog, &self.magpie);
                }
            }
            Command::SetPage(page) => self.set_page(page),
            Command::GoToService(key) => {
                self.set_page(MainPage::Services);
                self.services_view.go_to(key);
            }
            Command::GoToServiceGroup(service) => {
                self.set_page(MainPage::Processes);
                self.processes.clear_filter_for_navigation(
                    &mut self.apps,
                    self.config.apps_page_group_by_type,
                );
                self.apps.open_service_group(&service);
            }
            Command::SetAlwaysOnTop(enabled) => match self.always_on_top.mode {
                AlwaysOnTopMode::Viewport => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if enabled {
                        egui::WindowLevel::AlwaysOnTop
                    } else {
                        egui::WindowLevel::Normal
                    }));
                    self.config.window_always_on_top = enabled;
                    self.persist_config();
                }
                AlwaysOnTopMode::External => self.always_on_top.request(enabled),
                AlwaysOnTopMode::Unavailable => {}
            },
            Command::SetLaunchShortcuts(settings) => {
                if !self.launch_pending {
                    self.launch_pending = true;
                    self.launch_request = Some(settings);
                }
            }
            Command::SetHardwareAccess(enabled) => {
                self.hardware_notice = true;
                if !enabled {
                    self.config.extended_hardware_monitoring = false;
                    self.clear_hardware();
                    if let Some((id, _)) = self.hardware_pending {
                        self.disable_requested = true;
                        self.magpie.send(Request::CancelHardware { id });
                        self.hardware_status = StatusText::Message(n_(
                            "Cancelling the pending operation before revoking access…",
                        ));
                        return;
                    }
                }
                self.start_hardware(if enabled {
                    HardwareOperation::Enable { interactive: true }
                } else {
                    HardwareOperation::Disable
                });
            }
            Command::InstallHardwareService => {
                self.hardware_notice = true;
                self.start_hardware(HardwareOperation::Install);
            }
            Command::ReadSpd => {
                self.start_hardware(HardwareOperation::Spd);
            }
            Command::CancelHardware => {
                if let Some((id, _)) = self.hardware_pending {
                    self.magpie.send(Request::CancelHardware { id });
                    self.hardware_status = StatusText::Message(n_(
                        "Cancellation requested; waiting for the authorized operation to finish.",
                    ));
                }
            }
            Command::ToggleSummaryMode => {
                self.perf.summary_mode = !self.perf.summary_mode;
                let size = if self.perf.summary_mode {
                    egui::Vec2::from(metrics::COMPACT_WINDOW_SIZE)
                } else {
                    self.return_to_normal_size(ctx)
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::Vec2::from(
                    if self.perf.summary_mode {
                        metrics::COMPACT_MIN_SIZE
                    } else {
                        metrics::MIN_WINDOW_SIZE
                    },
                )));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }
            Command::SelectDeviceCategory(action) => {
                self.perf.select_category(action, &mut self.config)
            }
            Command::SelectDevice(name) => self.perf.select(&name, &mut self.config),
            Command::OpenNetworkSettings(wireless) => open_network_settings(wireless),
            Command::RunTask(command) => run_task(command),
            Command::RefreshNow => {
                self.apply_next = true;
                self.magpie.send(Request::RefreshNow);
            }
            Command::Quit => self.quit = true,
        }
    }

    fn start_hardware(&mut self, operation: HardwareOperation) {
        if operation == HardwareOperation::Disable {
            self.clear_hardware();
        }
        let id = self.next_hardware_id;
        self.next_hardware_id += 1;
        let request = match operation {
            HardwareOperation::Enable { interactive } => Request::SetHardwareAccess {
                id,
                enabled: true,
                interactive,
            },
            HardwareOperation::Disable => Request::SetHardwareAccess {
                id,
                enabled: false,
                interactive: false,
            },
            HardwareOperation::Install => Request::InstallHardwareService { id },
            HardwareOperation::Spd => Request::ReadSpd { id },
        };
        if self.hardware_pending.is_some() || !self.magpie.send(request) {
            let id = n_("The hardware request could not be queued. Try again.");
            if operation == HardwareOperation::Spd {
                self.perf.update_spd(false, &Err(i18n(id)));
                self.perf.set_spd_pending(
                    self.hardware_pending
                        .is_some_and(|(_, pending)| pending == HardwareOperation::Spd),
                );
            } else {
                self.hardware_status = StatusText::Message(id);
            }
            return;
        }
        self.hardware_pending = Some((id, operation));
        self.perf
            .set_spd_pending(operation == HardwareOperation::Spd);
        self.hardware_status = match operation {
            HardwareOperation::Enable { .. } => {
                StatusText::Message(n_("Waiting for hardware authorization…"))
            }
            HardwareOperation::Disable => StatusText::Message(n_("Disabling hardware access…")),
            HardwareOperation::Install => {
                StatusText::Message(n_("Waiting for service installation authorization…"))
            }
            HardwareOperation::Spd => StatusText::Message(n_("Reading SPD…")),
        };
    }

    fn finish_deferred_disable(&mut self) {
        if self.disable_requested {
            self.disable_requested = false;
            self.start_hardware(HardwareOperation::Disable);
        }
    }

    fn set_page(&mut self, page: MainPage) {
        if page != MainPage::Performance && self.perf.summary_mode {
            return;
        }
        if page != self.page {
            self.close_table_filter();
            self.page_switch = Some((self.page, Instant::now()));
        }
        self.page = page;
        self.config.window_selected_page = page.settings_name().into();
    }

    fn can_filter_table(&self) -> bool {
        !self.config.window_fewer_details
            && matches!(self.page, MainPage::Processes | MainPage::Services)
    }

    fn table_filter_id() -> egui::Id {
        egui::Id::new("win10-table-filter")
    }

    fn open_table_filter(&mut self) {
        self.table_filter.get_or_insert_with(String::new);
        self.focus_table_filter = true;
        self.processes.clear_popup();
        self.services_view.clear_popup();
    }

    fn close_table_filter(&mut self) {
        if self.table_filter.take().is_some() {
            // An action after closing or changing tabs must require a fresh selection.
            self.apps.selected = None;
            self.services.selected = None;
            self.processes.clear_popup();
            self.services_view.clear_selection();
        }
        self.focus_table_filter = false;
    }

    fn table_filter_query(&self) -> Option<&str> {
        self.table_filter
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn draw_table_filter(&mut self, ui: &mut Ui, mut content: egui::Rect) -> egui::Rect {
        let Some(query) = self.table_filter.as_mut() else {
            return content;
        };
        let row = egui::Rect::from_min_size(
            content.min,
            egui::vec2(content.width(), metrics::TABLE_FILTER_H),
        );
        let mut close = false;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(row.shrink(metrics::TABLE_FILTER_PAD)),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(i18n("Search"));
                    paint::text_edit(
                        ui,
                        egui::TextEdit::singleline(query)
                            .id(Self::table_filter_id())
                            .char_limit(256)
                            .desired_width(metrics::TABLE_FILTER_W),
                    );
                    close = ui.button(i18n("Close")).clicked();
                });
            },
        );
        if close {
            ui.ctx()
                .memory_mut(|m| m.surrender_focus(Self::table_filter_id()));
            self.close_table_filter();
            return content;
        }
        content.min.y = row.bottom();
        content
    }

    fn memory_modal_index(&self) -> Option<usize> {
        (self.page == MainPage::Performance && self.perf.selected == "memory")
            .then(|| self.perf.device_index(&self.perf.selected))
            .flatten()
            .filter(|&index| self.perf.devices[index].modal_open())
    }

    fn modal_owner(&self) -> Option<ModalOwner> {
        if self.fatal.is_some() {
            Some(ModalOwner::Fatal)
        } else if self.service_impact.is_open() {
            Some(ModalOwner::Service)
        } else if self.hardware_notice {
            Some(ModalOwner::Hardware)
        } else if self.language_search.is_some() {
            Some(ModalOwner::Language)
        } else if self.dialogs.modal_open() {
            Some(ModalOwner::Dialogs)
        } else if self.memory_modal_index().is_some() {
            Some(ModalOwner::Memory)
        } else {
            None
        }
    }

    /// Keep ownership through repasses of the closing frame and through an
    /// asynchronous disappearance. Service confirmation already has its
    /// receipt-specific frame fence.
    fn modal_fenced(&self, ctx: &Context) -> bool {
        self.modal_owner().is_some()
            || self.modal_fence_frame == Some(ctx.cumulative_frame_nr())
            || self
                .last_modal_owner
                .is_some_and(|owner| owner != ModalOwner::Service)
    }

    fn run_task_owns_keyboard(&self, ctx: &Context) -> bool {
        self.run_task.is_some()
            && (self.focus_run_task
                || ctx.memory(|m| m.has_focus(egui::Id::new("run-task-field")))
                || dialog::window_has_focus(ctx, egui::Id::new("run-task")))
    }

    fn shortcuts(&mut self, ctx: &Context, commands: &mut Vec<Command>) {
        let properties_open = self.dialogs.nonmodal_open();
        if self.modal_fenced(ctx)
            || self.run_task_owns_keyboard(ctx)
            || (properties_open && dialog::window_has_focus(ctx, egui::Id::new("process-details")))
        {
            return;
        }
        if self.run_task.is_some() || properties_open {
            // Shortcuts run before the widgets transfer focus. A click into
            // either nonmodal window in this input pass owns the pending
            // keyboard transition, not the previously selected process row.
            let pointer_layer = ctx
                .input(|input| {
                    (input.pointer.any_pressed() || input.pointer.any_click())
                        .then(|| input.pointer.interact_pos())
                        .flatten()
                })
                .and_then(|pos| ctx.layer_id_at(pos));
            let hit_window = |name| {
                pointer_layer == Some(egui::LayerId::new(egui::Order::Middle, egui::Id::new(name)))
            };
            if (self.run_task.is_some() && hit_window("run-task"))
                || (properties_open && hit_window("process-details"))
            {
                return;
            }
        }
        let ctrl = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
        let alt = |k| KeyboardShortcut::new(Modifiers::ALT, k);
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        if self.can_filter_table() {
            if pressed(ctrl(Key::F)) {
                self.open_table_filter();
                return;
            }
            if self.table_filter.is_some()
                && pressed(KeyboardShortcut::new(Modifiers::NONE, Key::Escape))
            {
                self.close_table_filter();
                ctx.memory_mut(|m| m.surrender_focus(Self::table_filter_id()));
                return;
            }
        }
        let filter_editing =
            self.table_filter.is_some() && ctx.memory(|m| m.has_focus(Self::table_filter_id()));
        let filter_open = self.table_filter.is_some();

        if pressed(ctrl(Key::Q)) || pressed(ctrl(Key::W)) {
            commands.push(Command::Quit);
        }
        if pressed(KeyboardShortcut::new(
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::Slash,
        )) || pressed(ctrl(Key::Questionmark))
        {
            commands.push(Command::OpenDialog(Dialog::KeyboardShortcuts));
        }
        for (k, page) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4]
            .into_iter()
            .zip(MainPage::ALL)
        {
            if pressed(ctrl(k)) || pressed(alt(k)) {
                self.set_page(page);
            }
        }
        // Leave Ctrl+A, Ctrl+X, Delete, etc. to TextEdit, but keep global tab navigation.
        if filter_editing {
            return;
        }
        if !filter_open && pressed(ctrl(Key::A)) {
            commands.push(Command::OpenDialog(Dialog::AboutSystem));
        }
        if pressed(KeyboardShortcut::new(Modifiers::NONE, Key::F5)) {
            commands.push(Command::RefreshNow);
        }
        if pressed(KeyboardShortcut::new(Modifiers::NONE, Key::F12)) {
            self.show_overlay = !self.show_overlay;
        }

        match self.page {
            MainPage::Performance => {
                if pressed(ctrl(Key::M)) {
                    commands.push(Command::ToggleSummaryMode);
                }
                if pressed(ctrl(Key::C))
                    && let Some(text) = self.perf.data_summary()
                {
                    commands.push(Command::CopyText(text));
                }
                let keys = [
                    Key::F1,
                    Key::F2,
                    Key::F3,
                    Key::F4,
                    Key::F5,
                    Key::F6,
                    Key::F7,
                    Key::F8,
                ];
                for (n, k) in keys.into_iter().enumerate() {
                    if pressed(KeyboardShortcut::new(Modifiers::NONE, k)) {
                        self.perf.select_nth_shown(n, &mut self.config);
                    }
                }
            }
            MainPage::Services => {
                // Service rows are projected by ServicesView, not the legacy TableView
                // selection. Never act while search or another dialog owns input.
                if filter_open || self.config.window_fewer_details {
                    return;
                }
                // Native egui maps Ctrl+X and the dedicated Cut key to the same
                // clipboard event. Keep Cut as text input; Ctrl+E is service Stop.
                let stop = pressed(ctrl(Key::E));
                let restart = pressed(ctrl(Key::R));
                let start = pressed(ctrl(Key::S));
                let details = pressed(ctrl(Key::I));
                if !stop && !restart && !start && !details {
                    return;
                }
                let Some((key, id, running)) = self.services_view.selected_service() else {
                    return;
                };
                // Reconcile the precise scope/key with the current source table.
                if !self.services.node(key).is_some_and(|node| {
                    node.kind == mc_core::table::RowKind::Service
                        && node
                            .service
                            .as_ref()
                            .is_some_and(|service| service.id == id && service.running == running)
                }) || self.services.service_target(id).is_none()
                {
                    return;
                }
                if stop && running {
                    commands.push(Command::Magpie(Request::StopService(id)));
                } else if restart && running {
                    commands.push(Command::Magpie(Request::RestartService(id)));
                } else if start && !running {
                    commands.push(Command::Magpie(Request::StartService(id)));
                } else if details {
                    commands.push(Command::OpenDialog(Dialog::ServiceDetails(key.into())));
                }
            }
            MainPage::Processes | MainPage::Details => {
                // Global actions normally use raw TableView selection before the filtered rows
                // have been reconciled. Use the filtered rows' own actions instead.
                if filter_open {
                    return;
                }
                let table = &mut self.apps;
                if pressed(KeyboardShortcut::new(Modifiers::NONE, Key::Delete)) {
                    commands.extend(table.process_action(Request::TerminateProcesses));
                }
                if pressed(ctrl(Key::L)) {
                    table.collapse_all();
                }
                if pressed(ctrl(Key::E)) {
                    commands.extend(table.process_action(Request::TerminateProcesses));
                    commands.extend(table.service_action(Request::StopService));
                }
                if pressed(ctrl(Key::X)) {
                    commands.extend(table.process_action(Request::KillProcesses));
                    commands.extend(table.service_action(Request::StopService));
                }
                if pressed(ctrl(Key::I))
                    && let Some(node) = table.selected_node()
                    && node.kind != mc_core::table::RowKind::OutsideMemory
                    && node.key != mc_core::table::SYSTEM_SECTION_KEY
                {
                    let dialog = if node.service.is_some()
                        && node.kind == mc_core::table::RowKind::Service
                    {
                        Dialog::ServiceDetails(node.key.clone())
                    } else {
                        Dialog::ProcessDetails(node.key.clone())
                    };
                    commands.push(Command::OpenDialog(dialog));
                }
            }
        }
    }

    fn menu(&mut self, ui: &mut Ui, index: usize, commands: &mut Vec<Command>) {
        match index {
            0 => {
                if menu::item(ui, &i18n("Run new task"), "", true) && self.run_task.is_none() {
                    self.run_task = Some(String::new());
                    self.focus_run_task = true;
                }
                menu::separator(ui);
                if menu::item(ui, &i18n("Exit"), "", true) {
                    commands.push(Command::Quit);
                }
            }
            1 => {
                let viewport = self.always_on_top.mode == AlwaysOnTopMode::Viewport;
                let checked = if viewport {
                    self.config.window_always_on_top
                } else {
                    self.always_on_top.actual.unwrap_or(false)
                };
                let enabled = viewport || self.always_on_top.enabled();
                // Own addition: explain pending/unavailable state even on a disabled menu row.
                let reason = if self.always_on_top.pending() {
                    Some(i18n(
                        "Waiting for the window manager to confirm always on top.",
                    ))
                } else {
                    self.always_on_top.error.map(|error| match error {
                        AlwaysOnTopError::Unavailable => {
                            i18n("Always on top is unavailable on this desktop.")
                        }
                        AlwaysOnTopError::NotFound => {
                            i18n("The window manager could not find the Task Manager window.")
                        }
                        AlwaysOnTopError::Ambiguous => {
                            i18n("The window manager could not identify a unique Task Manager window.")
                        }
                        AlwaysOnTopError::Rejected => {
                            i18n("The window manager did not apply the requested always-on-top state.")
                        }
                        AlwaysOnTopError::TimedOut => {
                            i18n("The window manager did not confirm always on top in time.")
                        }
                        AlwaysOnTopError::Failed => {
                            i18n("Could not communicate with the window manager to set always on top.")
                        }
                        AlwaysOnTopError::Cleanup => {
                            i18n("Could not remove the window manager script. Further always-on-top changes are disabled.")
                        }
                    })
                };
                if menu::check_enabled(
                    ui,
                    &i18n("Always on top"),
                    checked,
                    enabled,
                    reason.as_deref(),
                ) {
                    commands.push(Command::SetAlwaysOnTop(!checked));
                }
                menu::separator(ui);
                if menu::item(ui, &i18n("Language…"), "", self.language_loader.is_some()) {
                    self.language_search = Some(String::new());
                }
                menu::submenu(ui, &i18n("Keyboard Shortcuts"), |ui| {
                    let current = [
                        self.config.launch_ctrl_shift_escape,
                        self.config.launch_ctrl_alt_delete,
                    ];
                    for (index, label) in ["Ctrl+Shift+Esc", "Ctrl+Alt+Delete"].iter().enumerate() {
                        if menu::check_enabled(
                            ui,
                            label,
                            current[index],
                            !self.launch_pending,
                            Some(&self.launch_status.text()),
                        ) {
                            let mut next = current;
                            next[index] = !next[index];
                            commands.push(Command::SetLaunchShortcuts(next));
                        }
                    }
                    menu::separator(ui);
                    if menu::item(ui, &i18n("Show Keyboard Shortcuts"), "Ctrl+?", true) {
                        commands.push(Command::OpenDialog(Dialog::KeyboardShortcuts));
                    }
                });
                if menu::check_enabled(
                    ui,
                    &i18n("Extended hardware monitoring"),
                    self.config.extended_hardware_monitoring,
                    self.hardware_pending.is_none(),
                    Some(&self.hardware_status.text()),
                ) {
                    commands.push(Command::SetHardwareAccess(
                        !self.config.extended_hardware_monitoring,
                    ));
                }
                if menu::item(
                    ui,
                    &i18n("Install hardware monitoring service…"),
                    "",
                    self.hardware_pending.is_none(),
                ) {
                    commands.push(Command::InstallHardwareService);
                }
                menu::separator(ui);
                if menu::item(
                    ui,
                    &mc_core::i18n::i18n_f("About {}", &[crate::APP_NAME]),
                    "",
                    true,
                ) {
                    commands.push(Command::OpenDialog(Dialog::About));
                }
            }
            _ => {
                if self.can_filter_table() {
                    if menu::item(ui, &i18n("Search"), "Ctrl+F", true) {
                        self.open_table_filter();
                        ui.ctx().request_repaint();
                    }
                    menu::separator(ui);
                }
                menu::submenu(ui, &i18n("Theme"), |ui| {
                    use mc_core::config::Theme;
                    for (label, theme) in [
                        (n_("Light"), Theme::Light),
                        (n_("Dark"), Theme::Dark),
                        (n_("System"), Theme::System),
                    ] {
                        if menu::radio(ui, &i18n(label), self.config.theme == theme) {
                            self.config.theme = theme;
                        }
                    }
                });
                menu::separator(ui);
                if menu::item(ui, &i18n("Refresh now"), "F5", true) {
                    commands.push(Command::RefreshNow);
                }
                menu::separator(ui);
                if menu::check(
                    ui,
                    &i18n("Group by type"),
                    self.config.apps_page_group_by_type,
                ) {
                    self.config.apps_page_group_by_type = !self.config.apps_page_group_by_type;
                }
                let can_expand = self.table_filter_query().is_none();
                if menu::item(ui, &i18n("Expand all"), "", can_expand) {
                    self.apps.expand_all();
                }
                if menu::item(ui, &i18n("Collapse all"), "Ctrl+L", can_expand) {
                    self.apps.collapse_all();
                }
                menu::separator(ui);
                // Own addition: Docker, bridge, veth and Multipass adapters (hidden by default)
                if menu::check(
                    ui,
                    &i18n("Show virtual network adapters"),
                    self.config.performance_show_network_virtual,
                ) {
                    self.config.performance_show_network_virtual =
                        !self.config.performance_show_network_virtual;
                }
                // Own addition: Cooling fan glyphs turn with their RPM
                if menu::check(
                    ui,
                    &i18n("Animate fans"),
                    self.config.performance_animate_fans,
                ) {
                    self.config.performance_animate_fans = !self.config.performance_animate_fans;
                }
                menu::separator(ui);
                menu::submenu(ui, &i18n("Update speed"), |ui| {
                    for (label, interval) in [(n_("High"), 10), (n_("Normal"), 20), (n_("Low"), 80)]
                    {
                        let selected = !self.config.app_update_paused
                            && self.config.app_update_interval == interval;
                        if menu::radio(ui, &i18n(label), selected) {
                            self.config.app_update_interval = interval;
                            self.config.app_update_paused = false;
                        }
                    }
                    if menu::radio(ui, &i18n("Paused"), self.config.app_update_paused) {
                        self.config.app_update_paused = true;
                    }
                });
            }
        }
    }

    /// Switches between the full window and the compact "Fewer details" app list; the full
    /// window size is restored when leaving compact mode.
    fn toggle_fewer_details(&mut self, ctx: &Context) {
        self.close_table_filter();
        self.config.window_fewer_details = !self.config.window_fewer_details;
        let size = if self.config.window_fewer_details {
            egui::Vec2::from(metrics::COMPACT_WINDOW_SIZE)
        } else {
            self.return_to_normal_size(ctx)
        };
        // The full layout needs a larger minimum than the compact app list
        let min = if self.config.window_fewer_details {
            metrics::COMPACT_MIN_SIZE
        } else {
            metrics::MIN_WINDOW_SIZE
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min.into()));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    /// File → Run new task: Win32-style "Create new task" dialog.
    fn run_task_dialog(&mut self, ctx: &Context, commands: &mut Vec<Command>) {
        let keyboard_owned = self.run_task_owns_keyboard(ctx);
        let field_owned = ctx.memory(|m| m.has_focus(egui::Id::new("run-task-field")));
        let Some(text) = self.run_task.as_mut() else {
            return;
        };
        let mut text_left = 0.;
        let mut entered = false;
        let mut text_focused = false;
        let focus_on_open = std::mem::take(&mut self.focus_run_task);
        let mut ok = false;
        let mut cancel = false;
        let title = i18n("Create new task");
        let logo = self
            .icons
            .app_logo(ctx, metrics::DIALOG_ICON)
            .map(|texture| texture.id());
        let filled = !text.trim().is_empty();
        let open = dialog::window(
            ctx,
            egui::Id::new("run-task"),
            &title,
            |ui| {
                ui.horizontal(|ui| {
                    if let Some(texture) = logo {
                        ui.image((texture, egui::Vec2::splat(metrics::DIALOG_ICON)));
                    }
                    ui.add_space(8.);
                    text_left = ui.cursor().left();
                    ui.add(
                        egui::Label::new(i18n(
                            "Type the name of a program and Task Manager will start it.",
                        ))
                        .wrap(),
                    );
                });
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    ui.label(i18n("Open:"));
                    // The field starts below the text, a longer label moves it
                    ui.add_space((text_left - ui.cursor().left()).max(0.));
                    let edit = dialog::text_field(
                        ui,
                        egui::TextEdit::singleline(text).id(egui::Id::new("run-task-field")),
                    );
                    if focus_on_open {
                        edit.request_focus();
                    }
                    text_focused = edit.has_focus() || edit.lost_focus();
                    // lost_focus also reports deferred focus loss. Enter in
                    // the main window (or an outside click in the same pass)
                    // is not permission to run the command.
                    let outside_pointer = ui.input(|i| {
                        (i.pointer.any_pressed() || i.pointer.any_click())
                            && i.pointer
                                .interact_pos()
                                .is_some_and(|p| !edit.rect.contains(p))
                    });
                    entered = field_owned
                        && edit.lost_focus()
                        && !outside_pointer
                        && dialog::consume_initial_key(ui.ctx(), Key::Enter);
                });
            },
            |ui| {
                cancel = dialog::button(ui, &i18n("Cancel"), true, false).clicked();
                ok = dialog::button(ui, &i18n("OK"), filled, true).clicked();
            },
        );
        if cancel
            || !open
            || ((text_focused || keyboard_owned) && dialog::consume_initial_key(ctx, Key::Escape))
        {
            self.run_task = None;
        } else if (entered || ok) && !text.trim().is_empty() {
            commands.push(Command::RunTask(text.trim().to_owned()));
            self.run_task = None;
        }
    }

    fn language_dialog(&mut self, ctx: &Context) {
        let Some(search) = &mut self.language_search else {
            return;
        };
        let installing_fonts = self.language_stage.is_some();
        let pending = self.language_pending.map(|(_, choice)| choice);
        let selected = pending.unwrap_or_else(|| LocaleChoice::from_id(&self.config.language));
        let mut notices = Vec::new();
        if pending.is_some() {
            notices.push(i18n("Applying language…"));
        } else if self.language_unavailable {
            notices.push(i18n(
                "The selected translation is unavailable; English is shown.",
            ));
        }
        if self.language_font_missing && pending.is_none() {
            let warning = n_(
                "A font for the selected language was not found. Some characters may be missing.",
            );
            let translated = i18n(warning);
            if translated != warning {
                notices.push(translated);
            }
            notices.push(warning.to_owned());
        }
        let dialog = crate::win10::language_picker::show(
            ctx,
            search,
            &self.language_fonts,
            selected,
            installing_fonts,
            &notices,
        );
        if let Some(choice) = dialog.chosen
            && (choice != selected || self.language_unavailable)
        {
            self.request_language(choice);
            ctx.request_repaint_after(Duration::from_millis(1));
        }
        if dialog.close {
            self.language_search = None;
        }
    }

    /// State of the extended hardware monitoring and what can be done about it.
    fn hardware_dialog(&mut self, ctx: &Context, commands: &mut Vec<Command>) {
        if !self.hardware_notice {
            return;
        }
        let pending = self.hardware_pending.is_some();
        let state = &self.hardware_state;
        let status = self.hardware_status.text();
        let mode = match state.mode {
            mc_magpie::HardwareMode::Off => i18n("Off"),
            mc_magpie::HardwareMode::Temporary => i18n("Temporary"),
            mc_magpie::HardwareMode::Persistent => i18n("Persistent"),
        };
        let grant = match state.grant {
            mc_magpie::HardwareGrant::Absent => i18n("Revoked"),
            mc_magpie::HardwareGrant::Present => i18n("Granted"),
            mc_magpie::HardwareGrant::Unconfirmed => i18n("Unconfirmed"),
        };
        let rows = [(i18n("Access"), mode), (i18n("Permanent grant"), grant)];
        let can_retry = !pending && !state.sampling;
        let can_revoke = !pending && state.grant != mc_magpie::HardwareGrant::Absent;
        let sampling = i18n(if state.sampling {
            "Sampling active"
        } else {
            "Sampling unavailable or locally stopped"
        });
        let mut access = None;
        let mut close = false;
        let mut install = false;
        let content = |ui: &mut Ui| {
            if pending || !status.is_empty() {
                ui.horizontal_top(|ui| {
                    if pending {
                        ui.spinner();
                    }
                    ui.add(egui::Label::new(status).wrap());
                });
                dialog::separator(ui);
            }
            let label_width = rows
                .iter()
                .map(|(label, _)| dialog::label_width(ui, label))
                .fold(0., f32::max);
            for (label, value) in &rows {
                dialog::property(ui, label_width, label, value, None);
            }
            ui.label(sampling);
            if pending || can_retry || can_revoke {
                ui.add_space(4.);
                ui.horizontal_wrapped(|ui| {
                    dialog::light_buttons(ui);
                    if can_retry
                        && dialog::button(ui, &i18n("Retry hardware access…"), true, false)
                            .clicked()
                    {
                        access = Some(Command::SetHardwareAccess(true));
                    }
                    if can_revoke
                        && dialog::button(ui, &i18n("Revoke permanent access"), true, false)
                            .clicked()
                    {
                        access = Some(Command::SetHardwareAccess(false));
                    }
                    if pending
                        && dialog::button(ui, &i18n("Cancel operation"), true, false).clicked()
                    {
                        access = Some(Command::CancelHardware);
                    }
                });
            }
            dialog::separator(ui);
            dialog::caption(
                ui,
                i18n(
                    "Without an installed service, the helper runs only until Task Manager closes. Install the service for persistent access across restarts.",
                ),
            );
            dialog::caption(
                ui,
                i18n(
                    "Without an installed helper, authorization runs administrator code embedded in this build. Installed-helper authorization does not fall back after denial.",
                ),
            );
        };
        let open = dialog::modal(
            ctx,
            egui::Id::new("hardware-monitoring-status"),
            &i18n("Extended hardware monitoring"),
            |ui| dialog::scroll(ui, content),
            |ui| {
                close = dialog::button(ui, &i18n("Close"), true, true).clicked();
                install = dialog::button(ui, &i18n("Install service…"), !pending, false).clicked();
            },
        );
        self.hardware_notice = open
            && !close
            && !dialog::default_pressed(ctx, egui::Id::new("hardware-monitoring-status"));
        if self.hardware_notice {
            commands.extend(access);
            if install {
                commands.push(Command::InstallHardwareService);
            }
        }
    }

    /// Draws the whole window.
    pub fn ui(&mut self, ui: &mut Ui) {
        self.awaiting_ui = false;
        // A compositor can briefly deliver a smaller-than-compact-minimum surface
        // during output removal, suspend, or mode changes. It is not a usable
        // window: don't construct inverted UI rectangles or process stale clicks.
        // Keep dialog/configuration state; an ordinary resize/expose resumes UI.
        let size = ui.ctx().content_rect().size();
        // Tolerate compositor rounding by up to two logical points at the minimum.
        if !size.is_finite()
            || size.x < metrics::COMPACT_MIN_SIZE[0] - 2.
            || size.y < metrics::COMPACT_MIN_SIZE[1] - 2.
        {
            self.set_reduced(true);
            // The input/render guard must not bypass geometry lifecycle: an
            // invalid configure clears any unsettled normal-size candidate.
            self.update_window_geometry(ui.ctx());
            return;
        }
        // Eframe can paint a minimized window (e.g. to process its viewport
        // commands). Such a pass does not mean the user can see it again.
        self.set_reduced(Self::explicitly_hidden(ui.ctx()));
        let _profile = Span::new(Phase::Ui);
        let started = Instant::now();
        let ctx = ui.ctx().clone();

        let frame = ctx.cumulative_frame_nr();
        self.service_impact.begin_frame(frame);
        let owner_at_start = self.modal_owner();
        let fenced = self.modal_fenced(&ctx);
        if fenced {
            self.modal_fence_frame = Some(frame);
            egui::Popup::close_all(&ctx);
        }
        let mut commands = vec![];
        self.shortcuts(&ctx, &mut commands);
        // Ctrl+F focuses before this pass's text events. The View menu opens later in
        // the pass, so its click is finished by the time we give the new field focus.
        if !fenced && std::mem::take(&mut self.focus_table_filter) {
            ctx.memory_mut(|m| m.request_focus(Self::table_filter_id()));
        }

        // The whole viewport is the window (client-side decorations); ignore parent margins
        let window = ctx.content_rect();
        let mut root = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(window)
                .layout(Layout::top_down(Align::Min)),
        );
        root.set_clip_rect(window);
        if fenced {
            // Modal layers in egui are effective only from the next pass.
            // Disable already-registered controls immediately, without dimming.
            root.visuals_mut().disabled_alpha = 1.;
            root.disable();
        }
        let ui = &mut root;
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        chrome::window_background(ui, window, !maximized);
        let compact = self.config.window_fewer_details;
        let graph_summary = self.page == MainPage::Performance && self.perf.summary_mode;
        if !graph_summary && chrome::title_bar(ui, window, crate::APP_NAME, maximized) {
            let now = ctx.input(|i| i.time);
            self.maximize_intent = Some((!maximized, now + 2.));
            self.geometry.user_mode_change(now);
        }
        if !compact && !graph_summary {
            let menus = [i18n("File"), i18n("Options"), i18n("View")];
            chrome::menu_bar(ui, window, &menus, |ui, index| {
                self.menu(ui, index, &mut commands)
            });

            let labels: Vec<String> = MainPage::ALL.iter().map(|p| p.label()).collect();
            let selected = MainPage::ALL
                .iter()
                .position(|p| *p == self.page)
                .unwrap_or(0);
            // Applied before the footer and the content are drawn: this pass shows the new page
            if let Some(index) = chrome::tabs(ui, window, &labels, selected) {
                self.set_page(MainPage::ALL[index]);
            }
        }

        let line_y = if graph_summary {
            window.bottom() - 1.
        } else {
            chrome::footer_line(ui, window, compact || self.page != MainPage::Performance)
        };
        let expanded = !self.config.window_fewer_details;
        let toggle = if expanded {
            i18n("Fewer details")
        } else {
            i18n("More details")
        };
        if !graph_summary && chrome::details_toggle(ui, window, line_y, &toggle, expanded).clicked()
        {
            self.toggle_fewer_details(&ctx);
        }
        if !compact && self.page == MainPage::Details {
            let pid = self.details.selected_pid();
            if chrome::footer_button(ui, window, line_y, &i18n("End task"), pid.is_some()).clicked()
                && let Some(pid) = pid
            {
                commands.push(Command::Magpie(Request::TerminateProcesses(vec![pid])));
            }
        }

        let content_top = if graph_summary {
            1.
        } else if compact {
            metrics::TITLE_BOTTOM + 1.
        } else {
            metrics::CONTENT_TOP
        };
        let content = egui::Rect::from_min_max(
            egui::pos2(window.left() + 1., window.top() + content_top),
            egui::pos2(window.right() - 1., line_y),
        );
        let content = if self.can_filter_table() {
            self.draw_table_filter(ui, content)
        } else {
            content
        };
        let filter = self
            .table_filter
            .as_deref()
            .map(str::trim)
            .filter(|query| !query.is_empty());
        let mut cx = Cx {
            icons: &mut self.icons,
            config: &mut self.config,
            commands: &mut commands,
        };
        match self.page {
            _ if compact => {
                let _profile = Span::new(Phase::ProcessesDraw);
                self.processes
                    .compact_ui(ui, &mut cx, &mut self.apps, content);
            }
            MainPage::Processes => {
                let _profile = Span::new(Phase::ProcessesDraw);
                self.processes
                    .ui(ui, &mut cx, &mut self.apps, content, filter);
            }
            MainPage::Performance => {
                let _profile = Span::new(Phase::PerformanceDraw);
                self.performance.ui(ui, &mut cx, &mut self.perf, content);
            }
            MainPage::Details => {
                let _profile = Span::new(Phase::DetailsDraw);
                self.details.ui(ui, &mut cx, content);
            }
            MainPage::Services => {
                let _profile = Span::new(Phase::ServicesDraw);
                self.services_view.ui(ui, &mut cx, content, filter);
            }
        }

        // The views must reconcile a changed filter before exposing selection-based actions.
        if compact || self.page == MainPage::Processes {
            let enabled = self.apps.can_process_action()
                && (filter.is_none()
                    || self
                        .apps
                        .selected_node()
                        .is_some_and(|node| node.kind == mc_core::table::RowKind::Process));
            if chrome::footer_button(ui, window, line_y, &i18n("End task"), enabled).clicked() {
                commands.extend(self.apps.process_action(Request::TerminateProcesses));
            }
        }

        if !fenced
            && !maximized
            && chrome::resize_edges(ui, window)
            && !self.config.window_fewer_details
            && !self.perf.summary_mode
        {
            self.geometry
                .user_resize(window.size(), ctx.input(|i| i.time));
        }

        let owner = owner_at_start.or_else(|| self.modal_owner());
        if owner.is_some() || fenced {
            self.modal_fence_frame = Some(frame);
            // No dispatch from the main window on the opening or closing frame.
            // The one exception is the SPD read associated with opening its
            // memory-module dialog; it is not an unrelated background action.
            commands.retain(|command| {
                owner_at_start.is_none()
                    && owner == Some(ModalOwner::Memory)
                    && matches!(command, Command::ReadSpd)
            });
        }
        {
            let _profile = Span::new(Phase::DialogsDraw);
            match owner {
                Some(ModalOwner::Fatal) => {
                    if let Some(message) = self.fatal.clone() {
                        crate::dialogs::fatal_dialog(&ctx, &message, &mut commands);
                    }
                }
                Some(ModalOwner::Service) => {
                    let services = &self.services;
                    if let Some(action) = self
                        .service_impact
                        .ui(&ctx, |id| services.service_target(id))
                        && !self.magpie.send(action)
                    {
                        self.service_impact.rejected();
                    }
                }
                Some(ModalOwner::Hardware) => self.hardware_dialog(&ctx, &mut commands),
                Some(ModalOwner::Language) => self.language_dialog(&ctx),
                Some(ModalOwner::Memory) => {
                    if let Some(index) = self.memory_modal_index() {
                        self.perf.devices[index].modal_ui(&ctx);
                    }
                }
                Some(ModalOwner::Dialogs) | None => {
                    if owner.is_some() || !fenced {
                        let mut cx = Cx {
                            icons: &mut self.icons,
                            config: &mut self.config,
                            commands: &mut commands,
                        };
                        self.dialogs
                            .ui(&ctx, &mut cx, &self.apps, &self.services, owner.is_some());
                        if owner.is_none() {
                            self.run_task_dialog(&ctx, &mut commands);
                        }
                    }
                }
            }
        }
        // A command which opens a modal owns that input frame too; if there
        // were simultaneous shortcuts, don't dispatch other queued actions.
        if owner.is_none()
            && let Some(index) = commands.iter().position(|command| match command {
                Command::OpenDialog(dialog) => !matches!(dialog, Dialog::ProcessDetails(_)),
                Command::Magpie(Request::StopService(_) | Request::RestartService(_))
                | Command::SetHardwareAccess(_)
                | Command::InstallHardwareService => true,
                _ => false,
            })
        {
            let opener = commands.swap_remove(index);
            commands.clear();
            commands.push(opener);
        }
        for command in commands {
            self.execute(&ctx, command);
            if owner.is_none() && self.modal_owner().is_some() {
                self.modal_fence_frame = Some(frame);
                break;
            }
        }
        let next_owner = self.modal_owner();
        if (owner.is_some() && next_owner.is_none()) || (fenced && owner_at_start.is_none()) {
            ctx.request_repaint();
        }
        self.last_modal_owner = next_owner;
        self.update_window_geometry(&ctx);

        if let Some((from, at)) = self.page_switch.take() {
            log::debug!(
                target: "TaskManager::Latency",
                "page {from:?} -> {:?}: switch to end of pass {:.2} ms, whole pass {:.2} ms",
                self.page,
                at.elapsed().as_secs_f64() * 1000.,
                started.elapsed().as_secs_f64() * 1000.,
            );
        }
        self.stats.record(started.elapsed().as_secs_f32() * 1000.);
        self.stats.frames = ctx.cumulative_frame_nr();
        if ctx.current_pass_index() == 0 {
            for cause in ctx.repaint_causes() {
                *self
                    .stats
                    .repaint_causes
                    .entry(cause.to_string())
                    .or_default() += 1;
            }
        }
        if self.show_overlay {
            self.overlay(&ctx);
        }
    }

    fn overlay(&self, ctx: &Context) {
        let (p50, p95) = self.stats.percentiles();
        let (published, dropped) = self.magpie.readings_stats();
        egui::Area::new(egui::Id::new("perf-overlay"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-8., -8.))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "UI pass p50/p95: {p50:.2}/{p95:.2} ms\nframes: {} (passes {})\nreadings: {} applied, {published} published, {dropped} dropped",
                            self.stats.frames, self.stats.passes, self.stats.readings_applied
                        ))
                        .monospace(),
                    );
                });
            });
    }
}

/// Starts `command` through `sh -c`, detached, from a helper thread; failures are only logged.
fn run_task(command: String) {
    let _ = std::thread::Builder::new()
        .name("mc-run-task".into())
        .spawn(move || {
            let child = std::process::Command::new("sh")
                .arg("-c")
                .arg(&command)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match child {
                // Reap the process when it exits so it does not linger as a zombie
                Ok(mut child) => {
                    let _ = child.wait();
                }
                Err(e) => {
                    log::warn!(target: "TaskManager::RunTask", "Failed to run '{command}': {e}")
                }
            }
        });
}

fn open_network_settings(wireless: bool) {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let (program, args): (&str, Vec<&str>) = if desktop.contains("KDE") {
        ("systemsettings", vec!["kcm_networkmanagement"])
    } else {
        (
            "gnome-control-center",
            vec![if wireless { "wifi" } else { "network" }],
        )
    };
    // Spawned off the UI thread; failures are only logged
    let program = program.to_owned();
    let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
    let _ = std::thread::Builder::new()
        .name("mc-spawn".into())
        .spawn(move || {
            if let Err(e) = std::process::Command::new(&program).args(&args).spawn() {
                log::warn!(target: "TaskManager::Network", "Failed to open network settings: {e}");
            }
        });
}

#[cfg(test)]
mod tests {
    use egui::{Event, PointerButton, Pos2, RawInput, Rect, vec2};

    use super::*;

    const STARTUP_DISK: &str = "disk-nvme0n1";

    fn readings_app(ctx: &Context, paused: bool) -> App {
        App::new(
            ctx,
            AppOptions {
                source: DataSource::Fixture(vec![], HashMap::new()),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config {
                    app_update_paused: paused,
                    performance_selected_page: STARTUP_DISK.into(),
                    ..Default::default()
                }),
                always_on_top_mode: AlwaysOnTopMode::Viewport,
            },
        )
    }

    #[test]
    fn logic_only_wayland_frames_reduce_app_scans_and_paint_restores_them() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, false);
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .focused = Some(false);
        let paint = |app: &mut App| {
            ctx.run_ui(input.clone(), |ui| {
                app.logic(ui.ctx());
                app.ui(ui);
            })
            .textures_delta
            .clear();
        };
        paint(&mut app);
        paint(&mut app);
        assert!(!app.reduced);
        for _ in 0..2 {
            let _ = ctx.run_logic(&input, |ctx| app.logic(ctx));
        }
        assert!(app.reduced);
        paint(&mut app);
        assert!(!app.reduced);
    }

    #[test]
    fn full_passes_while_minimized_do_not_reenable_app_scans() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, false);
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.focused = Some(false);
        viewport.minimized = Some(true);
        for _ in 0..2 {
            ctx.run_ui(input.clone(), |ui| {
                app.logic(ui.ctx());
                app.ui(ui);
            })
            .textures_delta
            .clear();
            assert!(app.reduced);
        }
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .minimized = Some(false);
        ctx.run_ui(input, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        })
        .textures_delta
        .clear();
        assert!(!app.reduced);
    }

    #[test]
    fn pr26_tiny_viewport_invalidates_unsettled_normal_geometry() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 8, MainPage::Processes);
        let preferred = vec2(1030., 705.);
        let configured = vec2(900., 600.);
        let frame = |app: &mut App, time: f64, size: egui::Vec2| {
            // Deliberately omit a native minimized flag or output event: a
            // compositor can configure a tiny visible surface during a wake.
            let mut output = ctx.run_ui(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| app.ui(ui),
            );
            output.textures_delta.clear();
        };
        frame(&mut app, 1., preferred);
        frame(&mut app, 1.1, configured);
        assert_eq!(app.preferred_window_size(), preferred);
        frame(&mut app, 1.2, vec2(1., 1.));
        assert!(app.reduced);
        frame(&mut app, 1.5, configured);
        assert_eq!(
            app.preferred_window_size(),
            preferred,
            "a tiny configure must invalidate an old unconfirmed candidate",
        );
        // A genuinely stable normal configure is still saved after a fresh
        // quiet interval: do not make the protection permanently sticky.
        frame(&mut app, 1.9, configured);
        assert_eq!(app.preferred_window_size(), configured);
    }

    #[test]
    fn transient_tiny_viewports_keep_dialog_state_without_running_actions() {
        for ppp in [1., 1.25, 1.5, 2.] {
            let ctx = Context::default();
            ctx.set_pixels_per_point(ppp);
            let mut app = switching_app(&ctx, 8, MainPage::Processes);
            app.language_search = Some("Japanese".into());
            let mut normal = pass(&ctx, &mut app, Vec::new());
            for _ in 0..3 {
                normal = pass(&ctx, &mut app, Vec::new());
            }
            assert!(shows(&normal, "Language"), "normal viewport at {ppp}");
            for size in [
                vec2(1., 1.),
                vec2(0., 0.),
                vec2(100., 80.),
                vec2(295., 235.),
                vec2(100., 540.),
            ] {
                let mut output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        events: vec![Event::Key {
                            key: Key::Escape,
                            physical_key: Some(Key::Escape),
                            pressed: true,
                            repeat: false,
                            modifiers: Modifiers::NONE,
                        }],
                        ..Default::default()
                    },
                    |ui| app.ui(ui),
                );
                output.textures_delta.clear();
                assert!(app.reduced, "not reduced: {size:?}, {ppp}");
                assert_eq!(
                    app.language_search.as_deref(),
                    Some("Japanese"),
                    "tiny transitional viewport dismissed a dialog: {size:?}, {ppp}"
                );
                assert!(!shows(&output, "Language"), "tiny viewport was rendered");
            }
            let mut restored = pass(&ctx, &mut app, Vec::new());
            for _ in 0..3 {
                restored = pass(&ctx, &mut app, Vec::new());
            }
            assert!(!app.reduced);
            assert_eq!(app.language_search.as_deref(), Some("Japanese"));
            assert!(
                shows(&restored, "Language"),
                "modal did not resume at {ppp}"
            );
        }
    }

    // Reproducible, bounded event/geometry stress. No clicks, Enter, real process,
    // service, eject or hardware requests; synthetic data only.
    #[test]
    fn dialog_viewport_input_stress_remains_recoverable() {
        for seed in [1_u64, 0x7f4a7c15, 0xdee2cafe] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 64, MainPage::Processes);
            let mut rng = seed;
            let mut random = || {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                (rng >> 32) as usize
            };
            for frame in 0..96 {
                if frame % 3 == 0 {
                    match random() % 6 {
                        0 => app.open_dialog_for_test(Some(Dialog::About)),
                        1 => app.open_dialog_for_test(Some(Dialog::AboutSystem)),
                        2 => app.open_dialog_for_test(Some(Dialog::KeyboardShortcuts)),
                        3 => app.open_dialog_for_test(Some(Dialog::ProcessDetails(
                            "apps/hlocal/aorg.example.Editor".into(),
                        ))),
                        4 => app.open_language_dialog_for_test(),
                        _ => app.run_task = Some(String::new()),
                    }
                }
                let size = [
                    vec2(1030., 705.),
                    vec2(760., 540.),
                    vec2(300., 240.),
                    vec2(640., 420.),
                    vec2(1., 1.),
                    vec2(0., 0.),
                    vec2(1200., 800.),
                ][random() % 7];
                let ppp = [0.5, 1., 1.25, 1.5, 2., 2.5][random() % 6];
                ctx.set_pixels_per_point(ppp);
                let mut events = vec![Event::PointerMoved(Pos2::new(
                    (random() % 1200) as f32,
                    (random() % 800) as f32,
                ))];
                match random() % 4 {
                    0 => events.push(Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0., if random() % 2 == 0 { 125. } else { -125. }),
                        phase: egui::TouchPhase::Move,
                        modifiers: Modifiers::NONE,
                    }),
                    1 | 2 => {
                        let key = if random() % 2 == 0 {
                            Key::Escape
                        } else {
                            Key::Tab
                        };
                        for pressed in [true, false] {
                            events.push(Event::Key {
                                key,
                                physical_key: Some(key),
                                pressed,
                                repeat: false,
                                modifiers: Modifiers::NONE,
                            });
                        }
                    }
                    _ => events.push(Event::PointerGone),
                }
                let mut output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        events,
                        ..Default::default()
                    },
                    |ui| app.ui(ui),
                );
                output.textures_delta.clear();
            }
            // Recover a normal viewport and explicitly open a non-destructive
            // modal again. This tests that geometry and modal state don't freeze.
            app.dialogs = Dialogs::default();
            app.language_search = None;
            app.run_task = None;
            ctx.set_pixels_per_point(1.);
            app.open_dialog_for_test(Some(Dialog::About));
            let mut output = pass(&ctx, &mut app, Vec::new());
            for _ in 0..4 {
                output = pass(&ctx, &mut app, Vec::new());
            }
            assert!(
                shows(&output, "Based on Mission Center"),
                "unrecoverable seed {seed}"
            );
        }
    }

    fn pending_readings(step: usize) -> Readings {
        let mut readings = mc_magpie::synthetic_readings(step, 1);
        readings.inventories_pending = true;
        readings.disks_info.clear();
        readings.gpus.clear();
        readings
    }

    fn language_fixture(path: &std::path::Path) {
        // Tiny version-zero little-endian MO with sorted keys; the genuine
        // gettext::Catalog parser, not a mock translation lookup.
        let messages = [
            (
                "",
                "Content-Type: text/plain; charset=UTF-8\nPlural-Forms: nplurals=2; plural=n != 1;\n",
            ),
            ("Apps", "Anwendungen"),
            ("CPU", "Prozessor"),
            ("Control groups", "Kontrollgruppen"),
            ("Memory", "Arbeitsspeicher"),
            ("Processes", "Prozesse"),
            ("Unknown", "Unbekannt"),
        ];
        let count = messages.len() as u32;
        let mut bytes = vec![];
        for value in [0x950412deu32, 0, count, 28, 28 + count * 8, 0, 0] {
            bytes.extend(value.to_le_bytes());
        }
        let mut strings = vec![];
        for translated in [false, true] {
            for (source, target) in messages {
                let text = if translated { target } else { source };
                bytes.extend((text.len() as u32).to_le_bytes());
                bytes.extend((28 + count * 16 + strings.len() as u32).to_le_bytes());
                strings.extend_from_slice(text.as_bytes());
                strings.push(0);
            }
        }
        bytes.extend(strings);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn all_visible_graph_history(
        app: &mut App,
    ) -> std::collections::BTreeMap<String, Vec<crate::perf::graph_evidence::Group>> {
        use crate::perf::{PageView, battery, fan, graph_evidence, temperature};
        use mc_core::sidebar::DeviceType;
        use std::collections::BTreeMap;

        fn panels(
            result: &mut BTreeMap<String, Vec<graph_evidence::Group>>,
            prefix: &str,
            view: PageView<'_>,
            min_panels: usize,
        ) {
            assert!(
                view.panels.len() >= min_panels,
                "unexercised page: {prefix}"
            );
            for (panel_index, panel) in view.panels.into_iter().enumerate() {
                assert!(!panel.graphs.is_empty(), "unexercised panel: {prefix}");
                for (graph_index, graph) in panel.graphs.into_iter().enumerate() {
                    let samples = graph_evidence::graph(graph);
                    assert!(!samples.is_empty(), "unexercised graph: {prefix}");
                    assert!(
                        result
                            .insert(format!("{prefix}/{panel_index}/{graph_index}"), samples)
                            .is_none()
                    );
                }
            }
        }

        let config = app.config.clone();
        let readings = app.last_displayed.as_ref().unwrap();
        let battery_keys: Vec<_> = readings.batteries.iter().map(battery::page_name).collect();
        let cooling_keys: Vec<_> = readings
            .fans
            .iter()
            .map(fan::key)
            .chain(readings.temperatures.iter().map(temperature::key))
            .collect();
        assert!(!battery_keys.is_empty());
        assert!(!readings.fans.is_empty() && !readings.temperatures.is_empty());

        let mut result = BTreeMap::new();
        let mut covered = [false; 7];
        for device in &mut app.perf.devices {
            let name = device.name().to_owned();
            result.insert(
                format!("{name}/summary"),
                graph_evidence::graph(&device.summary().graph),
            );
            match device.device_type() {
                DeviceType::Cpu => {
                    let mut cfg = config.clone();
                    cfg.performance_page_cpu_graph_bottom = 2; // clock graph
                    for selection in 1..=4 {
                        cfg.performance_page_cpu_graph = selection;
                        let view = device.win10_view(&cfg);
                        if selection == 2 {
                            assert_eq!(view.panels[0].graphs.len(), 8);
                        }
                        panels(&mut result, &format!("{name}/cpu-{selection}"), view, 2);
                    }
                    let _ = device.win10_view(&config);
                    covered[0] = true;
                }
                DeviceType::Memory => {
                    let mut cfg = config.clone();
                    cfg.performance_page_memory_swap_visible = true;
                    panels(&mut result, &name, device.win10_view(&cfg), 2);
                    covered[1] = true;
                }
                DeviceType::Disk => {
                    panels(&mut result, &name, device.win10_view(&config), 2);
                    covered[2] = true;
                }
                DeviceType::Gpu => {
                    let mut cfg = config.clone();
                    cfg.performance_page_gpu_graph_middle = 3; // power
                    cfg.performance_page_gpu_graph_bottom = 4; // clocks
                    let discrete = name.contains("0000:01:00.0");
                    panels(
                        &mut result,
                        &name,
                        device.win10_view(&cfg),
                        if discrete { 5 } else { 3 },
                    );
                    let _ = device.win10_view(&config);
                    covered[3] = true;
                }
                DeviceType::Network { .. } => {
                    panels(&mut result, &name, device.win10_view(&config), 1);
                    covered[4] = true;
                }
                DeviceType::Cooling => {
                    for key in &cooling_keys {
                        let view = device
                            .win10_cooling_view(&config, Some(key))
                            .unwrap()
                            .detail
                            .unwrap();
                        panels(&mut result, &format!("{name}/{key}"), view, 1);
                    }
                    covered[5] = true;
                }
                DeviceType::Battery => {
                    for key in &battery_keys {
                        let view = device
                            .win10_batteries_view(&config, Some(key))
                            .unwrap()
                            .detail
                            .unwrap();
                        // Synthetic host battery has both a live power graph
                        // and the initial historic charge series with X values.
                        panels(&mut result, &format!("{name}/{key}"), view, 2);
                    }
                    covered[6] = true;
                }
                _ => {}
            }
        }
        assert!(covered.into_iter().all(|page| page));
        result
    }

    #[test]
    fn hidden_reduced_readings_match_continuous_performance_history() {
        let control_ctx = Context::default();
        let hidden_ctx = Context::default();
        let mut control = readings_app(&control_ctx, false);
        let mut hidden = readings_app(&hidden_ctx, false);

        for step in 0..4 {
            let readings = mc_magpie::synthetic_readings(step, 4);
            control.ingest_readings(Some(readings.clone()), false);
            let mut readings = readings;
            if (1..=2).contains(&step) {
                hidden.set_reduced(true);
                readings.includes_app_data = false;
                readings.running_apps.clear();
                readings.running_processes.clear();
                readings.process_users.clear();
                readings.user_services.clear();
                readings.system_services.clear();
            } else {
                hidden.set_reduced(false);
            }
            hidden.ingest_readings(Some(readings), false);
        }

        assert_eq!(control.stats.readings_applied, 4);
        assert_eq!(hidden.stats.readings_applied, 4);
        assert_eq!(control.grid_offset, hidden.grid_offset);
        assert_eq!(
            all_visible_graph_history(&mut hidden),
            all_visible_graph_history(&mut control)
        );
    }

    #[test]
    fn paused_language_switch_reformats_without_new_samples_or_selection_loss() {
        use mc_core::i18n::LoadedLanguage;
        let ctx = Context::default();
        let root = std::env::temp_dir().join(format!("tm-i18n-ui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        language_fixture(&root.join("de/LC_MESSAGES/taskmanager.mo"));
        LoadedLanguage::load(&root, LocaleChoice::English).activate();
        let mut app = readings_app(&ctx, false);
        ctx.run_ui(RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let initial_font =
            ctx.fonts(|fonts| fonts.definitions().font_data["open-sans-regular"].clone());
        app.ingest_readings(Some(mc_magpie::synthetic_readings(0, 4)), false);
        let mut partial = mc_magpie::synthetic_readings(1, 4);
        partial.process_cgroups.remove(&100);
        partial.process_cgroups.insert(101, "/Unknown".into());
        app.ingest_readings(Some(partial), false);
        assert_eq!(app.apps.node("cgroups/hlocal/u").unwrap().name, "Unknown");
        assert_eq!(
            app.apps.node("cgroups/hlocal/cUnknown").unwrap().name,
            "Unknown"
        );
        app.config.app_update_paused = true;
        app.table_filter = Some("query".into());
        let node = app
            .apps
            .tree()
            .nodes
            .iter()
            .find(|node| node.kind == mc_core::table::RowKind::Process)
            .unwrap();
        let identity = (node.pid, node.process_start_time_ticks);
        app.apps.selected = Some(node.key.clone());
        let selection = app.apps.selected.clone();
        let device = app.perf.selected.clone();
        let count = app.stats.readings_applied;
        let offset = app.grid_offset;
        let history = all_visible_graph_history(&mut app);
        let cached = app.last_displayed.as_ref().unwrap();
        assert!(cached.running_processes.is_empty());
        assert_eq!(cached.running_processes.capacity(), 0);
        assert_eq!(cached.process_cgroups.capacity(), 0);
        assert!(cached.gpus.values().all(|gpu| gpu.telemetry.is_none()));
        assert!(
            cached
                .batteries
                .iter()
                .all(|battery| battery.history.capacity() == 0)
        );
        assert_eq!(cached.smart_data.capacity(), 0);

        app.enable_language_selection(&ctx, root.clone(), false, "en");
        app.request_language(LocaleChoice::Language("de"));
        assert_eq!(app.config.language, "system"); // not committed until the actual load
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.language_pending.is_some() && Instant::now() < deadline {
            app.poll_language(&ctx);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.config.language, "de");
        ctx.run_ui(RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let final_font =
            ctx.fonts(|fonts| fonts.definitions().font_data["open-sans-regular"].clone());
        assert!(
            Arc::ptr_eq(&initial_font, &final_font),
            "same-script switch must not reload the atlas"
        );
        let index = app.perf.device_index("memory").unwrap();
        assert_eq!(app.perf.devices[index].summary().heading, "Arbeitsspeicher");
        assert_eq!(app.apps.tree().nodes[0].name, "Anwendungen");
        assert_eq!(app.apps.node("cgroups").unwrap().name, "Kontrollgruppen");
        assert_eq!(app.apps.node("cgroups/hlocal/u").unwrap().name, "Unbekannt");
        assert_eq!(
            app.apps.node("cgroups/hlocal/cUnknown").unwrap().name,
            "Unknown"
        );
        assert_eq!(MainPage::Processes.label(), "Prozesse");
        assert_eq!(app.apps.selected, selection);
        assert_eq!(
            app.apps
                .selected_node()
                .map(|n| (n.pid, n.process_start_time_ticks)),
            Some(identity)
        );
        assert_eq!(app.perf.selected, device);
        assert_eq!(app.stats.readings_applied, count);
        assert_eq!(app.grid_offset, offset);
        assert_eq!(all_visible_graph_history(&mut app), history);
        assert!(app.config.app_update_paused);
        assert_eq!(app.table_filter.as_deref(), Some("query"));
        app.request_language(LocaleChoice::English);
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.language_pending.is_some() && Instant::now() < deadline {
            app.poll_language(&ctx);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.config.language, "en");
        assert_eq!(app.apps.tree().nodes[0].name, "Apps");
        assert_eq!(app.apps.node("cgroups/hlocal/u").unwrap().name, "Unknown");
        assert_eq!(all_visible_graph_history(&mut app), history);
        LoadedLanguage::load(&root, LocaleChoice::English).activate();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn locale_switch_before_first_sample_and_unavailable_locale_fallback() {
        let ctx = Context::default();
        let root =
            std::env::temp_dir().join(format!("tm-i18n-no-data-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        language_fixture(&root.join("de/LC_MESSAGES/taskmanager.mo"));
        LoadedLanguage::load(&root, LocaleChoice::English).activate();
        let mut app = readings_app(&ctx, false);
        ctx.run_ui(RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let selected = app.perf.selected.clone();
        assert!(!app.have_readings());
        assert!(app.perf.devices.is_empty());
        assert_eq!(app.stats.readings_applied, 0);

        app.enable_language_selection(&ctx, root.clone(), false, "en");
        let wait_for_locale = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while app.language_pending.is_some() && Instant::now() < deadline {
                app.poll_language(&ctx);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(
                app.language_pending.is_none(),
                "latest load did not complete"
            );
        };
        app.request_language(LocaleChoice::Language("de"));
        wait_for_locale(&mut app);
        assert_eq!(MainPage::Processes.label(), "Prozesse");
        assert_eq!(app.config.language, "de");
        assert_eq!(app.perf.selected, selected);
        assert!(!app.have_readings());
        assert!(app.perf.devices.is_empty());
        assert_eq!(app.stats.readings_applied, 0);

        app.ingest_readings(Some(mc_magpie::synthetic_readings(0, 4)), false);
        assert!(app.have_readings());
        assert_eq!(app.stats.readings_applied, 1);
        assert_eq!(app.perf.selected, selected);
        let index = app.perf.device_index("memory").unwrap();
        assert_eq!(app.perf.devices[index].summary().heading, "Arbeitsspeicher");

        let history = all_visible_graph_history(&mut app);
        let offset = app.grid_offset;
        app.config.app_update_paused = true;
        // The fixture only ships German. Explicit Portuguese-Brazil must
        // fall back to source English rather than displaying stale German.
        app.request_language(LocaleChoice::Language("pt_BR"));
        wait_for_locale(&mut app);
        assert!(app.language_unavailable);
        assert_eq!(MainPage::Processes.label(), "Processes");
        assert_eq!(app.perf.devices[index].summary().heading, "Memory");
        assert_eq!(app.perf.selected, selected);
        assert_eq!(app.stats.readings_applied, 1);
        assert_eq!(app.grid_offset, offset);
        assert!(app.config.app_update_paused);
        assert_eq!(all_visible_graph_history(&mut app), history);
        LoadedLanguage::load(&root, LocaleChoice::English).activate();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staged_catalog_waits_for_real_font_pass_not_hidden_logic() {
        let ctx = Context::default();
        let root = std::env::temp_dir().join(format!("tm-i18n-staged-font-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        language_fixture(&root.join("de/LC_MESSAGES/taskmanager.mo"));
        LoadedLanguage::load(&root, LocaleChoice::English).activate();
        let mut app = readings_app(&ctx, true);
        ctx.run_ui(RawInput::default(), |_| {})
            .textures_delta
            .clear();

        // Simulate a changed-font worker result with the same known font but
        // a different tweak. This creates a real egui queued font change and
        // needs no host CJK fonts to test the presentation transaction.
        let mut definitions = app.language_fonts.definitions();
        Arc::make_mut(definitions.font_data.get_mut("open-sans-regular").unwrap())
            .tweak
            .scale = 1.1;
        let witness = definitions.font_data["open-sans-regular"].clone();
        assert!(!ctx.fonts(|fonts| Arc::ptr_eq(
            &fonts.definitions().font_data["open-sans-regular"],
            &witness
        )));
        ctx.set_fonts(definitions);
        let choice = LocaleChoice::Language("de");
        app.language_pending = Some((1, choice));
        app.language_stage = Some(StagedLanguage {
            id: 1,
            catalog: LoadedLanguage::load(&root, choice),
            fonts: app.language_fonts.clone(),
            witness,
        });
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_language(ctx));
        assert!(app.language_stage.is_some());
        assert_eq!(app.config.language, "system");
        assert_eq!(i18n("Processes"), "Processes");

        ctx.run_ui(RawInput::default(), |ui| app.poll_language(ui.ctx()))
            .textures_delta
            .clear();
        assert!(app.language_stage.is_none());
        assert!(app.language_pending.is_none());
        assert_eq!(app.config.language, "de");
        assert_eq!(i18n("Processes"), "Prozesse");
        assert!(app.config.app_update_paused);
        assert_eq!(app.stats.readings_applied, 0);
        LoadedLanguage::load(&root, LocaleChoice::English).activate();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_output_reconnect_preserves_config_until_fresh_ack() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, false);
        let large = vec2(1200., 800.);
        let small = vec2(800., 600.);
        let display = Some(vec2(1920., 1080.));
        app.config.window_width = large.x as i32;
        app.config.window_height = large.y as i32;
        let mut frame = |time, output, size, monitor, hidden, logic_only| {
            let mut input = RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.monitor_size = monitor;
            viewport.occluded = Some(hidden);
            let requested: Vec<_> = if logic_only {
                let _ = ctx.run_logic(&input, |ctx| app.logic_on_output(ctx, output));
                Vec::new()
            } else {
                let mut result = ctx.run_ui(input, |ui| {
                    app.logic_on_output(ui.ctx(), output);
                    app.ui(ui);
                });
                result.textures_delta.clear();
                result.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .iter()
                    .filter_map(|cmd| match cmd {
                        egui::ViewportCommand::InnerSize(s) => Some(*s),
                        _ => None,
                    })
                    .collect()
            };
            (
                vec2(
                    app.config.window_width as f32,
                    app.config.window_height as f32,
                ),
                requested,
            )
        };
        use WindowOutput::{Available, Reconnected, Unavailable};
        assert_eq!(
            frame(0., Available, large, display, false, false),
            (large, vec![])
        );
        assert_eq!(
            frame(1., Unavailable, small, None, true, true),
            (large, vec![])
        );
        assert_eq!(
            frame(2., Reconnected, small, display, true, true),
            (large, vec![])
        );
        assert_eq!(
            frame(3., Available, small, display, false, false),
            (large, vec![])
        );
        assert_eq!(
            frame(3.5, Available, small, display, false, false),
            (large, vec![large])
        );
        assert_eq!(
            frame(4., Available, small, display, false, false),
            (large, vec![])
        );
        assert_eq!(
            frame(4.5, Available, large, display, false, false),
            (large, vec![])
        );
        assert_eq!(
            frame(5., Available, large, display, false, false),
            (large, vec![])
        );
        // Distinct normal WM resize on stable output remains supported,
        // including shortly after acknowledgement.
        let other = vec2(1000., 700.);
        assert_eq!(
            frame(6., Available, other, display, false, false),
            (large, vec![])
        );
        assert_eq!(
            frame(6.5, Available, other, display, false, false),
            (other, vec![])
        );
    }

    #[test]
    fn native_resize_requires_new_gesture_after_material_output_transition() {
        use WindowOutput::{Available, Moved, Reconnected, Unavailable};
        let preferred = vec2(1300., 850.);
        let clamped = vec2(1000., 700.);
        let manual = vec2(900., 650.);
        let display = Some(vec2(1600., 1000.));
        let low = Some(vec2(1000., 700.));

        // Cover reconnect with no intervening frame as well as a reported
        // detach whose absent native configure defaults to Resizing=false.
        for detach in [false, true] {
            let ctx = Context::default();
            let mut app = readings_app(&ctx, false);
            app.config.window_width = preferred.x as i32;
            app.config.window_height = preferred.y as i32;
            let mut frame = |time, output, size, monitor, known, resizing| {
                let mut input = RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                };
                let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
                viewport.maximized = Some(false);
                viewport.fullscreen = Some(false);
                viewport.monitor_size = monitor;
                ctx.run_ui(input, |ui| {
                    app.logic_on_output_with_monitor(
                        ui.ctx(),
                        output,
                        monitor,
                        known,
                        false,
                        resizing,
                    );
                    app.ui(ui);
                })
                .textures_delta
                .clear();
                vec2(
                    app.config.window_width as f32,
                    app.config.window_height as f32,
                )
            };

            assert_eq!(
                frame(0., Available, preferred, display, Some(false), false),
                preferred
            );
            assert_eq!(
                frame(1., Available, preferred, display, Some(false), true),
                preferred
            );
            if detach {
                assert_eq!(
                    frame(1.05, Unavailable, clamped, None, None, false),
                    preferred
                );
            }
            // The old Resizing=true flag persists through the topology clamp.
            // It must not be reinterpreted as a new explicit gesture.
            assert_eq!(
                frame(1.1, Reconnected, clamped, low, Some(false), true),
                preferred
            );
            assert_eq!(
                frame(1.6, Available, clamped, low, Some(false), true),
                preferred
            );
            // A real false→true edge re-arms, and an ordinary move onto an
            // already-connected output must not disarm that new gesture.
            assert_eq!(
                frame(2., Available, clamped, low, Some(false), false),
                preferred
            );
            assert_eq!(
                frame(2.1, Available, clamped, low, Some(false), true),
                preferred
            );
            assert_eq!(frame(2.2, Moved, manual, low, Some(false), true), preferred);
            assert_eq!(
                frame(2.7, Available, manual, low, Some(false), false),
                manual
            );
        }
    }

    #[test]
    fn native_tiled_hint_protects_initial_and_subsequent_configures() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, false);
        let preferred = vec2(1300., 850.);
        let tiled = vec2(1596., 973.);
        let smaller = vec2(996., 673.);
        let display = Some(vec2(1600., 1000.));
        let low = Some(vec2(1000., 700.));
        app.config.window_width = preferred.x as i32;
        app.config.window_height = preferred.y as i32;
        let mut frame = |time, output, size, monitor, tiled, resizing| {
            let mut input = RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.maximized = Some(false);
            viewport.fullscreen = Some(false);
            viewport.monitor_size = monitor;
            let mut result = ctx.run_ui(input, |ui| {
                app.logic_on_output_with_monitor(
                    ui.ctx(),
                    output,
                    monitor,
                    Some(tiled),
                    false,
                    resizing,
                );
                app.ui(ui);
            });
            result.textures_delta.clear();
            let requested: Vec<_> = result.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|cmd| match cmd {
                    egui::ViewportCommand::InnerSize(s) => Some(*s),
                    _ => None,
                })
                .collect();
            (
                vec2(
                    app.config.window_width as f32,
                    app.config.window_height as f32,
                ),
                requested,
            )
        };
        use WindowOutput::{Available, Reconnected};
        assert_eq!(
            frame(0., Available, preferred, display, false, false),
            (preferred, vec![])
        );
        assert_eq!(
            frame(0.25, Available, tiled, display, true, false),
            (preferred, vec![])
        );
        assert_eq!(
            frame(1., Available, tiled, display, true, false),
            (preferred, vec![])
        );
        assert_eq!(
            frame(2., Reconnected, smaller, low, true, false),
            (preferred, vec![])
        );
        assert_eq!(
            frame(3., Available, smaller, low, true, false),
            (preferred, vec![])
        );
        assert_eq!(
            frame(4., Reconnected, tiled, display, true, false),
            (preferred, vec![])
        );
        assert_eq!(
            frame(5., Available, tiled, display, true, false),
            (preferred, vec![])
        );
        let resized = vec2(1120., 760.);
        // First normal configure is already a native interactive resize.
        assert_eq!(
            frame(6., Available, resized, display, false, true),
            (preferred, vec![])
        );
        assert_eq!(
            frame(6.5, Available, resized, display, false, false),
            (resized, vec![])
        );
    }

    #[test]
    fn initial_memory_config_without_path_is_ephemeral_and_retains_selection() {
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            AppOptions {
                source: DataSource::Fixture(vec![], HashMap::new()),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config {
                    window_selected_page: "performance-page".into(),
                    performance_selected_page: "memory".into(),
                    ..Default::default()
                }),
                always_on_top_mode: AlwaysOnTopMode::Viewport,
            },
        );

        let assert_memory_preset = |app: &App| {
            assert!(app.writer.is_none());
            assert_eq!(app.page, MainPage::Performance);
            assert_eq!(app.config.window_selected_page, "performance-page");
            assert_eq!(app.perf.selected, "memory");
            assert_eq!(app.config.performance_selected_page, "memory");
            assert!(!app.config.app_update_paused);
            assert!(!app.config.window_fewer_details);
        };
        assert_memory_preset(&app);
        assert!(!app.have_readings());

        app.ingest_readings(Some(pending_readings(0)), false);
        assert_memory_preset(&app);
        assert!(app.have_readings());
        assert!(app.perf.device_index("memory").is_some());
        assert_eq!(app.stats.readings_applied, 1);

        app.ingest_readings(Some(mc_magpie::synthetic_readings(1, 1)), false);
        assert_memory_preset(&app);
        assert!(app.perf.device_index("memory").is_some());
        assert_eq!(app.stats.readings_applied, 2);
    }

    #[test]
    fn readings_paused_startup_applies_first_partial_then_one_completed_inventory() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, true);
        app.ingest_readings(None, false);
        assert_eq!(app.stats.readings_applied, 0);
        assert!(app.apply_next);
        assert!(app.startup_completion_pending);

        app.ingest_readings(Some(pending_readings(0)), false);
        assert_eq!(app.stats.readings_applied, 1);
        assert!(app.have_readings());
        assert!(app.perf.device_index("cpu").is_some());
        assert!(app.perf.device_index(STARTUP_DISK).is_none());
        assert_eq!(app.perf.selected, STARTUP_DISK);
        assert_eq!(app.config.performance_selected_page, STARTUP_DISK);
        assert!(!app.apply_next);
        assert!(app.startup_completion_pending);
        assert!(app.stashed.is_none());

        app.ingest_readings(Some(pending_readings(1)), false);
        app.ingest_readings(None, false);
        assert_eq!(app.stats.readings_applied, 1);
        assert!(app.stashed.as_ref().unwrap().inventories_pending);

        app.ingest_readings(Some(mc_magpie::synthetic_readings(2, 1)), false);
        assert_eq!(app.stats.readings_applied, 2);
        assert!(!app.apply_next);
        assert!(!app.startup_completion_pending);
        assert!(app.stashed.is_none());
        assert!(app.perf.device_index(STARTUP_DISK).is_some());
        assert_eq!(app.perf.selected, STARTUP_DISK);
        assert_eq!(app.config.performance_selected_page, STARTUP_DISK);

        let mut later = mc_magpie::synthetic_readings(3, 1);
        later.disks_info.clear();
        app.ingest_readings(Some(later), false);
        app.ingest_readings(None, false);
        assert_eq!(app.stats.readings_applied, 2);
        assert!(app.stashed.is_some());
        assert!(app.perf.device_index(STARTUP_DISK).is_some());
        assert_eq!(app.perf.selected, STARTUP_DISK);
    }

    #[test]
    fn readings_completed_empty_inventory_falls_back_and_freezes() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, true);
        app.ingest_readings(Some(pending_readings(0)), false);
        let mut completed = pending_readings(1);
        completed.inventories_pending = false;
        app.ingest_readings(Some(completed), false);
        assert_eq!(app.stats.readings_applied, 2);
        assert!(!app.startup_completion_pending);
        assert!(!app.apply_next);
        assert!(app.stashed.is_none());
        assert!(app.perf.device_index(STARTUP_DISK).is_none());
        assert_eq!(app.perf.selected, "cpu");
        assert_eq!(app.config.performance_selected_page, "cpu");

        app.ingest_readings(Some(mc_magpie::synthetic_readings(2, 1)), false);
        assert_eq!(app.stats.readings_applied, 2);
        assert!(app.perf.device_index(STARTUP_DISK).is_none());
        assert_eq!(app.perf.selected, "cpu");
    }

    #[test]
    fn readings_held_startup_completion_waits_for_release() {
        for first_partial in [false, true] {
            let ctx = Context::default();
            let mut app = readings_app(&ctx, true);
            if first_partial {
                app.ingest_readings(Some(pending_readings(0)), false);
            }
            let count = app.stats.readings_applied;
            let mut completed = mc_magpie::synthetic_readings(1, 1);
            completed.hardware = Some(mc_magpie::HardwareTelemetry::default());
            app.ingest_readings(Some(completed), true);
            app.ingest_readings(None, true);
            assert_eq!(app.stats.readings_applied, count);
            assert!(app.startup_completion_pending);
            assert_eq!(app.apply_next, !first_partial);
            let stashed = app.stashed.as_ref().unwrap();
            assert!(!stashed.inventories_pending);
            assert!(stashed.hardware.is_none());

            app.ingest_readings(None, false);
            app.ingest_readings(None, false);
            assert_eq!(app.stats.readings_applied, count + 1);
            assert!(!app.startup_completion_pending);
            assert!(!app.apply_next);
            assert!(app.stashed.is_none());
            assert!(app.perf.device_index(STARTUP_DISK).is_some());
            assert_eq!(app.perf.selected, STARTUP_DISK);
        }
    }

    #[test]
    fn readings_refresh_before_completion_retains_permission_until_apply() {
        for first_partial in [false, true] {
            let ctx = Context::default();
            let mut app = readings_app(&ctx, true);
            if first_partial {
                app.ingest_readings(Some(pending_readings(0)), false);
            }
            let count = app.stats.readings_applied;
            app.execute(&ctx, Command::RefreshNow);
            app.ingest_readings(None, false);
            assert!(app.apply_next);
            app.ingest_readings(Some(pending_readings(1)), true);
            assert_eq!(app.stats.readings_applied, count);
            assert!(app.apply_next);

            app.ingest_readings(None, false);
            assert_eq!(app.stats.readings_applied, count + 1);
            assert!(!app.apply_next);
            assert!(app.startup_completion_pending);
            assert!(app.stashed.is_none());
            app.ingest_readings(Some(pending_readings(2)), false);
            assert_eq!(app.stats.readings_applied, count + 1);
            app.ingest_readings(Some(mc_magpie::synthetic_readings(3, 1)), false);
            assert_eq!(app.stats.readings_applied, count + 2);
            assert!(!app.startup_completion_pending);
            assert!(app.stashed.is_none());
            assert_eq!(app.perf.selected, STARTUP_DISK);
        }
    }

    #[test]
    fn readings_refresh_after_completion_applies_stash_once() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, true);
        app.ingest_readings(Some(mc_magpie::synthetic_readings(0, 1)), false);
        app.ingest_readings(Some(mc_magpie::synthetic_readings(1, 1)), false);
        assert_eq!(app.stats.readings_applied, 1);
        assert!(!app.startup_completion_pending);
        assert!(app.stashed.is_some());

        app.execute(&ctx, Command::RefreshNow);
        app.ingest_readings(None, true);
        assert_eq!(app.stats.readings_applied, 1);
        assert!(app.apply_next);
        assert!(app.stashed.is_some());
        app.ingest_readings(None, false);
        assert_eq!(app.stats.readings_applied, 2);
        assert!(!app.apply_next);
        assert!(app.stashed.is_none());

        app.ingest_readings(Some(mc_magpie::synthetic_readings(2, 1)), false);
        app.ingest_readings(None, false);
        assert_eq!(app.stats.readings_applied, 2);
        assert!(app.stashed.is_some());
    }

    #[test]
    fn readings_fresh_supersedes_stash_without_replay() {
        for paused in [false, true] {
            let ctx = Context::default();
            let mut app = readings_app(&ctx, paused);
            app.ingest_readings(Some(mc_magpie::synthetic_readings(0, 1)), false);
            let mut stale = mc_magpie::synthetic_readings(1, 1);
            stale.disks_info.clear();
            app.ingest_readings(Some(stale), true);
            assert!(app.stashed.as_ref().unwrap().disks_info.is_empty());
            if paused {
                app.execute(&ctx, Command::RefreshNow);
            }
            app.ingest_readings(Some(mc_magpie::synthetic_readings(2, 1)), false);
            assert_eq!(app.stats.readings_applied, 2);
            assert!(!app.apply_next);
            assert!(app.stashed.is_none());
            app.ingest_readings(None, false);
            assert_eq!(app.stats.readings_applied, 2);
            assert!(app.perf.device_index(STARTUP_DISK).is_some());
            assert_eq!(app.perf.selected, STARTUP_DISK);
        }
    }

    #[test]
    fn readings_unpaused_pending_and_unpause_release_stash() {
        for starts_paused in [false, true] {
            let ctx = Context::default();
            let mut app = readings_app(&ctx, starts_paused);
            if starts_paused {
                app.ingest_readings(Some(pending_readings(0)), false);
                app.ingest_readings(Some(pending_readings(1)), false);
                assert!(app.stashed.is_some());
                app.config.app_update_paused = false;
                app.ingest_readings(None, false);
            } else {
                app.ingest_readings(Some(pending_readings(0)), false);
            }
            let count = if starts_paused { 2 } else { 1 };
            assert_eq!(app.stats.readings_applied, count);
            assert!(!app.startup_completion_pending);
            assert!(!app.apply_next);
            assert!(app.stashed.is_none());
            assert!(app.perf.device_index(STARTUP_DISK).is_none());
            assert_eq!(app.perf.selected, STARTUP_DISK);

            app.config.app_update_paused = true;
            app.ingest_readings(Some(mc_magpie::synthetic_readings(2, 1)), false);
            assert_eq!(app.stats.readings_applied, count);
            assert!(app.stashed.is_some());
            assert!(app.perf.device_index(STARTUP_DISK).is_none());
        }
    }

    #[test]
    fn readings_unpause_without_readings_closes_startup_exception() {
        let ctx = Context::default();
        let mut app = readings_app(&ctx, true);
        app.ingest_readings(Some(pending_readings(0)), false);
        assert!(app.startup_completion_pending);
        assert!(app.stashed.is_none());
        app.config.app_update_paused = false;
        app.logic(&ctx);
        assert!(!app.startup_completion_pending);
        assert_eq!(app.stats.readings_applied, 1);

        app.config.app_update_paused = true;
        app.ingest_readings(Some(mc_magpie::synthetic_readings(1, 1)), false);
        assert_eq!(app.stats.readings_applied, 1);
        assert!(!app.apply_next);
        assert!(app.stashed.is_some());
        assert!(app.perf.device_index(STARTUP_DISK).is_none());
        assert_eq!(app.perf.selected, STARTUP_DISK);
        assert_eq!(app.config.performance_selected_page, STARTUP_DISK);
    }

    #[test]
    fn hardware_access_click_reports_pending_and_failed_authorization() {
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            AppOptions {
                source: DataSource::Fixture(mc_magpie::synthetic_series(1, 1), HashMap::new()),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config::default()),
                always_on_top_mode: AlwaysOnTopMode::Viewport,
            },
        );
        app.execute(&ctx, Command::SetHardwareAccess(true));
        assert!(app.hardware_notice);
        assert!(app.hardware_pending.is_some());
        assert!(app.hardware_status.text().contains("Waiting"));
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.hardware_pending.is_some() {
            if let Some(event) = app.magpie.try_event() {
                app.handle_event(event);
            } else {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(app.hardware_pending.is_none());
        assert!(!app.config.extended_hardware_monitoring);
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        output.textures_delta.clear();
        output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains("recorded or synthetic"))));
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains("Install service"))));
        app.execute(&ctx, Command::InstallHardwareService);
        assert!(app.hardware_pending.is_some());
        assert!(app.hardware_status.text().contains("service installation"));
    }

    #[test]
    fn access_loss_clears_paused_metadata_and_stash_without_acknowledging_install() {
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            AppOptions {
                source: DataSource::Fixture(mc_magpie::synthetic_series(1, 1), HashMap::new()),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config::default()),
                always_on_top_mode: AlwaysOnTopMode::Viewport,
            },
        );
        app.config.extended_hardware_monitoring = true;
        app.hardware_state = HardwareStatus {
            epoch: 7,
            mode: mc_magpie::HardwareMode::Temporary,
            sampling: true,
            grant: mc_magpie::HardwareGrant::Present,
        };
        let mut readings = mc_magpie::synthetic_readings(1, 0);
        readings.hardware_epoch = 7;
        readings.cpu.voltage_v = Some(1.125);
        readings.hardware = Some(mc_magpie::HardwareTelemetry {
            cpu_multiplier: Some(42.0),
            product_serial: Some("PRIVATE-TEST-SERIAL".into()),
            intel_gear: Some(4),
            ..Default::default()
        });
        app.apply_readings(readings.clone());
        let info = |app: &mut App| {
            app.perf
                .devices
                .iter_mut()
                .flat_map(|device| device.win10_view(&app.config).info)
                .collect::<Vec<_>>()
        };
        assert!(
            info(&mut app)
                .iter()
                .any(|(_, value)| value == "PRIVATE-TEST-SERIAL")
        );
        app.stashed = Some(readings);
        app.config.app_update_paused = true;
        app.hardware_pending = Some((55, HardwareOperation::Install));
        let count = app.stats.readings_applied;
        app.handle_event(mc_magpie::Event::HardwareAccess {
            id: None,
            status: HardwareStatus {
                epoch: 8,
                mode: mc_magpie::HardwareMode::Off,
                sampling: false,
                grant: mc_magpie::HardwareGrant::Present,
            },
            result: Err("sampling unavailable".into()),
        });
        assert_eq!(app.hardware_pending, Some((55, HardwareOperation::Install)));
        assert!(app.config.extended_hardware_monitoring);
        assert_eq!(app.hardware_state.grant, mc_magpie::HardwareGrant::Present);
        assert!(app.stashed.as_ref().unwrap().hardware.is_none());
        let rows = info(&mut app);
        assert!(
            !rows
                .iter()
                .any(|(_, value)| value == "PRIVATE-TEST-SERIAL" || value == "×42.0")
        );
        assert!(rows.iter().any(|(_, value)| value == "1.125 V"));
        assert_eq!(app.stats.readings_applied, count);
        let mut stale = app.stashed.take().unwrap();
        stale.hardware = Some(mc_magpie::HardwareTelemetry {
            product_serial: Some("PRIVATE-TEST-SERIAL".into()),
            ..Default::default()
        });
        app.apply_readings(stale);
        assert!(
            !info(&mut app)
                .iter()
                .any(|(_, value)| value == "PRIVATE-TEST-SERIAL")
        );
    }

    #[test]
    fn stale_spd_completes_only_its_own_pending_request() {
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            AppOptions {
                source: DataSource::Fixture(mc_magpie::synthetic_series(1, 1), HashMap::new()),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config::default()),
                always_on_top_mode: AlwaysOnTopMode::Viewport,
            },
        );
        app.hardware_state.epoch = 9;
        app.hardware_pending = Some((77, HardwareOperation::Spd));
        app.handle_event(mc_magpie::Event::Spd {
            id: 76,
            epoch: 9,
            privileged: true,
            result: Ok(vec![]),
        });
        assert_eq!(app.hardware_pending, Some((77, HardwareOperation::Spd)));
        app.handle_event(mc_magpie::Event::Spd {
            id: 77,
            epoch: 8,
            privileged: true,
            result: Err("obsolete result".into()),
        });
        assert!(app.hardware_pending.is_none());
        assert!(!app.config.extended_hardware_monitoring);
    }

    #[test]
    fn options_always_on_top_click_waits_for_acknowledgement() {
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            AppOptions {
                source: DataSource::Fixture(mc_magpie::synthetic_series(1, 1), HashMap::new()),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config {
                    window_always_on_top: false,
                    ..Default::default()
                }),
                always_on_top_mode: AlwaysOnTopMode::External,
            },
        );
        let initial = app.take_always_on_top_request().unwrap();
        app.finish_always_on_top(AlwaysOnTopResult {
            id: initial.id,
            actual: Some(false),
            error: None,
        });

        let mut at = Pos2::ZERO;
        let mut commands = Vec::new();
        // Lay out the Options menu once, then press and release on its first (check) row.
        for frame in 0..3 {
            let events = if frame == 0 {
                Vec::new()
            } else {
                vec![
                    Event::PointerMoved(at),
                    Event::PointerButton {
                        pos: at,
                        button: PointerButton::Primary,
                        pressed: frame == 1,
                        modifiers: Modifiers::NONE,
                    },
                ]
            };
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 200.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    menu::style(ui.style_mut());
                    at = ui.cursor().min + vec2(60., metrics::POPUP_ITEM_H / 2.);
                    app.menu(ui, 1, &mut commands);
                },
            );
            output.textures_delta.clear();
        }
        assert_eq!(commands, vec![Command::SetAlwaysOnTop(true)]);
        for command in commands {
            app.execute(&ctx, command);
        }
        let request = app.take_always_on_top_request().unwrap();
        assert!(request.enabled);
        assert!(app.always_on_top.pending());
        assert!(!app.config().window_always_on_top);

        app.finish_always_on_top(AlwaysOnTopResult {
            id: request.id,
            actual: Some(true),
            error: None,
        });
        assert!(app.config().window_always_on_top);
    }

    /// App on synthetic data with `processes` rows, starting on `page`.
    fn switching_app(ctx: &Context, processes: usize, page: MainPage) -> App {
        let mut app = App::new(
            ctx,
            AppOptions {
                source: DataSource::Fixture(
                    mc_magpie::synthetic_series(1, processes),
                    HashMap::new(),
                ),
                config_path: None,
                perf_overlay: false,
                fonts: Default::default(),
                initial_config: Some(Config {
                    window_selected_page: page.settings_name().into(),
                    ..Default::default()
                }),
                always_on_top_mode: AlwaysOnTopMode::Viewport,
            },
        );
        app.apply_readings(mc_magpie::synthetic_readings(1, processes));
        app
    }

    fn pass(ctx: &Context, app: &mut App, events: Vec<Event>) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                events,
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        output.textures_delta.clear();
        output
    }

    fn text_center(output: &egui::FullOutput, text: &str) -> Option<Pos2> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.job.text == text => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            _ => None,
        })
    }

    fn shows(output: &egui::FullOutput, text: &str) -> bool {
        text_center(output, text).is_some()
    }

    fn press(at: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn release(at: Pos2) -> Vec<Event> {
        vec![Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]
    }

    fn filter_key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn click_service(ctx: &Context, app: &mut App, name: &str, key: &str) {
        // The helper performs a single click, not a double/triple click.
        // Synthetic frames advance at 60Hz, so separate gestures explicitly.
        let now = ctx.input(|i| i.time) + 1.0;
        let mut frame = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                time: Some(now),
                ..Default::default()
            },
            |ui| app.ui(ui),
        );
        frame.textures_delta.clear();
        let at = text_center(&frame, name).expect("fixture service row visible");
        pass(ctx, app, press(at));
        pass(ctx, app, release(at));
        assert_eq!(app.selected_service_for_test().as_deref(), Some(key));
    }

    fn service_shortcut_commands(ctx: &Context, app: &mut App, key: Key) -> Vec<Command> {
        let mut commands = Vec::new();
        let _ = ctx.run_ui(
            RawInput {
                events: vec![filter_key(key, Modifiers::COMMAND)],
                ..Default::default()
            },
            |ui| app.shortcuts(ui.ctx(), &mut commands),
        );
        commands
    }

    #[test]
    fn services_shortcuts_follow_the_clicked_row_and_confirm_destructive_actions() {
        for (key, title) in [(Key::R, "Restart anyway"), (Key::E, "Stop anyway")] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 20, MainPage::Services);
            click_service(&ctx, &mut app, "sshd.service", "system/s1");
            assert!(
                app.services.selected.is_none(),
                "flat list owns the selection"
            );
            pass(&ctx, &mut app, vec![filter_key(key, Modifiers::COMMAND)]);
            assert!(
                app.service_impact.is_open(),
                "{key:?} must open confirmation"
            );
            let mut frame = pass(&ctx, &mut app, Vec::new());
            for _ in 0..3 {
                frame = pass(&ctx, &mut app, Vec::new());
            }
            assert!(
                shows(&frame, title),
                "{key:?} must ask for the correct action"
            );
            pass(
                &ctx,
                &mut app,
                vec![filter_key(Key::Escape, Modifiers::NONE)],
            );
            assert!(!app.service_impact.is_open());
        }

        for (key, name, row, expected) in [
            (
                Key::S,
                "bluetooth.service",
                "system/s3",
                Command::Magpie(Request::StartService(3)),
            ),
            (
                Key::I,
                "pipewire.service",
                "user/s100",
                Command::OpenDialog(Dialog::ServiceDetails("user/s100".into())),
            ),
            (
                Key::R,
                "pipewire.service",
                "user/s100",
                Command::Magpie(Request::RestartService(100)),
            ),
        ] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 20, MainPage::Services);
            click_service(&ctx, &mut app, name, row);
            // An unrelated legacy table selection must never redirect the action.
            app.services.selected = Some("system/s1".into());
            assert_eq!(service_shortcut_commands(&ctx, &mut app, key), [expected]);
        }
    }

    /// egui-winit maps Ctrl+X to Cut on key-down and still reports key-up.
    fn native_cut_events() -> Vec<Event> {
        vec![
            Event::ModifiersChanged(Modifiers::COMMAND),
            Event::Cut,
            Event::Key {
                key: Key::X,
                physical_key: Some(Key::X),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
            Event::ModifiersChanged(Modifiers::NONE),
        ]
    }

    #[test]
    fn services_shortcuts_keep_cut_as_clipboard_input_not_service_control() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Services);
        click_service(&ctx, &mut app, "sshd.service", "system/s1");

        // A native Ctrl+X and a dedicated Cut key are clipboard input, not Stop.
        pass(&ctx, &mut app, native_cut_events());
        assert!(!app.service_impact.is_open());
        pass(&ctx, &mut app, vec![Event::Cut]);
        assert!(!app.service_impact.is_open());

        // Nor should a synthesized raw X key acquire a service-control meaning.
        pass(&ctx, &mut app, vec![filter_key(Key::X, Modifiers::COMMAND)]);
        assert!(!app.service_impact.is_open());

        // The same native Cut must still reach a focused search text edit.
        pass(
            &ctx,
            &mut app,
            vec![
                filter_key(Key::F, Modifiers::COMMAND),
                Event::Text("sshd".into()),
            ],
        );
        assert_eq!(app.table_filter_query(), Some("sshd"));
        assert!(ctx.memory(|m| m.has_focus(App::table_filter_id())));
        pass(&ctx, &mut app, vec![filter_key(Key::A, Modifiers::COMMAND)]);
        pass(&ctx, &mut app, native_cut_events());
        assert_eq!(app.table_filter.as_deref(), Some(""));
        assert!(!app.service_impact.is_open());
    }

    #[test]
    fn services_shortcuts_reject_unavailable_and_hidden_selections() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Services);
        pass(&ctx, &mut app, Vec::new());
        app.services.selected = Some("system/s1".into());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());

        click_service(&ctx, &mut app, "sshd.service", "system/s1");
        assert!(service_shortcut_commands(&ctx, &mut app, Key::S).is_empty());

        // Search blank still counts as a filter, even after clicking a row.
        pass(&ctx, &mut app, vec![filter_key(Key::F, Modifiers::COMMAND)]);
        assert!(app.table_filter.is_some());
        click_service(&ctx, &mut app, "sshd.service", "system/s1");
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.table_filter.is_none());
        assert!(app.selected_service_for_test().is_none());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());

        click_service(&ctx, &mut app, "sshd.service", "system/s1");
        pass(
            &ctx,
            &mut app,
            vec![
                filter_key(Key::F, Modifiers::COMMAND),
                Event::Text("bluetooth".into()),
            ],
        );
        assert!(app.selected_service_for_test().is_none());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Escape, Modifiers::NONE)],
        );
        click_service(&ctx, &mut app, "sshd.service", "system/s1");
        let mut readings = mc_magpie::synthetic_readings(0, 20);
        readings.system_services.remove(&1);
        app.apply_readings(readings);
        assert!(app.selected_service_for_test().is_none());
        app.services.selected = Some("user/s100".into());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());

        let mut readings = mc_magpie::synthetic_readings(0, 20);
        readings
            .system_services
            .insert(100, readings.user_services[&100].clone());
        app.apply_readings(readings);
        app.services_view.go_to("user/s100".into());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());

        app.apply_readings(mc_magpie::synthetic_readings(0, 20));
        click_service(&ctx, &mut app, "bluetooth.service", "system/s3");
        assert!(service_shortcut_commands(&ctx, &mut app, Key::R).is_empty());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::E).is_empty());
        assert!(service_shortcut_commands(&ctx, &mut app, Key::X).is_empty());
    }

    #[test]
    fn stop_restart_confirmation_guards_every_command_and_cancel_keys() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Services);
        let target = app
            .services
            .service_target(100)
            .expect("fixture user service");
        app.execute(&ctx, Command::Magpie(Request::RestartService(target.id)));
        assert!(app.service_impact.is_open());
        // A second raw command and tab navigation cannot replace the first question.
        app.execute(&ctx, Command::Magpie(Request::StopService(target.id)));
        app.execute(&ctx, Command::SetPage(MainPage::Processes));
        assert_eq!(app.page, MainPage::Services);
        let mut frame = pass(&ctx, &mut app, Vec::new());
        for _ in 0..3 {
            frame = pass(&ctx, &mut app, Vec::new());
        }
        let labels: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(shows(&frame, "Restart anyway"), "{labels:?}");
        assert!(!shows(&frame, "Stop anyway"));
        let mut commands = Vec::new();
        let _ = ctx.run_ui(
            RawInput {
                events: vec![
                    filter_key(Key::E, Modifiers::COMMAND),
                    filter_key(Key::R, Modifiers::COMMAND),
                    filter_key(Key::Delete, Modifiers::NONE),
                ],
                ..Default::default()
            },
            |ui| app.shortcuts(ui.ctx(), &mut commands),
        );
        assert!(
            commands.is_empty(),
            "ordinary shortcuts leaked through confirmation"
        );
        let _ = pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Escape, Modifiers::NONE)],
        );
        assert!(!app.service_impact.is_open());

        // Stopped-service Restart and Flatpak/fixture unsupported inspection still warn.
        let mut snapshot = mc_magpie::synthetic_readings(0, 20);
        snapshot.user_services.get_mut(&100).unwrap().running = false;
        snapshot.user_services.get_mut(&100).unwrap().pid = None;
        app.apply_readings(snapshot);
        app.execute(&ctx, Command::Magpie(Request::RestartService(100)));
        assert!(app.service_impact.is_open());
        let shown = pass(&ctx, &mut app, Vec::new());
        assert!(shows(&shown, "Restart anyway"));
        let _ = pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Enter, Modifiers::NONE)],
        );
        assert!(!app.service_impact.is_open());

        // Ambiguous and missing identities cannot become unrestricted raw IDs.
        let mut snapshot = mc_magpie::synthetic_readings(0, 20);
        snapshot
            .system_services
            .insert(100, snapshot.user_services[&100].clone());
        app.apply_readings(snapshot);
        assert!(app.services.service_target(100).is_none());
        app.execute(&ctx, Command::Magpie(Request::StopService(100)));
        assert!(app.service_impact.is_open()); // failure notice, not an actionable question
        let shown = pass(&ctx, &mut app, Vec::new());
        assert!(!shows(&shown, "Stop anyway"));
    }

    fn service_confirm_focused_input_is_pointer_only(
        action: mc_magpie::ServiceAction,
        title: &str,
    ) {
        for complete in [true, false] {
            for terminal_key in [None, Some(Key::Enter), Some(Key::Escape)] {
                let ctx = Context::default();
                let mut app = switching_app(&ctx, 20, MainPage::Services);
                click_service(&ctx, &mut app, "sshd.service", "system/s1");
                let target = app.services.service_target(1).expect("fixture service");
                let Some(Request::InspectServiceImpact { token, .. }) =
                    app.service_impact.ask(target.clone(), action)
                else {
                    panic!("no inspection");
                };
                if complete {
                    app.service_impact
                        .receive(token, &target, mc_magpie::ServiceImpact::default());
                } else {
                    app.service_impact.unavailable();
                }
                let mut frame = pass(&ctx, &mut app, Vec::new());
                for _ in 0..3 {
                    frame = pass(&ctx, &mut app, Vec::new());
                }
                let at = text_center(&frame, title).expect("visible confirmation");
                let key_event = |key, pressed| Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };
                let mut focused = false;
                for _ in 0..8 {
                    for pressed in [true, false] {
                        let frame = pass(&ctx, &mut app, vec![key_event(Key::Tab, pressed)]);
                        focused |= frame
                            .platform_output
                            .events
                            .iter()
                            .any(|e| e.widget_info().label.as_deref() == Some(title));
                    }
                    if focused {
                        break;
                    }
                }
                assert!(focused, "Tab never reached {title}");
                let focus = ctx.memory(|m| m.focused()).expect("confirmation focused");
                for pressed in [true, false] {
                    pass(&ctx, &mut app, vec![key_event(Key::Space, pressed)]);
                    assert!(
                        app.service_impact.pending_token_for_test().is_none(),
                        "Space dispatched {action:?} (complete={complete})"
                    );
                    assert!(
                        app.service_impact.is_open(),
                        "Space dismissed focused {title}"
                    );
                    assert!(ctx.memory(|m| m.has_focus(focus)));
                }
                if let Some(key) = terminal_key {
                    pass(&ctx, &mut app, vec![key_event(key, true)]);
                    assert!(app.service_impact.pending_token_for_test().is_none());
                    assert!(!app.service_impact.is_open(), "{key:?} must cancel");
                } else {
                    // Right mouse click is not an explicit primary confirmation.
                    for pressed in [true, false] {
                        pass(
                            &ctx,
                            &mut app,
                            vec![
                                Event::PointerMoved(at),
                                Event::PointerButton {
                                    pos: at,
                                    button: PointerButton::Secondary,
                                    pressed,
                                    modifiers: Modifiers::NONE,
                                },
                            ],
                        );
                    }
                    assert!(app.service_impact.pending_token_for_test().is_none());
                    assert!(app.service_impact.is_open());
                    pass(&ctx, &mut app, press(at));
                    assert!(app.service_impact.pending_token_for_test().is_none());
                    pass(&ctx, &mut app, release(at));
                    assert_eq!(app.service_impact.pending_token_for_test(), Some(token));
                }
            }
        }
    }

    #[test]
    fn service_confirm_stop_rejects_space_but_accepts_primary_pointer() {
        service_confirm_focused_input_is_pointer_only(
            mc_magpie::ServiceAction::Stop,
            "Stop anyway",
        );
    }

    #[test]
    fn service_confirm_restart_rejects_space_but_accepts_primary_pointer() {
        service_confirm_focused_input_is_pointer_only(
            mc_magpie::ServiceAction::Restart,
            "Restart anyway",
        );
    }

    #[test]
    fn receipt_frame_keeps_input_behind_service_modal_until_next_frame() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Services);
        app.execute(&ctx, Command::Magpie(Request::RestartService(100)));
        let mut frame = pass(&ctx, &mut app, Vec::new());
        for _ in 0..3 {
            frame = pass(&ctx, &mut app, Vec::new());
        }
        let at = text_center(&frame, "Restart anyway").expect("visible confirmation");
        let _ = pass(&ctx, &mut app, press(at));
        let _ = pass(&ctx, &mut app, release(at));
        let token = app
            .service_impact
            .pending_token_for_test()
            .expect("confirmed fixture action");
        // Draw the pending modal at least once before simulating a queued receipt.
        let _ = pass(&ctx, &mut app, Vec::new());

        app.handle_event(mc_magpie::Event::ServiceActionResult {
            token,
            accepted: true,
        });
        assert!(app.service_impact.is_open());
        app.execute(&ctx, Command::SetPage(MainPage::Processes));
        assert_eq!(app.page, MainPage::Services);
        let mut queued = Vec::new();
        let _ = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                events: vec![
                    filter_key(Key::Num1, Modifiers::COMMAND),
                    filter_key(Key::R, Modifiers::COMMAND),
                    filter_key(Key::E, Modifiers::COMMAND),
                    filter_key(Key::X, Modifiers::COMMAND),
                    filter_key(Key::A, Modifiers::COMMAND),
                    filter_key(Key::Delete, Modifiers::NONE),
                ],
                ..Default::default()
            },
            |ui| {
                // Capture app-level shortcut requests without touching a daemon;
                // App::ui still processes the same input frame afterwards.
                app.shortcuts(ui.ctx(), &mut queued);
                app.ui(ui);
            },
        );
        assert!(queued.is_empty(), "behind-modal app actions: {queued:?}");
        assert_eq!(app.page, MainPage::Services);
        assert!(app.service_impact.is_open());
        assert!(!app.dialogs.any_open());

        // Release the previous input on a later frame and ensure normal navigation
        // resumes; the receipt fence is not a permanent modal.
        let _ = pass(
            &ctx,
            &mut app,
            [Key::Num1, Key::R, Key::E, Key::X, Key::A, Key::Delete]
                .into_iter()
                .map(|key| Event::Key {
                    key,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: if key == Key::Delete {
                        Modifiers::NONE
                    } else {
                        Modifiers::COMMAND
                    },
                })
                .collect(),
        );
        assert!(!app.service_impact.is_open());
        let _ = pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Num1, Modifiers::COMMAND)],
        );
        assert_eq!(app.page, MainPage::Processes);
    }

    #[test]
    fn read_only_system_rows_cannot_open_process_properties_or_actions() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        let mut readings = mc_magpie::synthetic_readings(0, 20);
        readings.outside_memory = Some(Default::default());
        app.apply_readings(readings);
        let keys = app
            .apps
            .tree
            .nodes
            .iter()
            .filter(|node| {
                node.kind == mc_core::table::RowKind::OutsideMemory
                    || node.key == mc_core::table::SYSTEM_SECTION_KEY
            })
            .map(|node| node.key.clone())
            .collect::<Vec<_>>();
        assert!(keys.len() >= 2);
        for key in keys {
            app.apps.selected = Some(key.clone());
            assert!(app.apps.selected_pids().is_empty());
            assert!(
                app.apps
                    .process_action(Request::TerminateProcesses)
                    .is_none()
            );
            app.execute(&ctx, Command::OpenDialog(Dialog::ProcessDetails(key)));
            assert!(!app.dialogs.any_open());
        }
    }

    #[test]
    fn service_group_navigation_survives_a_previous_process_search() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        let mut r = mc_magpie::synthetic_readings(0, 20);
        for path in r.process_cgroups.values_mut() {
            *path = "/system.slice/sshd.service".into();
        }
        let key = "cgroups/hlocal/csystem.slice/csshd.service";
        app.apply_readings(r);
        pass(&ctx, &mut app, vec![]);
        pass(
            &ctx,
            &mut app,
            vec![
                filter_key(Key::F, Modifiers::COMMAND),
                Event::Text("sshd".into()),
            ],
        );
        assert_eq!(app.table_filter_query(), Some("sshd"));
        app.execute(&ctx, Command::GoToService("system/s1".into()));
        pass(&ctx, &mut app, vec![]);
        app.execute(&ctx, Command::GoToServiceGroup("system/s1".into()));
        pass(&ctx, &mut app, vec![]);
        assert!(app.table_filter.is_none());
        assert_eq!(app.apps.selected.as_deref(), Some(key));
        assert!(app.apps.expanded.contains(key));
    }

    #[test]
    fn table_search_is_opt_in_and_escape_restores_the_original_view() {
        for page in [MainPage::Processes, MainPage::Services] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 20, page);
            let original = pass(&ctx, &mut app, vec![]);
            assert!(!shows(&original, &i18n("Search")));
            let opened = pass(
                &ctx,
                &mut app,
                vec![
                    filter_key(Key::F, Modifiers::COMMAND),
                    Event::Text("program".into()),
                ],
            );
            assert!(shows(&opened, &i18n("Search")));
            assert!(ctx.memory(|m| m.has_focus(App::table_filter_id())));

            assert_eq!(app.table_filter_query(), Some("program"));
            if page == MainPage::Services {
                assert!(shows(&original, "sshd.service"));
                assert!(
                    !shows(&opened, "sshd.service"),
                    "nonmatching service is hidden"
                );
            }
            pass(
                &ctx,
                &mut app,
                vec![
                    filter_key(Key::A, Modifiers::COMMAND),
                    Event::Text("replacement".into()),
                ],
            );
            assert_eq!(app.table_filter_query(), Some("replacement"));
            assert!(!app.dialogs.any_open(), "Ctrl+A belongs to the text field");
            pass(
                &ctx,
                &mut app,
                vec![filter_key(Key::Escape, Modifiers::NONE)],
            );
            assert!(app.table_filter.is_none());
            assert!(!ctx.memory(|m| m.has_focus(App::table_filter_id())));
            let closed = pass(&ctx, &mut app, vec![]);
            assert!(!shows(&closed, &i18n("Search")));
            if page == MainPage::Services {
                assert!(shows(&closed, "sshd.service"));
            }
            let heading = i18n("Name");
            assert!(text_center(&original, &heading).is_some());
            assert_eq!(
                text_center(&closed, &heading),
                text_center(&original, &heading)
            );
        }
    }

    #[test]
    fn table_search_from_view_menu_focuses_the_field_after_the_click() {
        for page in [MainPage::Processes, MainPage::Services] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 100, page);
            let default = pass(&ctx, &mut app, vec![]);
            let view = text_center(&default, &i18n("View")).unwrap();
            pass(&ctx, &mut app, vec![Event::PointerMoved(view)]);
            pass(&ctx, &mut app, press(view));
            pass(&ctx, &mut app, release(view));
            let menu = pass(&ctx, &mut app, vec![]);
            let search = text_center(&menu, &i18n("Search")).expect("View menu contains Search");
            pass(&ctx, &mut app, vec![Event::PointerMoved(search)]);
            pass(&ctx, &mut app, press(search));
            pass(&ctx, &mut app, release(search));
            assert!(
                app.table_filter.is_some(),
                "View menu must open the search strip"
            );

            pass(&ctx, &mut app, vec![]);
            assert!(ctx.memory(|m| m.has_focus(App::table_filter_id())));
            pass(&ctx, &mut app, vec![Event::Text("query".into())]);
            assert_eq!(app.table_filter_query(), Some("query"));
        }
    }

    #[test]
    fn table_search_keeps_a_deep_match_named() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        let mut data = mc_magpie::synthetic_readings(0, 20);
        data.running_apps.clear();
        for pid in 101..=112 {
            let previous_parent = data.running_processes[&pid].parent;
            if let Some(parent) = data.running_processes.get_mut(&previous_parent) {
                parent.children.retain(|child| *child != pid);
            }
            data.running_processes.get_mut(&pid).unwrap().parent = pid - 1;
            data.running_processes
                .get_mut(&(pid - 1))
                .unwrap()
                .children
                .push(pid);
        }
        data.running_processes.get_mut(&110).unwrap().exe = "/usr/bin/deep-node".into();
        app.apply_readings(data);
        app.apps.collapse_all();
        let original = pass(&ctx, &mut app, vec![]);
        assert!(!shows(&original, "deep-node"));
        let filtered = pass(
            &ctx,
            &mut app,
            vec![
                filter_key(Key::F, Modifiers::COMMAND),
                Event::Text("110".into()),
            ],
        );
        assert!(
            shows(&filtered, "deep-node"),
            "a selectable deep match must display its name"
        );
    }

    #[test]
    fn expanded_deep_process_tree_retains_names_in_the_name_column() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 14, MainPage::Processes);
        let mut data = mc_magpie::synthetic_readings(0, 14);
        data.running_apps.clear();
        data.process_cgroups.clear();
        for pid in 101..=112 {
            let previous_parent = data.running_processes[&pid].parent;
            if let Some(parent) = data.running_processes.get_mut(&previous_parent) {
                parent.children.retain(|child| *child != pid);
            }
            data.running_processes.get_mut(&pid).unwrap().parent = pid - 1;
            data.running_processes
                .get_mut(&(pid - 1))
                .unwrap()
                .children
                .push(pid);
        }
        data.running_processes.get_mut(&110).unwrap().exe = "/usr/bin/deep-node".into();
        app.apply_readings(data);
        app.apps.expand_all();
        let expanded = pass(&ctx, &mut app, vec![]);
        let center = text_center(&expanded, "deep-node")
            .expect("deep unfiltered process must display a selectable name");
        assert!(center.x < 235., "name must be in the Name column");
    }

    #[test]
    fn process_search_clicks_target_only_the_visible_pid_not_its_group() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 100, MainPage::Processes);
        app.apps.collapse_all();
        let unfiltered = pass(&ctx, &mut app, vec![]);
        assert!(!shows(&unfiltered, "worker-0000"), "the group is collapsed");
        let filtered = pass(
            &ctx,
            &mut app,
            vec![
                filter_key(Key::F, Modifiers::COMMAND),
                Event::Text("app-100".into()),
            ],
        );
        let process = text_center(&filtered, "worker-0000").unwrap();
        let group = text_center(&filtered, "app-100.scope").unwrap();
        pass(&ctx, &mut app, press(process));
        pass(&ctx, &mut app, release(process));
        assert_eq!(app.apps.selected_pids(), [100]);
        pass(&ctx, &mut app, press(group));
        pass(&ctx, &mut app, release(group));
        assert!(app.apps.selected_pids().is_empty());
    }

    #[test]
    fn table_search_does_not_open_in_details_or_compact_mode() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Details);
        pass(&ctx, &mut app, vec![filter_key(Key::F, Modifiers::COMMAND)]);
        assert!(app.table_filter.is_none());
        app.set_page(MainPage::Processes);
        app.toggle_fewer_details(&ctx);
        pass(&ctx, &mut app, vec![filter_key(Key::F, Modifiers::COMMAND)]);
        assert!(app.table_filter.is_none());
    }

    #[test]
    fn table_search_suppresses_stale_global_actions_and_tab_switch_clears_it() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        pass(&ctx, &mut app, vec![]);
        // Even a blank field can gain focus in the same pass as a key press.
        app.table_filter = Some(String::new());
        app.apps.selected = app
            .apps
            .tree
            .nodes
            .iter()
            .find(|node| node.kind == mc_core::table::RowKind::Process && node.pid != 0)
            .map(|node| node.key.clone());
        assert!(
            app.apps.selected.is_some(),
            "fixture must have a selected target"
        );
        let mut commands = vec![];
        let _ = ctx.run_ui(
            RawInput {
                events: vec![
                    filter_key(Key::Delete, Modifiers::NONE),
                    filter_key(Key::E, Modifiers::COMMAND),
                    filter_key(Key::X, Modifiers::COMMAND),
                ],
                ..Default::default()
            },
            |_| app.shortcuts(&ctx, &mut commands),
        );
        assert!(commands.is_empty());
        app.set_page(MainPage::Details);
        assert!(app.table_filter.is_none());
        assert!(app.apps.selected.is_none());
    }

    #[test]
    fn tab_press_shows_the_new_page_in_the_same_pass() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        let output = pass(&ctx, &mut app, vec![]);
        let performance = text_center(&output, &MainPage::Performance.label()).unwrap();
        let processes = text_center(&output, &MainPage::Processes.label()).unwrap();
        assert!(!shows(&output, &i18n("Utilization")));

        // Press only: the button is still held, yet this very pass draws the Performance page
        let output = pass(&ctx, &mut app, press(performance));
        assert_eq!(app.page, MainPage::Performance);
        assert!(shows(&output, &i18n("Utilization")));
        assert_eq!(app.config.window_selected_page, "performance-page");
        // Releasing over the now selected tab changes nothing
        pass(&ctx, &mut app, release(performance));
        assert_eq!(app.page, MainPage::Performance);

        // And straight back, again on the press
        let output = pass(&ctx, &mut app, press(processes));
        assert_eq!(app.page, MainPage::Processes);
        assert!(!shows(&output, &i18n("Utilization")));
        pass(&ctx, &mut app, release(processes));
    }

    #[test]
    fn shortcut_switches_page_in_the_same_pass() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        pass(&ctx, &mut app, vec![]);
        let output = pass(
            &ctx,
            &mut app,
            vec![Event::Key {
                key: Key::Num2,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
        );
        assert_eq!(app.page, MainPage::Performance);
        assert!(shows(&output, &i18n("Utilization")));
    }

    #[test]
    fn tab_press_under_an_open_menu_does_not_switch() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        let output = pass(&ctx, &mut app, vec![]);
        let view = text_center(&output, &i18n("View")).unwrap();
        let performance = text_center(&output, &MainPage::Performance.label()).unwrap();
        // Open the View menu; its popup covers the tab strip below the menu bar
        pass(&ctx, &mut app, press(view));
        pass(&ctx, &mut app, release(view));
        pass(&ctx, &mut app, vec![]);
        assert!(
            ctx.layer_id_at(performance)
                .is_some_and(|layer| layer.order != egui::Order::Background),
            "the View menu should cover the Performance tab"
        );
        pass(&ctx, &mut app, press(performance));
        assert_eq!(app.page, MainPage::Processes);
    }

    /// Pass times of rapid switching between Processes and Performance:
    /// `cargo test -p mc-ui --release -- --ignored --nocapture rapid_tab_switching`
    #[test]
    #[ignore = "timing report, not a check"]
    fn rapid_tab_switching_pass_times() {
        let ctx = Context::default();
        ctx.set_fonts(crate::win10::fonts::Fonts::discover().definitions());
        let mut app = switching_app(&ctx, 600, MainPage::Processes);
        let output = pass(&ctx, &mut app, vec![]);
        let tabs = [
            text_center(&output, &MainPage::Performance.label()).unwrap(),
            text_center(&output, &MainPage::Processes.label()).unwrap(),
        ];
        for _ in 0..5 {
            pass(&ctx, &mut app, vec![]);
        }
        // UI pass plus tessellation: everything before the GPU upload
        let frame = |app: &mut App, events| {
            let started = Instant::now();
            let output = pass(&ctx, app, events);
            ctx.tessellate(output.shapes, output.pixels_per_point);
            started.elapsed().as_secs_f64() * 1000.
        };
        let steady: Vec<f64> = (0..40).map(|_| frame(&mut app, vec![])).collect();
        let mut switches = vec![];
        for i in 0..40 {
            let at = tabs[i % 2];
            switches.push(frame(&mut app, press(at)));
            frame(&mut app, release(at));
        }
        let stats = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            (v[v.len() / 2], v[v.len() * 95 / 100], v[v.len() - 1])
        };
        eprintln!("steady frame ms p50/p95/max: {:.2?}", stats(steady));
        eprintln!("switch frame ms p50/p95/max: {:.2?}", stats(switches));
    }
    /// Fixture only: collect shortcuts without executing any host command.
    #[test]
    fn pr26_modal_shortcuts_belong_only_to_the_active_modal() {
        for kind in ["about", "hardware", "language", "eject", "smart", "fatal"] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 20, MainPage::Processes);
            app.apps.selected = app
                .apps
                .tree
                .nodes
                .iter()
                .find(|n| n.kind == mc_core::table::RowKind::Process && n.pid > 1)
                .map(|n| n.key.clone());
            assert!(app.apps.selected.is_some());
            match kind {
                "about" => app.open_dialog_for_test(Some(Dialog::About)),
                "hardware" => app.open_hardware_dialog_for_test(),
                "language" => app.open_language_dialog_for_test(),
                "eject" => app.handle_event(mc_magpie::Event::EjectResult {
                    disk_id: "fixture".into(),
                    result: Err(mc_magpie::ErrorEjectFailed { blockers: vec![] }),
                }),
                "smart" => app.handle_event(mc_magpie::Event::SmartData {
                    disk_id: "fixture".into(),
                    data: None,
                }),
                "fatal" => app.fatal = Some("fixture fatal".into()),
                _ => unreachable!(),
            }
            // Do not call fatal_dialog itself (its real Quit intentionally exits).
            let mut commands = vec![];
            let mut output = ctx.run_ui(
                RawInput {
                    events: vec![
                        filter_key(Key::X, Modifiers::COMMAND),
                        filter_key(Key::Delete, Modifiers::NONE),
                        filter_key(Key::A, Modifiers::COMMAND),
                        filter_key(Key::F5, Modifiers::NONE),
                        filter_key(Key::Num2, Modifiers::COMMAND),
                    ],
                    ..Default::default()
                },
                |_| app.shortcuts(&ctx, &mut commands),
            );
            output.textures_delta.clear();
            assert!(commands.is_empty(), "{kind}: leaked {commands:?}");
            assert_eq!(app.page, MainPage::Processes, "{kind}: navigation leaked");
        }
    }

    #[test]
    fn pr26_opening_modal_cannot_click_through_to_previous_frame_tab() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        let frame = pass(&ctx, &mut app, vec![]);
        let tab = text_center(&frame, &MainPage::Performance.label()).expect("tab");
        app.open_dialog_for_test(Some(Dialog::About));
        // A backend notification or dialog open can happen after the previous hit test.
        pass(&ctx, &mut app, press(tab));
        pass(&ctx, &mut app, release(tab));
        assert_eq!(app.page, MainPage::Processes);
        assert!(app.dialogs.any_open());
    }

    #[test]
    fn pr26_one_stacked_modal_closes_and_the_closing_pass_stays_fenced() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        app.open_dialog_for_test(Some(Dialog::About));
        app.open_dialog_for_test(Some(Dialog::KeyboardShortcuts));
        for _ in 0..4 {
            pass(&ctx, &mut app, vec![]);
        }
        let mut commands = vec![];
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                events: vec![
                    filter_key(Key::Enter, Modifiers::NONE),
                    filter_key(Key::Q, Modifiers::COMMAND),
                ],
                ..Default::default()
            },
            |ui| {
                app.ui(ui);
                // Exercise the same pass *after* the front dialog has closed.
                app.shortcuts(ui.ctx(), &mut commands);
            },
        );
        output.textures_delta.clear();
        assert!(commands.is_empty(), "behind modal {commands:?}");
        assert!(!app.quit);
        assert!(app.dialogs.any_open(), "Enter closed both modals");
        // The lower Area has never been shown. Its first pass is an invisible
        // sizing pass in egui; allow the normal repaint before probing ink.
        let mut frame = pass(&ctx, &mut app, vec![]);
        for _ in 0..3 {
            frame = pass(&ctx, &mut app, vec![]);
        }
        assert!(app.dialogs.any_open());
        assert!(shows(&frame, "Based on Mission Center"));
        assert!(!shows(&frame, "Keyboard Shortcuts"));
    }

    #[test]
    fn pr26_async_eject_receipt_holds_the_input_fence() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        app.handle_event(mc_magpie::Event::EjectResult {
            disk_id: "fixture".into(),
            result: Err(mc_magpie::ErrorEjectFailed { blockers: vec![] }),
        });
        for _ in 0..3 {
            pass(&ctx, &mut app, vec![]);
        }
        app.handle_event(mc_magpie::Event::EjectResult {
            disk_id: "fixture".into(),
            result: Ok(()),
        });
        assert!(!app.dialogs.any_open());
        // The real event is consumed before drawing. The formerly covered tab
        // must not activate until the following input frame.
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Num2, Modifiers::COMMAND)],
        );
        assert_eq!(app.page, MainPage::Processes);
        let key_up = Event::Key {
            key: Key::Num2,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        pass(&ctx, &mut app, vec![key_up]);
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Num2, Modifiers::COMMAND)],
        );
        assert_eq!(app.page, MainPage::Performance);
    }

    #[test]
    fn pr26_nonmodal_run_task_requires_focused_enter() {
        for scenario in [
            "already unfocused",
            "outside click and Enter",
            "focused Enter",
        ] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 8, MainPage::Processes);
            app.open_dialog_for_test(None);
            app.run_task = Some("never-execute-fixture".into());
            for _ in 0..4 {
                pass(&ctx, &mut app, vec![]);
            }
            let field = egui::Id::new("run-task-field");
            assert!(ctx.memory(|m| m.has_focus(field)));
            let mut events = Vec::new();
            if scenario == "already unfocused" {
                // Egui intentionally keeps lost_focus true for two frames.
                ctx.memory_mut(|m| m.surrender_focus(field));
                assert!(!ctx.memory(|m| m.has_focus(field)));
            } else if scenario == "outside click and Enter" {
                let outside = Pos2::new(8., 8.);
                events.extend([
                    Event::PointerMoved(outside),
                    Event::PointerButton {
                        pos: outside,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    Event::PointerButton {
                        pos: outside,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            events.push(filter_key(Key::Enter, Modifiers::NONE));
            // Exercise the real dialog function, collecting the command enum
            // ONLY. Never call App::execute or launch an OS process in this probe.
            let mut commands = Vec::new();
            let mut output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                    events,
                    ..Default::default()
                },
                |ui| app.run_task_dialog(ui.ctx(), &mut commands),
            );
            output.textures_delta.clear();
            if scenario == "focused Enter" {
                assert_eq!(
                    commands,
                    vec![Command::RunTask("never-execute-fixture".into())],
                    "{scenario}",
                );
                assert!(app.run_task.is_none());
            } else {
                assert!(commands.is_empty(), "{scenario}: queued {commands:?}");
                assert_eq!(app.run_task.as_deref(), Some("never-execute-fixture"));
            }
        }
    }

    #[test]
    fn pr26_nonmodal_pointer_focus_transition_blocks_background_kill() {
        for kind in ["run-task", "process-details"] {
            for pointer_into_dialog in [true, false] {
                let ctx = Context::default();
                let mut app = switching_app(&ctx, 20, MainPage::Processes);
                app.apps.selected = app
                    .apps
                    .tree
                    .nodes
                    .iter()
                    .find(|n| n.kind == mc_core::table::RowKind::Process && n.pid > 1)
                    .map(|n| n.key.clone());
                assert!(!app.apps.selected_pids().is_empty());
                if kind == "run-task" {
                    app.open_dialog_for_test(None);
                } else {
                    app.open_dialog_for_test(Some(Dialog::ProcessDetails(
                        app.apps.selected.clone().expect("fixture process"),
                    )));
                }
                let mut rendered = pass(&ctx, &mut app, vec![]);
                for _ in 0..3 {
                    rendered = pass(&ctx, &mut app, vec![]);
                }
                if let Some(focus) = ctx.memory(|m| m.focused()) {
                    ctx.memory_mut(|m| m.surrender_focus(focus));
                }
                assert!(ctx.memory(|m| m.focused().is_none()));
                let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::new(kind));
                let at = if kind == "run-task" {
                    ctx.read_response(egui::Id::new("run-task-field"))
                        .expect("visible command field")
                        .rect
                        .center()
                } else {
                    text_center(&rendered, "Close").expect("visible Properties Close")
                };
                assert_eq!(
                    ctx.layer_id_at(at),
                    Some(layer),
                    "{kind}: real dialog hitbox"
                );
                let mut events = Vec::new();
                if pointer_into_dialog {
                    events.extend([
                        Event::PointerMoved(at),
                        Event::PointerButton {
                            pos: at,
                            button: PointerButton::Primary,
                            pressed: true,
                            modifiers: Modifiers::NONE,
                        },
                        Event::PointerButton {
                            pos: at,
                            button: PointerButton::Primary,
                            pressed: false,
                            modifiers: Modifiers::NONE,
                        },
                    ]);
                }
                events.push(filter_key(Key::X, Modifiers::COMMAND));
                events.push(filter_key(Key::Delete, Modifiers::NONE));
                // App::shortcuts is called before the pending pointer focus
                // transfer is handled by the actual dialog draw. Collect its
                // typed commands, never dispatch them to the host.
                let mut commands = Vec::new();
                let mut output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 705.))),
                        events,
                        ..Default::default()
                    },
                    |_| app.shortcuts(&ctx, &mut commands),
                );
                output.textures_delta.clear();
                if pointer_into_dialog {
                    assert!(commands.is_empty(), "{kind}: leaked {commands:?}");
                } else {
                    assert!(
                        commands.iter().any(|command| matches!(command,
                            Command::Magpie(Request::KillProcesses(pids)) if !pids.is_empty()
                        )),
                        "{kind}: unrelated main-window shortcut must remain usable"
                    );
                }
            }
        }
    }

    #[test]
    fn pr26_nonmodal_run_task_does_not_send_process_shortcuts_or_reclaim_focus() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        app.open_dialog_for_test(None);
        for _ in 0..4 {
            pass(&ctx, &mut app, vec![]);
        }
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("run-task-field"))));
        let mut commands = vec![];
        let _ = ctx.run_ui(
            RawInput {
                events: vec![
                    filter_key(Key::X, Modifiers::COMMAND),
                    filter_key(Key::Q, Modifiers::COMMAND),
                ],
                ..Default::default()
            },
            |_| app.shortcuts(&ctx, &mut commands),
        );
        assert!(commands.is_empty());
        // A real click outside the dialog goes to the main window.
        let frame = pass(&ctx, &mut app, vec![]);
        let tab = text_center(&frame, &MainPage::Performance.label()).expect("tab");
        pass(&ctx, &mut app, press(tab));
        pass(&ctx, &mut app, release(tab));
        assert_eq!(app.page, MainPage::Performance);
        assert!(app.run_task.is_some(), "open nonmodal was dismissed");
        assert!(!ctx.memory(|m| m.has_focus(egui::Id::new("run-task-field"))));
    }
    #[test]
    fn pr26_language_modal_does_not_close_or_activate_background_dialog() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        app.open_dialog_for_test(Some(Dialog::About));
        app.open_language_dialog_for_test();
        for _ in 0..4 {
            pass(&ctx, &mut app, vec![]);
        }
        assert!(app.dialogs.any_open());
        assert!(app.language_search.is_some());
        // Force no focused widget to exercise default Enter ownership, not text edit.
        if let Some(focus) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(focus));
        }
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Enter, Modifiers::NONE)],
        );
        assert!(
            app.dialogs.any_open(),
            "Enter in Language dismissed lower About"
        );
        assert!(app.language_search.is_some());
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Escape, Modifiers::NONE)],
        );
        assert!(app.language_search.is_none());
        // Newly exposed Area sizes invisibly on its first pass.
        let mut shown = pass(&ctx, &mut app, vec![]);
        for _ in 0..3 {
            shown = pass(&ctx, &mut app, vec![]);
        }
        assert!(app.dialogs.any_open());
        assert!(shows(&shown, "Based on Mission Center"));
    }
    #[test]
    fn pr26_modal_process_kill_shortcuts_never_dispatch() {
        for kind in ["about", "hardware", "eject", "fatal"] {
            let ctx = Context::default();
            let mut app = switching_app(&ctx, 20, MainPage::Processes);
            app.apps.selected = app
                .apps
                .tree
                .nodes
                .iter()
                .find(|n| n.kind == mc_core::table::RowKind::Process && n.pid > 1)
                .map(|n| n.key.clone());
            assert!(
                !app.apps.selected_pids().is_empty(),
                "fixture must have a valid kill target"
            );
            match kind {
                "about" => app.open_dialog_for_test(Some(Dialog::About)),
                "hardware" => app.open_hardware_dialog_for_test(),
                "eject" => app.handle_event(mc_magpie::Event::EjectResult {
                    disk_id: "fixture".into(),
                    result: Err(mc_magpie::ErrorEjectFailed { blockers: vec![] }),
                }),
                "fatal" => app.fatal = Some("fixture".into()),
                _ => unreachable!(),
            }
            // No simultaneous navigation: exercise the destructive process branch.
            // Collect typed commands only, never dispatch them to any daemon.
            let mut commands = vec![];
            let mut output = ctx.run_ui(
                RawInput {
                    events: vec![
                        filter_key(Key::X, Modifiers::COMMAND),
                        filter_key(Key::Delete, Modifiers::NONE),
                    ],
                    ..Default::default()
                },
                |_| app.shortcuts(&ctx, &mut commands),
            );
            output.textures_delta.clear();
            assert!(commands.is_empty(), "{kind}: leaked {commands:?}");
        }
    }

    #[test]
    fn pr26_held_enter_does_not_close_the_next_modal() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        app.open_dialog_for_test(Some(Dialog::About));
        app.open_dialog_for_test(Some(Dialog::KeyboardShortcuts));
        for _ in 0..4 {
            pass(&ctx, &mut app, vec![]);
        }
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Enter, Modifiers::NONE)],
        );
        assert!(app.dialogs.any_open());
        // Emulate key autorepeat without a release while newly showing About.
        for _ in 0..5 {
            pass(
                &ctx,
                &mut app,
                vec![Event::Key {
                    key: Key::Enter,
                    physical_key: Some(Key::Enter),
                    pressed: true,
                    repeat: true,
                    modifiers: Modifiers::NONE,
                }],
            );
            assert!(app.dialogs.any_open(), "held Enter closed the next dialog");
        }
        pass(
            &ctx,
            &mut app,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        pass(
            &ctx,
            &mut app,
            vec![filter_key(Key::Enter, Modifiers::NONE)],
        );
        assert!(
            !app.dialogs.any_open(),
            "a new Enter press must close About"
        );
    }

    #[test]
    fn pr26_nonmodal_focused_buttons_own_keyboard_shortcuts() {
        let ctx = Context::default();
        let mut app = switching_app(&ctx, 20, MainPage::Processes);
        app.open_dialog_for_test(None);
        for _ in 0..4 {
            pass(&ctx, &mut app, vec![]);
        }
        let mut focused = false;
        for _ in 0..8 {
            for pressed in [true, false] {
                let frame = pass(
                    &ctx,
                    &mut app,
                    vec![Event::Key {
                        key: Key::Tab,
                        physical_key: Some(Key::Tab),
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }],
                );
                focused |= frame
                    .platform_output
                    .events
                    .iter()
                    .any(|e| e.widget_info().label.as_deref() == Some("Cancel"));
            }
            if focused {
                break;
            }
        }
        assert!(focused, "Tab never reached Run task Cancel");
        let mut commands = vec![];
        let mut output = ctx.run_ui(
            RawInput {
                events: vec![
                    filter_key(Key::Q, Modifiers::COMMAND),
                    filter_key(Key::A, Modifiers::COMMAND),
                ],
                ..Default::default()
            },
            |_| app.shortcuts(&ctx, &mut commands),
        );
        output.textures_delta.clear();
        assert!(
            commands.is_empty(),
            "focused dialog button leaked {commands:?}"
        );
    }
}
