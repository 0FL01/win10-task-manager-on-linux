/* apps/taskmanager/src/main.rs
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

#[cfg(all(feature = "production-logging", feature = "diagnostic-profile"))]
compile_error!(
    "production-logging and diagnostic-profile are mutually exclusive; use --no-default-features for diagnostic builds"
);

#[cfg(all(
    not(debug_assertions),
    not(feature = "production-logging"),
    not(feature = "diagnostic-profile")
))]
compile_error!("release builds require production-logging or explicit diagnostic-profile");

#[cfg(all(feature = "production-logging", not(debug_assertions)))]
const _: () = assert!(
    matches!(log::STATIC_MAX_LEVEL, log::LevelFilter::Warn),
    "production releases must statically cap logging at Warn"
);

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mc_core::config::Config;
use mc_ui::app::WindowOutput;
use mc_ui::{AlwaysOnTopError, AlwaysOnTopMode, AlwaysOnTopResult, App, AppOptions, DataSource};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
mod kwin_always_on_top;
#[cfg(target_os = "linux")]
mod wayland_output;

const APP_ID: &str = "io.github.taskmanager.TaskManager";

/// egui makes its font atlas as wide as the largest texture the GPU supports (16384 on
/// current desktop drivers) and at least 32 rows high: a 2 MiB image kept in memory for the
/// whole run. The interface's glyphs fill about 20 rows of 2048 pixels, and the atlas can
/// still grow to 2048×2048; every other texture (icons) is far smaller.
const MAX_TEXTURE_SIDE: usize = 2048;

struct Args {
    fixture: Option<PathBuf>,
    dump: Option<(usize, PathBuf)>,
    renderer: Option<String>,
    perf_overlay: bool,
    no_config: bool,
    memory_preview: bool,
    stats_file: Option<PathBuf>,
    bench_seconds: Option<f64>,
    synthetic: Option<usize>,
}

fn usage() -> ! {
    println!(
        "taskmanager [--renderer wgpu|glow] [--fixture DIR] [--dump-readings N DIR]\n\
         \x20             [--synthetic PROCESSES] [--perf-overlay] [--no-config] [--memory-preview]\n\
         \x20             [--stats-file FILE] [--bench-seconds SECONDS]"
    );
    std::process::exit(0);
}

fn parse_args() -> Args {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(args: impl IntoIterator<Item = String>) -> Args {
    let mut it = args.into_iter();
    let mut args = Args {
        fixture: None,
        dump: None,
        renderer: None,
        perf_overlay: false,
        no_config: false,
        memory_preview: false,
        stats_file: None,
        bench_seconds: None,
        synthetic: None,
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--fixture" => args.fixture = it.next().map(PathBuf::from),
            "--dump-readings" => {
                let n = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or_else(|| usage());
                let dir = it.next().map(PathBuf::from).unwrap_or_else(|| usage());
                args.dump = Some((n, dir));
            }
            "--renderer" => args.renderer = it.next(),
            "--perf-overlay" => args.perf_overlay = true,
            "--no-config" => args.no_config = true,
            "--memory-preview" => {
                args.memory_preview = true;
                args.no_config = true;
            }
            "--stats-file" => args.stats_file = it.next().map(PathBuf::from),
            "--bench-seconds" => args.bench_seconds = it.next().and_then(|s| s.parse().ok()),
            "--synthetic" => args.synthetic = it.next().and_then(|s| s.parse().ok()),
            "-h" | "--help" => usage(),
            _ => {}
        }
    }
    args
}

fn locale_dir() -> PathBuf {
    std::env::var_os("MC_LOCALEDIR")
        .map(PathBuf::from)
        .or_else(|| option_env!("MC_LOCALEDIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/usr/share/locale"))
}

/// Records `n` snapshots from the real daemon into a fixture directory.
fn dump_readings(n: usize, dir: PathBuf) {
    let client = mc_magpie::MagpieClient::new(Arc::new(|| {}));
    let mut readings = Vec::with_capacity(n);
    let mut icons = HashMap::new();
    let deadline = Instant::now() + Duration::from_secs(30 + n as u64 * 3);
    while readings.len() < n && Instant::now() < deadline {
        while let Some(event) = client.try_event() {
            match event {
                mc_magpie::Event::IconsReady(i) => icons.extend(i),
                mc_magpie::Event::Fatal(msg) => {
                    eprintln!("{msg}");
                    std::process::exit(1);
                }
                _ => {}
            }
        }
        if let Some(r) = client.take_readings() {
            readings.push(r);
            eprintln!("captured {}/{n}", readings.len());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    match mc_magpie::write_fixture_dir(&dir, &readings, &icons) {
        Ok(()) => println!("wrote {} readings to {}", readings.len(), dir.display()),
        Err(e) => {
            eprintln!("failed to write fixtures: {e}");
            std::process::exit(1);
        }
    }
}

struct Shell {
    app: App,
    #[cfg(target_os = "linux")]
    output: Option<wayland_output::WaylandOutput>,
    #[cfg(target_os = "linux")]
    always_on_top: Option<kwin_always_on_top::Worker>,
    #[cfg(target_os = "linux")]
    instance: Option<desktop::Instance>,
    #[cfg(target_os = "linux")]
    shortcuts: Option<desktop::Shortcuts>,
    stats_file: Option<PathBuf>,
    quit_at: Option<Instant>,
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        raw_input.max_texture_side = raw_input
            .max_texture_side
            .map(|side| side.min(MAX_TEXTURE_SIDE));
    }
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "linux")]
        {
            if self
                .instance
                .as_ref()
                .is_some_and(desktop::Instance::take_activation)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if let Some(worker) = &self.shortcuts {
                while let Some(result) = worker.try_result() {
                    self.app.finish_launch_shortcuts(result);
                }
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(worker) = &mut self.always_on_top {
            while let Some(result) = worker.try_result() {
                self.app.finish_always_on_top(result);
            }
        }
        #[cfg(target_os = "linux")]
        let output = self
            .output
            .as_mut()
            .map_or(WindowOutput::Available, |output| {
                output.observe(_frame.winit_window().and_then(|w| w.current_monitor()))
            });
        #[cfg(not(target_os = "linux"))]
        let output = WindowOutput::Available;
        self.app.logic_on_output(ctx, output);
        self.submit_always_on_top();
        // A hidden window or a stalled telemetry source may not deliver a
        // sample at the benchmark deadline. Use egui's deadline wake-up only
        // for an active benchmark; ordinary runs do not acquire a polling timer.
        handle_benchmark_deadline(ctx, self.quit_at, Instant::now());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
        self.submit_always_on_top();
    }

    #[cfg(feature = "glow")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.write_stats();
    }

    #[cfg(not(feature = "glow"))]
    fn on_exit(&mut self) {
        self.write_stats();
    }
}

fn handle_benchmark_deadline(ctx: &egui::Context, quit_at: Option<Instant>, now: Instant) {
    if let Some(at) = quit_at {
        let remaining = at.saturating_duration_since(now);
        if remaining.is_zero() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint_after(remaining);
        }
    }
}

impl Shell {
    fn submit_always_on_top(&mut self) {
        if let Some(settings) = self.app.take_launch_request() {
            #[cfg(target_os = "linux")]
            let submitted = self
                .shortcuts
                .as_ref()
                .is_some_and(|worker| worker.submit(settings));
            #[cfg(not(target_os = "linux"))]
            let submitted = false;
            if !submitted {
                self.app.finish_launch_shortcuts(Err(
                    "Desktop launch integration is unavailable in this session.".into(),
                ));
            }
        }
        if let Some(request) = self.app.take_always_on_top_request() {
            #[cfg(target_os = "linux")]
            if self
                .always_on_top
                .as_mut()
                .is_some_and(|worker| worker.submit(request))
            {
                return;
            }
            self.app.finish_always_on_top(AlwaysOnTopResult {
                id: request.id,
                actual: None,
                error: Some(AlwaysOnTopError::Failed),
            });
        }
    }

    fn write_stats(&self) {
        if let Some(path) = &self.stats_file {
            let (p50, p95) = self.app.stats.percentiles();
            let mut text = format!(
                "frames={}\npasses={}\nreadings_applied={}\nui_pass_p50_ms={p50:.3}\nui_pass_p95_ms={p95:.3}\n",
                self.app.stats.frames, self.app.stats.passes, self.app.stats.readings_applied
            );
            let mut causes: Vec<_> = self.app.stats.repaint_causes.iter().collect();
            causes.sort_by(|a, b| b.1.cmp(a.1));
            for (cause, n) in causes {
                text.push_str(&format!("cause {n} {cause}\n"));
            }
            let _ = std::fs::write(path, text);
        }
    }
}

/// egui_glow compiles all of its shaders while it creates the painter, before the app exists.
/// Mesa keeps its GLSL built-in function library (5.8 MB of heap on radeonsi) for the lifetime
/// of the context unless the application releases the compiler; a later compilation would
/// simply load it again.
#[cfg(feature = "glow")]
fn release_shader_compiler(cc: &eframe::CreationContext<'_>) {
    let Some(get_proc_address) = &cc.get_proc_address else {
        return;
    };
    let address = get_proc_address(c"glReleaseShaderCompiler");
    if address.is_null() {
        return;
    }
    // SAFETY: the address was resolved for the context that is current on this thread, and
    // glReleaseShaderCompiler takes no arguments (GL 4.1 / ARB_ES2_compatibility).
    unsafe {
        let release: unsafe extern "system" fn() = std::mem::transmute(address);
        release();
    }
}

fn main() -> eframe::Result {
    mc_magpie::footprint::configure();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let _profile_reporter = mc_magpie::profile::Reporter::start();
    let startup = mc_magpie::profile::Span::new(mc_magpie::profile::Phase::Startup);
    let args = parse_args();

    if let Some((n, dir)) = args.dump {
        dump_readings(n, dir);
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    let mut instance = if !args.no_config && args.synthetic.is_none() && args.fixture.is_none() {
        match desktop::Instance::claim() {
            Ok(Some(instance)) => Some(instance),
            Ok(None) => return Ok(()),
            Err(desktop::ClaimError::BusUnavailable(error)) => {
                log::warn!("Desktop activation unavailable: {error}");
                None
            }
            Err(desktop::ClaimError::Failed(error)) => {
                eprintln!("Could not activate Task Manager: {error}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    let source = if let Some(processes) = args.synthetic {
        DataSource::Synthetic(processes)
    } else {
        match &args.fixture {
            Some(dir) => match mc_magpie::load_fixture_dir(dir) {
                Ok((readings, icons)) => DataSource::Fixture(readings, icons),
                Err(e) => {
                    eprintln!("failed to load fixture {}: {e}", dir.display());
                    std::process::exit(1);
                }
            },
            None => DataSource::Magpie,
        }
    };

    let config_path = (!args.no_config).then(Config::default_path);
    if let Some(path) = &config_path {
        Config::migrate_legacy_location(path);
    }
    let mut loaded = config_path
        .as_deref()
        .and_then(Config::load)
        .unwrap_or_default();
    loaded.sanitize();
    let language_dir = locale_dir();
    let language = mc_core::i18n::LoadedLanguage::load(
        &language_dir,
        mc_core::i18n::LocaleChoice::from_id(&loaded.language),
    );
    let language_unavailable = language.unavailable();
    let resolved_locale = language.resolved_id().to_owned();
    let mut initial = loaded.clone();
    // Same one-time migration as `App::new` (which also persists it): old 600×400 windows open
    // at the reference size
    let min = mc_ui::win10::metrics::MIN_WINDOW_SIZE;
    initial.migrate_layout(mc_ui::win10::metrics::min_window_size_i32());
    if args.memory_preview {
        initial.window_selected_page = "performance-page".into();
        initial.performance_selected_page = "memory".into();
        loaded = initial.clone();
    }

    // The compact "Fewer details" view is restored with its own size
    let (inner, min_size, maximized) = if initial.window_fewer_details {
        let compact = mc_ui::win10::metrics::COMPACT_WINDOW_SIZE;
        (compact, mc_ui::win10::metrics::COMPACT_MIN_SIZE, false)
    } else {
        (
            [
                (initial.window_width as f32).max(min[0]),
                (initial.window_height as f32).max(min[1]),
            ],
            min,
            initial.is_maximized,
        )
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(mc_ui::APP_NAME)
        .with_app_id(APP_ID)
        .with_decorations(false)
        .with_min_inner_size(min_size)
        .with_inner_size(inner)
        .with_maximized(maximized);
    if let Some((rgba, width, height)) = mc_ui::icons::app_icon_rgba(128) {
        viewport = viewport.with_icon(egui::IconData {
            rgba,
            width,
            height,
        });
    }

    let mut native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    match args.renderer.as_deref() {
        #[cfg(feature = "glow")]
        Some("glow") => native.renderer = eframe::Renderer::Glow,
        #[cfg(feature = "wgpu")]
        Some("wgpu") => native.renderer = eframe::Renderer::Wgpu,
        Some(other) => {
            eprintln!("renderer '{other}' is not compiled in");
            std::process::exit(2);
        }
        #[cfg(feature = "glow")]
        None => native.renderer = eframe::Renderer::Glow,
        #[cfg(not(feature = "glow"))]
        None => {}
    }

    let fonts = mc_ui::win10::fonts::Fonts::discover().for_locale(&resolved_locale);
    let font_definitions = fonts.definitions();
    let perf_overlay = args.perf_overlay;
    let stats_file = args.stats_file.clone();
    let quit_at = args
        .bench_seconds
        .map(|s| Instant::now() + Duration::from_secs_f64(s));
    drop(startup);
    eframe::run_native(
        mc_ui::APP_NAME,
        native,
        Box::new(move |cc| {
            let _profile = mc_magpie::profile::Span::new(mc_magpie::profile::Phase::AppInit);
            #[cfg(feature = "glow")]
            release_shader_compiler(cc);
            let display = cc.display_handle().map(|handle| handle.as_raw());
            let always_on_top_mode = match display {
                Ok(RawDisplayHandle::Wayland(_)) => AlwaysOnTopMode::Unavailable,
                Ok(_) => AlwaysOnTopMode::Viewport,
                Err(_) => AlwaysOnTopMode::Unavailable,
            };
            #[cfg(target_os = "linux")]
            let is_wayland = matches!(display, Ok(RawDisplayHandle::Wayland(_)));
            #[cfg(target_os = "linux")]
            let (always_on_top_mode, always_on_top) = if is_wayland
                && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
                    desktop
                        .split(':')
                        .any(|part| part.eq_ignore_ascii_case("KDE"))
                })
                && std::env::var_os("FLATPAK_ID").is_none()
                && std::env::var_os("SNAP").is_none()
            {
                match kwin_always_on_top::Worker::new(cc.egui_ctx.clone(), APP_ID) {
                    Ok(worker) => (AlwaysOnTopMode::External, Some(worker)),
                    Err(error) => {
                        log::warn!("Could not start KWin always-on-top worker: {error}");
                        (AlwaysOnTopMode::Unavailable, None)
                    }
                }
            } else {
                (always_on_top_mode, None)
            };
            language.activate();
            let mut app = App::new_with_fonts(
                &cc.egui_ctx,
                AppOptions {
                    source,
                    config_path,
                    perf_overlay,
                    fonts,
                    initial_config: Some(loaded),
                    always_on_top_mode,
                },
                font_definitions,
            );
            app.enable_language_selection(
                &cc.egui_ctx,
                language_dir,
                language_unavailable,
                &resolved_locale,
            );
            #[cfg(target_os = "linux")]
            let shortcuts = instance.as_mut().map(|instance| {
                instance.attach(cc.egui_ctx.clone());
                desktop::Shortcuts::new(
                    cc.egui_ctx.clone(),
                    [
                        app.config().launch_ctrl_shift_escape,
                        app.config().launch_ctrl_alt_delete,
                    ],
                )
            });
            Ok(Box::new(Shell {
                app,
                #[cfg(target_os = "linux")]
                output: is_wayland.then(wayland_output::WaylandOutput::default),
                #[cfg(target_os = "linux")]
                always_on_top,
                #[cfg(target_os = "linux")]
                instance,
                #[cfg(target_os = "linux")]
                shortcuts,
                stats_file,
                quit_at,
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_deadline_closes_from_a_logic_only_pass() {
        let ctx = egui::Context::default();
        let input = egui::RawInput::default();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(5);
        let run = |quit_at, now| {
            let output = ctx.run_logic(&input, |ctx| handle_benchmark_deadline(ctx, quit_at, now));
            output
                .viewport_commands
                .get(&egui::ViewportId::ROOT)
                .is_some_and(|commands| commands.contains(&egui::ViewportCommand::Close))
        };
        assert!(!run(None, now));
        assert!(!run(Some(deadline), now));
        assert!(run(Some(deadline), deadline));
    }

    #[test]
    fn args_default_to_normal_launch() {
        let args = parse_args_from([]);
        assert!(args.fixture.is_none());
        assert!(args.dump.is_none());
        assert!(args.renderer.is_none());
        assert!(!args.perf_overlay);
        assert!(!args.no_config);
        assert!(!args.memory_preview);
        assert!(args.stats_file.is_none());
        assert!(args.bench_seconds.is_none());
        assert!(args.synthetic.is_none());
    }

    #[test]
    fn args_memory_preview_implies_no_config_in_either_order() {
        for flags in [
            vec!["--memory-preview"],
            vec!["--no-config", "--memory-preview"],
            vec!["--memory-preview", "--no-config"],
        ] {
            let args = parse_args_from(flags.into_iter().map(str::to_owned));
            assert!(args.memory_preview);
            assert!(args.no_config);
        }

        let args = parse_args_from(["--no-config".to_owned()]);
        assert!(args.no_config);
        assert!(!args.memory_preview);
    }

    #[test]
    fn args_memory_preview_coexists_with_fixture_and_synthetic_in_either_order() {
        for flags in [
            vec!["--memory-preview", "--fixture", "recordings"],
            vec!["--fixture", "recordings", "--memory-preview"],
        ] {
            let args = parse_args_from(flags.into_iter().map(str::to_owned));
            assert!(args.memory_preview);
            assert!(args.no_config);
            assert_eq!(args.fixture, Some(PathBuf::from("recordings")));
            assert!(args.synthetic.is_none());
        }

        for flags in [
            vec!["--memory-preview", "--synthetic", "300"],
            vec!["--synthetic", "300", "--memory-preview"],
        ] {
            let args = parse_args_from(flags.into_iter().map(str::to_owned));
            assert!(args.memory_preview);
            assert!(args.no_config);
            assert_eq!(args.synthetic, Some(300));
            assert!(args.fixture.is_none());
        }

        for flags in [
            vec![
                "--memory-preview",
                "--fixture",
                "recordings",
                "--synthetic",
                "300",
            ],
            vec![
                "--synthetic",
                "300",
                "--fixture",
                "recordings",
                "--memory-preview",
            ],
        ] {
            let args = parse_args_from(flags.into_iter().map(str::to_owned));
            assert!(args.memory_preview);
            assert!(args.no_config);
            assert_eq!(args.fixture, Some(PathBuf::from("recordings")));
            assert_eq!(args.synthetic, Some(300));
        }
    }
}
